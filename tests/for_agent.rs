//! `ohand pair --for-agent` with a pretend agent, iPhone and Tailscale. How the two
//! computers talk to each other is tested where that is written.

mod common;

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::pending,
    net::IpAddr,
    time::Duration,
};

use common::Folder;
use orchardhand::{
    cli::{
        for_agent::{self, Ended, Stand, World},
        setup::words::{Language, Line, Words},
        way::{Iphone, Tailnet},
    },
    pair::{
        Event,
        near::{Tried, Why},
    },
    phone::{Error, Result},
};
use tokio::{
    sync::{Notify, mpsc},
    time::sleep,
};

const NUMBER: u8 = 42;
const TEXT: &str = "the-secret-text";

fn iphone(name: &str, last: u8) -> Iphone {
    Iphone {
        name: name.into(),
        address: IpAddr::from([100, 101, 102, last]),
        online: true,
        is_own: true,
    }
}

/// What happens, one after the other.
enum Step {
    /// The owner types this and presses Return.
    Types(&'static str),
    Happens(Event),
    /// An iPhone gets an answer from the agent.
    Answers,
}
use Step::{Answers, Happens, Types};

struct Pretend {
    /// The last one stays.
    tailnets: RefCell<VecDeque<Tailnet>>,
    is_there: bool,
    has_clipboard: bool,
    /// Before the agent has the text.
    first: RefCell<VecDeque<&'static str>>,
    steps: RefCell<VecDeque<Step>>,
    ends: Cell<Option<Result<Ended>>>,
    typed: (
        mpsc::UnboundedSender<&'static str>,
        tokio::sync::Mutex<mpsc::UnboundedReceiver<&'static str>>,
    ),
    said: RefCell<Vec<Words>>,
    shown: RefCell<Vec<String>>,
    copied: RefCell<Vec<String>>,
    /// Which iPhone the agent hears of.
    iphone: Cell<Option<IpAddr>>,
    let_go: Cell<usize>,
}

impl Pretend {
    fn new(steps: impl IntoIterator<Item = Step>, ends: Result<Ended>) -> Self {
        let (typed, lines) = mpsc::unbounded_channel();
        Self {
            tailnets: RefCell::new([Tailnet::On(vec![iphone("mine", 3)])].into()),
            is_there: true,
            has_clipboard: true,
            first: RefCell::new([""].into()),
            steps: RefCell::new(steps.into_iter().collect()),
            ends: Cell::new(Some(ends)),
            typed: (typed, tokio::sync::Mutex::new(lines)),
            said: RefCell::default(),
            shown: RefCell::default(),
            copied: RefCell::default(),
            iphone: Cell::new(None),
            let_go: Cell::new(0),
        }
    }

    fn sees(self, tailnets: impl IntoIterator<Item = Tailnet>) -> Self {
        self.tailnets.replace(tailnets.into_iter().collect());
        self
    }

    async fn run(&self, wanted: Option<&str>) -> Result<bool> {
        for_agent::run(self, wanted, &Cell::default()).await
    }

    fn lines(&self) -> Vec<Line> {
        self.said.borrow().iter().map(|words| words.line).collect()
    }
}

impl World for Pretend {
    fn say(&self, words: &Words) {
        self.said.borrow_mut().push(words.clone());
    }

    fn show(&self, text: &str) {
        self.shown.borrow_mut().push(text.into());
    }

    fn copy(&self, text: &str) -> bool {
        if self.has_clipboard {
            self.copied.borrow_mut().push(text.into());
        }
        self.has_clipboard
    }

    fn is_there(&self) -> bool {
        self.is_there
    }

    async fn typed(&self) -> Option<String> {
        // Only when it was told to press Return.
        if self.lines().contains(&Line::ReadyForAgent)
            && let Some(first) = self.first.borrow_mut().pop_front()
        {
            return Some(first.into());
        }
        match self.typed.1.lock().await.recv().await {
            Some(typed) => Some(typed.into()),
            None => pending().await,
        }
    }

    async fn tailnet(&self) -> Tailnet {
        let mut all = self.tailnets.borrow_mut();
        match all.len() {
            1 => all[0].clone(),
            _ => all.pop_front().unwrap(),
        }
    }

    fn has_pairings(&self) -> bool {
        false
    }

    async fn pass_on(
        &self,
        iphone: IpAddr,
        ready: &dyn Fn(&str),
        allows: impl AsyncFnOnce(u8) -> bool,
        tell: &dyn Fn(Event),
        leave: &Notify,
        stands: &dyn Fn(Stand),
    ) -> Result<Ended> {
        self.iphone.set(Some(iphone));
        ready(TEXT);
        let act = async || {
            loop {
                // First, because the owner's answer ends this in the middle.
                sleep(Duration::from_secs(1)).await;
                let step = self.steps.borrow_mut().pop_front();
                match step {
                    Some(Types(typed)) => self.typed.0.send(typed).unwrap(),
                    Some(Happens(event)) => tell(event),
                    Some(Answers) => stands(Stand::MaybePaired),
                    None => return,
                }
            }
        };
        // Until the number is allowed, only the owner does something.
        tokio::select! {
            is_allowed = allows(NUMBER) => if !is_allowed {
                return Ok(Err(Why::Refused));
            },
            () = async { act().await; pending().await } => {}
        }
        let count = async {
            loop {
                leave.notified().await;
                self.let_go.set(self.let_go.get() + 1);
            }
        };
        tokio::select! {
            () = act() => {}
            () = count => {}
        }
        let ended = self.ends.take().unwrap()?;
        if ended.is_ok() {
            stands(Stand::Paired);
        }
        Ok(ended)
    }

    async fn show_developer_mode(&self, _: &dyn Fn()) -> Option<Result<()>> {
        None
    }
}

fn code() -> Event {
    Event::Code("123456".into())
}

#[tokio::test(start_paused = true)]
async fn the_whole_way_can_be_heard() {
    let steps = [
        // Neither of these is a number, so it is asked again.
        Types(""),
        Types("yes"),
        Types(" 42 "),
        Happens(Event::Listening),
        Happens(Event::Came),
        Happens(code()),
        Types(""),
    ];
    let world = Pretend::new(steps, Ok(Ok(Some(Tried::Connected))));
    assert!(world.run(None).await.unwrap());
    assert_eq!(
        world.lines(),
        [
            Line::ForAgent,
            Line::OnlyMistakes,
            Line::HowToStop,
            Line::ReadyForAgent,
            Line::CopiedForAgent,
            Line::WhichNumber,
            Line::WhichNumber,
            Line::WhichNumber,
            Line::ThatNumber,
            Line::SameWifi,
            Line::OpenMenu,
            Line::Choose,
            Line::PasscodeOnIphone,
            Line::NotThere,
            Line::Came,
            Line::Digits,
            Line::DigitsAgain,
            Line::AgentPaired,
            Line::AgentReached,
        ]
    );
    // The iPhone shows this name, and not that of a pairing with this computer.
    let said = world.said.borrow();
    let choose = said.iter().find(|w| w.line == Line::Choose).unwrap();
    let choose = choose.told_in(Language::English, "ohand");
    assert!(
        choose.contains("\"Pair with orchardhand agent\""),
        "{choose}"
    );
    assert_eq!(world.iphone.get(), Some(iphone("mine", 3).address));
    let copied = world.copied.borrow();
    assert!(copied.len() == 1 && copied[0].contains(&format!("--through '{TEXT}'")));
    // The text is a secret, the number is for the agent to say, and nothing else is shown.
    let words = format!("{:?}", world.said.borrow());
    assert!(!words.contains(TEXT) && !words.contains("42"), "{words}");
    assert!(world.shown.borrow().is_empty());
}

#[tokio::test(start_paused = true)]
async fn only_a_connection_of_the_agent_frees_this_computer() {
    for (ends, last) in [
        (Ok(Some(Tried::NotConnected)), Line::AgentNotYet),
        (Ok(Some(Tried::NotSaved)), Line::AgentLostIt),
        (Ok(None), Line::AgentSilent),
    ] {
        let world = Pretend::new([Types("42")], Ok(ends));
        assert!(!world.run(None).await.unwrap());
        let lines = world.lines();
        assert_eq!(lines.last(), Some(&last));
        // Something was paired, so nobody may hear that nothing was.
        assert!(lines.contains(&Line::AgentPaired) && !lines.contains(&Line::ForAgentAgain));
    }
}

#[tokio::test(start_paused = true)]
async fn there_is_one_try_for_the_number() {
    for wrong in ["41", "142", "0"] {
        let world = Pretend::new([Types(wrong), Types("42")], Ok(Ok(None)));
        assert!(!world.run(None).await.unwrap());
        let lines = world.lines();
        assert!(!lines.contains(&Line::ThatNumber));
        assert!(lines.ends_with(&[Line::WhichNumber, Line::OtherNumber, Line::ForAgentAgain]));
        // Nor is the right one said.
        assert!(!format!("{:?}", world.said.borrow()).contains("42"));
    }
}

/// What this computer passed on counts, whatever the agent says.
#[tokio::test(start_paused = true)]
async fn after_an_answer_nobody_says_that_nothing_was_paired() {
    for why in [
        Why::Other,
        Why::TimeOver,
        Why::UsedTwice,
        Why::TooManyWrong,
        Why::Nobody,
    ] {
        let world = Pretend::new([Types("42"), Answers], Ok(Err(why)));
        assert!(!world.run(None).await.unwrap());
        assert_eq!(world.lines().last(), Some(&Line::MaybePaired), "{why:?}");
        // No iPhone got an answer, so the digits alone mean nothing.
        let world = Pretend::new([Types("42"), Happens(code())], Ok(Err(why)));
        assert!(!world.run(None).await.unwrap());
        assert_eq!(world.lines().last(), Some(&Line::ForAgentAgain), "{why:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn everything_that_ends_it_has_words() {
    for (why, line) in [
        (Why::OtherVersion, Line::AgentOtherVersion),
        (Why::UsedTwice, Line::TextUsedTwice),
        (Why::NotAnnounced, Line::NotInList),
        (Why::TooManyWrong, Line::TooManyForAgent),
        (Why::TimeOver, Line::TenMinutesOver),
        (Why::Nobody, Line::TenMinutesOver),
        (Why::Other, Line::AgentLeft),
    ] {
        let world = Pretend::new([Types("42")], Ok(Err(why)));
        assert!(!world.run(None).await.unwrap());
        assert!(world.lines().ends_with(&[line, Line::ForAgentAgain]));
    }
    let failed = Err(Error::Invalid("the port is taken".into()));
    let world = Pretend::new([Types("42")], failed);
    assert!(!world.run(None).await.unwrap());
    let lines = world.lines();
    assert!(lines.ends_with(&[Line::NotForAgent, Line::ForAgentAgain]));
}

#[tokio::test(start_paused = true)]
async fn return_copies_again_and_lets_go_of_another_device() {
    let steps = [
        Types("42"),
        Happens(Event::Listening),
        Happens(Event::Came),
        Types(""),
    ];
    let mut world = Pretend::new(steps, Ok(Ok(Some(Tried::Connected))));
    world.has_clipboard = false;
    assert!(world.run(None).await.unwrap());
    assert_eq!(world.let_go.get(), 1);
    assert!(world.lines().contains(&Line::LetGo));
    // Without a clipboard the owner has to see it.
    assert!(world.lines().contains(&Line::TextForAgent));
    assert!(world.shown.borrow()[0].contains(TEXT));
}

#[tokio::test(start_paused = true)]
async fn the_agent_hears_only_of_the_iphone_that_was_chosen() {
    let both = || Tailnet::On(vec![iphone("one", 1), iphone("two", 2)]);
    let ends = || Ok(Ok(Some(Tried::Connected)));
    let world = Pretend::new([Types("42")], ends()).sees([Tailnet::Unclear, both()]);
    assert!(!world.run(Some("one")).await.unwrap());
    assert_eq!(world.iphone.get(), None);
    assert_eq!(world.lines(), [Line::ChoicesChanged]);

    let world = Pretend::new([Types("42")], ends()).sees([both()]);
    assert!(!world.run(None).await.unwrap());
    assert_eq!(world.lines(), [Line::ManyForAgent]);
    assert_eq!(world.iphone.get(), None);

    let world = Pretend::new([Types("42")], ends()).sees([both()]);
    assert!(!world.run(Some("three")).await.unwrap());
    assert_eq!(world.lines(), [Line::NoSuchIphone]);

    let world = Pretend::new([Types("42")], ends()).sees([both()]);
    assert!(world.run(Some("TWO")).await.unwrap());
    assert_eq!(world.iphone.get(), Some(iphone("two", 2).address));

    // That of someone else in the tailnet is none of them.
    let other = Iphone {
        is_own: false,
        ..iphone("other", 9)
    };
    let world =
        Pretend::new([Types("42")], ends()).sees([Tailnet::On(vec![other, iphone("mine", 3)])]);
    assert!(world.run(None).await.unwrap());
    assert_eq!(world.iphone.get(), Some(iphone("mine", 3).address));
}

#[tokio::test(start_paused = true)]
async fn goes_on_when_tailscale_is_ready() {
    let off = Iphone {
        online: false,
        ..iphone("mine", 3)
    };
    let world = Pretend::new([Types("42")], Ok(Ok(Some(Tried::Connected)))).sees([
        Tailnet::Off,
        Tailnet::Off,
        Tailnet::On(Vec::new()),
        Tailnet::On(vec![off]),
        Tailnet::On(vec![iphone("mine", 3)]),
    ]);
    assert!(world.run(None).await.unwrap());
    let lines = world.lines();
    let missing = [Line::TailscaleOff, Line::NoIphone, Line::Offline];
    assert!(lines.starts_with(&missing), "{lines:?}");
    assert_eq!(lines[3], Line::ForAgent);
}

#[tokio::test]
async fn needs_the_owner_at_a_terminal() {
    let mut world = Pretend::new([], Ok(Ok(None)));
    world.is_there = false;
    let why = world.run(None).await.unwrap_err().to_string();
    assert!(why.contains("in a terminal"), "{why}");
    assert!(world.lines().is_empty());
}

#[test]
fn the_commands_fail_before_anything_happens() {
    let folder = Folder::new();
    let ohand = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_ohand"))
            .args(args)
            .env("OHAND_STATE_DIR", &folder.0)
            .env_remove("OHAND_PROXY")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.code(), said)
    };
    let file = folder.0.join("new.plist");
    let file = file.to_str().unwrap();
    let (code, said) = ohand(&["pair", "--for-agent"]);
    assert!(code == Some(1) && said.contains("in a terminal"), "{said}");
    let (code, said) = ohand(&["pair", file, "--through", "100.64.0.1:7718/a/hidden"]);
    assert!(
        code == Some(1) && said.contains("not the whole text"),
        "{said}"
    );
    assert!(!said.contains("hidden"), "{said}");
    // Nothing on standard input is no text either.
    let (code, said) = ohand(&["pair", file, "--through", "-"]);
    assert!(
        code == Some(1) && said.contains("not the whole text"),
        "{said}"
    );
    // Only this way of pairing can go through a proxy.
    let proxy = ["--proxy", "127.0.0.1:1"];
    let (_, said) = ohand(&["pair", file, "--through", "x", proxy[0], proxy[1]]);
    assert!(said.contains("not the whole text"), "{said}");
    let (code, said) = ohand(&["pair", file, proxy[0], proxy[1]]);
    assert!(
        code == Some(1) && said.contains("does not use a proxy"),
        "{said}"
    );
    assert!(!std::path::Path::new(file).exists());
    // Where nothing can be saved, so that none of them could go on.
    let file = folder.0.join("nowhere").join("new.plist");
    let file = file.to_str().unwrap();
    for wrong in [
        &["pair", file, "--for-agent"][..],
        &["pair", "--iphone", "mine"],
        &["pair", file, "--port", "7718"],
        &["pair", "--show-developer-mode", "--address", "100.64.0.1"],
        &["pair", "--through", "x"],
        &["pair", file, "--iphone", "mine"],
        &["pair", file, "--through", "x", "--cable"],
    ] {
        assert_eq!(ohand(wrong).0, Some(2), "{wrong:?}");
    }
}
