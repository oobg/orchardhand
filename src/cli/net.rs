//! `ohand net`: what a Safari tab sends and receives.
//!
//! The process in the background reads it over the connection that it keeps, so
//! that other commands work meanwhile. While it reads, it looks again and again
//! whether the owner still allows it.

use std::{
    fs,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::time::{Instant, sleep};

use super::{
    answer::{Ending, Why},
    keeper,
    reason::{self, Code},
    rules::Rules,
    saved,
    steps::Steps,
};
use crate::{
    check::visible_json,
    control::{
        Control, Link, Services,
        event::{Event, Events, Kind, State},
    },
    network::{self, Asked, Input, Inspector, Report, Tab},
    phone::{Error, Result},
};

/// How often it looks whether it may go on.
const LOOK: Duration = Duration::from_millis(100);
const CONNECTING: Duration = Duration::from_secs(45);
const FILE: &str = "network.json";
const MOST_MINUTES: u64 = 7 * 24 * 60;

#[derive(Subcommand)]
pub enum NetAction {
    /// List the tabs that are open in Safari
    Tabs {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Listen to one tab. Load the page on the iPhone meanwhile. Ctrl-C ends it early
    Listen {
        /// The number of the tab, from `ohand net tabs`
        tab: u64,
        /// How long to listen
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u64).range(1..=network::LONGEST.as_secs()))]
        seconds: u64,
        /// Also read the names in the bodies of requests whose address contains this
        #[arg(long, value_name = "TEXT")]
        body: Vec<String>,
        /// Also list the cookies of the page, without their values
        #[arg(long)]
        cookies: bool,
        /// How long `ohand net show` can show it again. 0 keeps nothing
        #[arg(long, value_name = "MINUTES", default_value_t = 60, value_parser = clap::value_parser!(u64).range(..=MOST_MINUTES))]
        keep: u64,
        /// Print JSON, with all details
        #[arg(long)]
        json: bool,
    },
    /// Show what was heard last, everything about one request, or what came after a tap
    Show {
        /// The number of a request
        request: Option<usize>,
        /// What was called after this tap: its number, or its name such as Pay
        #[arg(long, value_name = "TAP", conflicts_with = "request")]
        tap: Option<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Print a Markdown bug report with failed requests, steps and details
    Report,
    /// Save what was heard last in a file that you can pass on
    Save {
        /// The end of its name says how: .md, .txt, .html (a table), .har or .json. Never one that
        /// is there already
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
    /// Say what is different from an earlier recording
    Compare {
        /// A .json file from `ohand net save`
        #[arg(value_name = "BEFORE")]
        before: PathBuf,
        /// A second one. Without it, what was heard last
        #[arg(value_name = "NOW")]
        now: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

/// What the process in the background is asked for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Tabs,
    Listen { tab: u64, asked: Asked },
}

// --- The process in the background ---

/// What `ohand` sends to the iPhone while it listens.
struct Inputs {
    events: Events,
    sent: Vec<(Instant, What)>,
    /// A command that began and has not tapped anything yet.
    open: Option<Instant>,
    last: Option<u64>,
    has_gap: bool,
}

enum What {
    /// In Safari, with the number of the input.
    Tap(Option<u64>),
    Other,
}

impl Inputs {
    fn of(control: &Control) -> Self {
        Self {
            events: control.events(),
            sent: Vec::new(),
            open: None,
            last: None,
            has_gap: false,
        }
    }

    async fn listen(&mut self) {
        while let Some(event) = self.events.next().await {
            self.take(&event);
        }
        std::future::pending().await
    }

    /// What was told already and not read yet, such as a tap right before the end.
    async fn read_rest(&mut self) {
        tokio::select! {
            biased;
            () = self.listen() => {}
            () = std::future::ready(()) => {}
        }
    }

    fn take(&mut self, event: &Event) {
        self.has_gap |= self.last.is_some_and(|last| event.seq > last + 1);
        self.last = Some(event.seq);
        // It may have waited until somebody read it.
        let waited = event.at.elapsed().unwrap_or_default();
        let now = Instant::now();
        let now = now.checked_sub(waited).unwrap_or(now);
        match (event.kind, event.state) {
            (Kind::Tap, Some(State::Sent)) => {
                self.open = None;
                let since = Duration::from_millis(event.since_ms.unwrap_or(0));
                let app = event.app.as_deref().unwrap_or_default();
                let what = match app.eq_ignore_ascii_case(network::SAFARI) {
                    true => What::Tap(event.input),
                    false => What::Other,
                };
                self.sent
                    .push((now.checked_sub(since).unwrap_or(now), what));
            }
            (Kind::CommandStarted, _) => self.open = Some(now),
            // Nothing arrived.
            (Kind::CommandFailed | Kind::CommandRefused, _) => self.open = None,
            (Kind::CommandDone | Kind::CommandPartial | Kind::CommandUnclear, _) => {
                self.ends();
            }
            _ => {}
        }
    }

    /// A command without a tap can cause requests from its beginning on.
    fn ends(&mut self) {
        if let Some(began) = self.open.take() {
            self.sent.push((began, What::Other));
        }
    }

    /// Ties the requests to the taps. Listening began at `began`.
    fn tie(mut self, report: &mut Report, began: Instant, steps: &Steps) {
        self.ends();
        // The time in the report is rounded, and the last tap may not get lost by that.
        let until = Duration::from_secs_f64(report.seconds) + LOOK;
        let mut inputs = Vec::new();
        for (at, what) in self.sent {
            // What came before belongs to no tap that is listed.
            let since = at.saturating_duration_since(began);
            let at_ms = since.as_millis() as u64;
            inputs.push(match what {
                What::Tap(_) if at < began || since > until => continue,
                What::Tap(input) => Input::Tap {
                    at_ms,
                    name: input.and_then(|input| steps.name_of(input)),
                },
                What::Other => Input::Other { at_ms },
            });
        }
        report.tie(inputs);
        if self.has_gap {
            report.notes.push("some taps may be missing.".into());
        }
    }
}

/// The owner's rules, unless they forbid this now.
pub(super) fn allowed(rules: &Rules) -> std::result::Result<Vec<String>, Why> {
    let protected = rules.permit()?.protected();
    network::allows(&protected).map_err(|e| Why::new(Code::Protected, e.to_string()))?;
    Ok(protected)
}

/// Comes back as soon as it is not allowed any more.
async fn refused(rules: &Rules) -> Why {
    loop {
        if let Err(why) = allowed(rules) {
            return why;
        }
        sleep(LOOK).await;
    }
}

/// The result as JSON. The rules include the owner's count at the time of the request.
/// `left` ends once the person has heard enough or is gone.
/// When the owner forbids it halfway, nothing that was heard is handed out.
pub(super) async fn answer(
    ask: &Ask,
    rules: &Rules,
    control: &Control,
    services: Option<&Services>,
    steps: &Steps,
    say: impl Fn(&str),
    left: impl Future<Output = ()>,
) -> std::result::Result<Vec<u8>, Why> {
    let protected = allowed(rules)?;
    let services = services.ok_or_else(|| failed("this connection cannot read Safari"))?;
    let mut left = std::pin::pin!(left);
    let opening = async {
        connected(control, &say).await?;
        // The inspector may try a second framing after a silent first connection.
        let mut denied = None;
        let connect = || -> crate::control::Opening {
            if let Err(why) = allowed(rules) {
                denied = Some(why);
                return Box::pin(async { Err(Error::Invalid("inspection stopped".into())) });
            }
            services(network::SERVICE)
        };
        let inspector = Inspector::over(connect, protected).await;
        if let Some(why) = denied {
            return Err(why);
        }
        inspector.map_err(|e| failed(&e.to_string()))
    };
    let mut inspector = tokio::select! {
        biased;
        why = refused(rules) => return Err(why),
        () = &mut left => return Err(Why::new(Code::Stopped, "stopped before it began")),
        // The owner may be why it did not open.
        inspector = opening => allowed(rules).and(inspector)?,
    };
    let done = match ask {
        Ask::Tabs => tokio::select! {
            biased;
            why = refused(rules) => return Err(why),
            tabs = inspector.tabs() => tabs.map(|tabs| visible_json(&tabs)),
        },
        Ask::Listen { tab, asked } => {
            let seconds = asked.time.as_secs();
            let mut inputs = Inputs::of(control);
            let mut began_at = Instant::now();
            let began = || {
                began_at = Instant::now();
                say(&format!(
                    "Listening for up to {seconds} seconds. Load the page on the iPhone now."
                ));
            };
            // A refusal is final even if the rules change again while releasing the tab.
            let mut denied = None;
            let refused = async {
                denied = Some(refused(rules).await);
            };
            let report = tokio::select! {
                biased;
                report = inspector.watch(*tab, asked, began, &mut left, refused) => report,
                () = inputs.listen() => unreachable!("it never ends"),
            };
            if let Some(why) = denied {
                return Err(why);
            }
            inputs.read_rest().await;
            report.map(|mut report| {
                inputs.tie(&mut report, began_at, steps);
                report.json()
            })
        }
    };
    allowed(rules)?;
    done.map(String::into_bytes).map_err(|e| {
        let mut why = e.to_string();
        // They help to find out why something did not work.
        let names = inspector.unfamiliar();
        if !names.is_empty() {
            why += &format!(". Names that are not known: {}", names.join(", "));
        }
        failed(&why)
    })
}

async fn connected(control: &Control, say: &impl Fn(&str)) -> std::result::Result<(), Why> {
    let mut until = Instant::now() + CONNECTING;
    let mut said = String::new();
    loop {
        match control.link() {
            Link::Up | Link::Quiet => return Ok(()),
            Link::Down { error, .. } => return Err(failed(&error)),
            // It may wait for the owner to unlock the iPhone.
            Link::Preparing(what) => {
                until = Instant::now() + CONNECTING;
                if what != said {
                    say(&what);
                    said = what;
                }
            }
            Link::Connecting if Instant::now() >= until => {
                return Err(failed("the iPhone did not answer in time"));
            }
            Link::Connecting => {}
        }
        sleep(LOOK).await;
    }
}

fn failed(why: &str) -> Why {
    Why::new(Code::NetFailed, why)
}

// --- The commands ---

pub(super) async fn run(
    dir: &Path,
    action: NetAction,
    address: impl FnOnce() -> Result<saved::Address>,
) -> Result<ExitCode> {
    forget_old(dir);
    let rules = Rules::in_folder(dir.to_owned());
    let (as_json, done) = match action {
        NetAction::Tabs { json } => {
            let answer = keeper::net(dir, &address()?, &Ask::Tabs).await?;
            (json, answer.and_then(|answer| list(&answer, json)))
        }
        NetAction::Listen {
            tab,
            seconds,
            body,
            cookies,
            keep,
            json,
        } => {
            let asked = Asked {
                time: Duration::from_secs(seconds),
                bodies: body,
                cookies,
            };
            let ask = Ask::Listen { tab, asked };
            let answer = keeper::net(dir, &address()?, &ask).await?;
            // It took a moment to come here.
            let answer = answer.and_then(|answer| allowed(&rules).map(|_| answer));
            (
                json,
                answer.and_then(|answer| heard(dir, &answer, keep, json)),
            )
        }
        NetAction::Show { request, tap, json } => {
            let done = allowed(&rules).and_then(|_| match tap {
                Some(tap) => show_tap(dir, &tap, json),
                None => show(dir, request, json),
            });
            (json, done)
        }
        NetAction::Report => {
            let done = allowed(&rules)
                .and_then(|_| kept(dir))
                .map(|r| r.to_share().markdown());
            (false, done)
        }
        NetAction::Save { file } => {
            let form = Form::of(&file)?;
            let done = match allowed(&rules).and_then(|_| kept(dir)) {
                Ok(report) => Ok(save(&report, &file, form)?),
                Err(why) => Err(why),
            };
            (false, done)
        }
        NetAction::Compare { before, now, json } => {
            let done = allowed(&rules).and_then(|_| {
                let before = read_saved(&before)?;
                let now = match now {
                    Some(now) => read_saved(&now)?,
                    None => kept(dir)?.to_share(),
                };
                let compared = network::compare(&before, &now)
                    .map_err(|why| cannot_compare(format!("nothing was compared: {why}")))?;
                Ok(match json {
                    true => compared.json() + "\n",
                    false => compared.plain(),
                })
            });
            (json, done)
        }
    };
    let why = match done {
        Ok(text) => {
            print!("{text}");
            return Ok(ExitCode::SUCCESS);
        }
        Err(why) => why,
    };
    if why.code == Code::Protected.as_str()
        || rules
            .read()
            .is_ok_and(|policy| policy.protects(network::SAFARI))
    {
        forget(dir);
    }
    // Nothing was sent, so it only depends on the reason.
    let next = reason::next_for(Ending::Failed, Some(&why));
    if as_json {
        let error = json!({"format": network::FORMAT, "version": network::VERSION, "error": why, "next": next});
        println!("{}", visible_json(&error));
    } else {
        eprintln!("error: {}", why.message);
        if let Some(next) = next {
            eprintln!("Next: {}", super::cause::by_line(next));
        }
    }
    Ok(ExitCode::FAILURE)
}

fn unreadable(_: serde_json::Error) -> Why {
    failed("the answer of the background process could not be read")
}

fn list(answer: &[u8], as_json: bool) -> std::result::Result<String, Why> {
    let tabs: Vec<Tab> = serde_json::from_slice(answer).map_err(unreadable)?;
    if as_json {
        let tabs = json!({"format": network::FORMAT, "version": network::VERSION, "tabs": tabs});
        return Ok(visible_json(&tabs) + "\n");
    }
    let mut out = match tabs.len() {
        1 => "1 tab.\n".to_owned(),
        n => format!("{n} tabs.\n"),
    };
    for tab in tabs {
        let taken = if tab.taken {
            ", in use by another inspector"
        } else {
            ""
        };
        out += &format!("{}. {}, {}{taken}\n", tab.number, tab.title, tab.address);
    }
    Ok(out)
}

fn heard(dir: &Path, answer: &[u8], keep: u64, as_json: bool) -> std::result::Result<String, Why> {
    let report: Report = serde_json::from_slice(answer).map_err(unreadable)?;
    // The numbers of an older one would not fit to this one.
    forget(dir);
    if keep > 0 {
        match write(dir, answer, Duration::from_secs(keep * 60)) {
            Ok(()) if !report.requests.is_empty() && !as_json => {
                eprintln!("For all about one request: ohand net show NUMBER");
                if !report.taps.is_empty() {
                    eprintln!("For what was called after a tap: ohand net show --tap NUMBER");
                }
            }
            Ok(()) => {}
            Err(e) => eprintln!("It could not be kept for `ohand net show`: {e}"),
        }
    }
    Ok(if as_json {
        report.json() + "\n"
    } else {
        report.plain()
    })
}

fn kept(dir: &Path) -> std::result::Result<Report, Why> {
    let nothing = || {
        Why::new(
            Code::NothingKept,
            "nothing is kept. Listen first: ohand net listen TAB",
        )
    };
    read(dir).ok_or_else(nothing)
}

/// What was called after a tap.
fn show_tap(dir: &Path, wanted: &str, as_json: bool) -> std::result::Result<String, Why> {
    let report = kept(dir)?;
    let taps = report.taps_called(wanted);
    if taps.is_empty() {
        let why = match report.taps.len() {
            0 => "ohand made no tap in Safari while it listened. Taps by hand are not known".into(),
            count => format!(
                "no tap has this number or name. The last one has the number {count}, and not \
                 every name is kept"
            ),
        };
        return Err(Why::new(Code::NoSuchTap, why));
    }
    if as_json {
        let after =
            |tap: &&network::Tap| json!({"tap": tap, "requests": report.requests_after(tap)});
        let taps: Vec<_> = taps.iter().map(after).collect();
        let taps = json!({"format": network::FORMAT, "version": network::VERSION, "taps": taps});
        return Ok(visible_json(&taps) + "\n");
    }
    let mut out: String = taps.iter().map(|tap| report.after_tap(tap)).collect();
    out += "Requests are tied to a tap by their time only. The page may have sent them anyway.\n";
    Ok(out)
}

fn show(dir: &Path, number: Option<usize>, as_json: bool) -> std::result::Result<String, Why> {
    let report = kept(dir)?;
    let Some(number) = number else {
        return Ok(if as_json {
            report.json() + "\n"
        } else {
            report.plain()
        });
    };
    let request = report.requests.iter().find(|r| r.number == number);
    let request = request.ok_or_else(|| {
        let count = report.requests.len();
        Why::new(
            Code::NoSuchRequest,
            format!("there is no request {number}. The last one has the number {count}"),
        )
    })?;
    Ok(if as_json {
        visible_json(request) + "\n"
    } else {
        request.details(report.requests.len())
    })
}

// --- Files that people pass on ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Markdown,
    Text,
    Table,
    Har,
    Json,
}

impl Form {
    fn of(file: &Path) -> Result<Self> {
        let end = file.extension().unwrap_or_default().to_string_lossy();
        Ok(match end.to_lowercase().as_str() {
            "md" => Self::Markdown,
            "txt" => Self::Text,
            "html" => Self::Table,
            "har" => Self::Har,
            "json" => Self::Json,
            _ => {
                return Err(Error::Invalid(
                    "the name of the file has to end in .md, .txt, .html, .har or .json".into(),
                ));
            }
        })
    }
}

fn save(report: &Report, file: &Path, form: Form) -> Result<String> {
    let report = report.to_share();
    let text = match form {
        Form::Markdown => report.markdown(),
        Form::Text => report.plain(),
        Form::Table => report.html(),
        Form::Har => report.har(),
        Form::Json => report.json() + "\n",
    };
    saved::write_new(file, text.as_bytes())
        .map_err(|e| Error::Invalid(format!("cannot save {}: {e}", file.display())))?;
    Ok(format!(
        "Saved in {}. Values, cookies and unknown parts of paths are hidden, but names can still \
         be private. Read it before you pass it on.\n",
        file.display()
    ))
}

fn cannot_compare(why: String) -> Why {
    Why::new(Code::CannotCompare, why)
}

/// A file from [`save`]. It may come from somewhere else, so it is cleaned again.
fn read_saved(file: &Path) -> std::result::Result<Report, Why> {
    // Far more than a recording can have.
    const MOST: u64 = 64 * 1024 * 1024;
    let broken = |why: String| cannot_compare(format!("cannot use {}: {why}", file.display()));
    let mut text = Vec::new();
    fs::File::open(file)
        .and_then(|file| io::Read::read_to_end(&mut io::Read::take(file, MOST), &mut text))
        .map_err(|e| broken(e.to_string()))?;
    let report = Report::read(&text).map_err(broken)?;
    Ok(report.to_share())
}

// --- What is kept: the time when it has to go, and then the report ---

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

fn write(dir: &Path, report: &[u8], time: Duration) -> io::Result<()> {
    saved::secure(dir)?;
    let until = format!("{}\n", now() + time.as_secs());
    saved::write_private(&dir.join(FILE), &[until.as_bytes(), report].concat())
}

fn read(dir: &Path) -> Option<Report> {
    let mut file = BufReader::new(fs::File::open(dir.join(FILE)).ok()?);
    is_fresh(&mut file).then(|| serde_json::from_reader(file).ok())?
}

/// The line with the time is never longer.
const LINE: u64 = 25;

fn is_fresh(file: &mut impl BufRead) -> bool {
    let mut until = String::new();
    // Also not when the clock was changed.
    io::Read::take(file, LINE).read_line(&mut until).is_ok()
        && until.trim_end().parse().is_ok_and(|until: u64| {
            let now = now();
            (now + 1..=now + MOST_MINUTES * 60).contains(&until)
        })
}

/// Whoever comes first deletes it: the next `ohand net`, or the process in the
/// background. A file whose first line has no end yet is just being written, and there is
/// nothing of the report in it.
pub(super) fn forget_old(dir: &Path) {
    let Ok(file) = fs::File::open(dir.join(FILE)) else {
        return;
    };
    let mut start = Vec::new();
    let is_read = io::Read::read_to_end(&mut io::Read::take(file, LINE), &mut start).is_ok();
    let is_begun = is_read && start.len() < LINE as usize && !start.contains(&b'\n');
    if !is_begun && !is_fresh(&mut &*start) {
        forget(dir);
    }
}

fn forget(dir: &Path) {
    match fs::remove_file(dir.join(FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            eprintln!("The last recording could not be deleted: {e}");
        }
        _ => {}
    }
}

pub(super) fn stopped() -> Error {
    Error::Invalid("you stopped it".into())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tokio::task::JoinHandle;

    use super::*;
    use crate::{
        cli::{
            answer::{Ending, Press, Request, Wait},
            saved::Address,
        },
        control::{
            self, Connect, Fault, Front, Limits, Say, event,
            tree::{Orientation, RawElement, RawTree},
        },
        elements::Named,
        fake::Fake,
        network::tests::{Heard, services, services_with_more},
        phone::Point,
        serve::state::State,
    };

    struct WithSafari(Fake, Services);

    impl Connect for WithSafari {
        type Device = Fake;

        async fn connect(&mut self, say: Say<'_>) -> std::result::Result<Fake, Fault> {
            self.0.connect(say).await
        }

        fn services(&self) -> Option<Services> {
            Some(self.1.clone())
        }
    }

    struct Setup {
        dir: PathBuf,
        address: Address,
        heard: Heard,
        keeping: JoinHandle<io::Result<()>>,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            self.keeping.abort();
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    impl Setup {
        async fn new() -> Self {
            let (services, heard) = services();
            Self::with(Fake::default(), services, heard).await
        }

        async fn with(phone: Fake, services: Services, heard: Heard) -> Self {
            let name = uuid::Uuid::new_v4().simple().to_string();
            // The path of a socket has to be short.
            let dir = std::env::temp_dir().join(format!("ohn-{}", &name[..8]));
            saved::secure(&dir).unwrap();
            let pairing = dir.join("pairing.plist");
            saved::write_new(&pairing, b"").unwrap();
            let address = Address::new("100.64.0.0".parse().unwrap(), 1, &pairing).unwrap();
            let phone = WithSafari(phone, services);
            let (folder, saved) = (dir.clone(), address.clone());
            let keeping = tokio::spawn(async move {
                keeper::keep(&folder, saved, phone, Duration::from_secs(60)).await
            });
            wait_while!({
                assert!(!keeping.is_finished());
                keeper::describe(&dir).await.is_none()
            });
            Self {
                dir,
                address,
                heard,
                keeping,
            }
        }

        fn listening(&self, seconds: u64) -> JoinHandle<std::result::Result<Vec<u8>, Why>> {
            let asked = Asked {
                time: Duration::from_secs(seconds),
                bodies: vec!["/home".into()],
                cookies: true,
            };
            let ask = Ask::Listen { tab: 3, asked };
            let (dir, address) = (self.dir.clone(), self.address.clone());
            tokio::spawn(async move { keeper::net(&dir, &address, &ask).await.unwrap() })
        }

        async fn until(&self, message: &str) {
            let heard = async {
                while !self.has_heard(message) {
                    sleep(Duration::from_millis(5)).await;
                }
            };
            let time = Duration::from_secs(10);
            tokio::time::timeout(time, heard).await.expect(message);
        }

        fn has_heard(&self, message: &str) -> bool {
            self.heard.lock().unwrap().iter().any(|m| m == message)
        }

        fn owner(&self, change: impl FnOnce(&mut State)) {
            let mut state = State::default();
            change(&mut state);
            let state = serde_json::to_vec(&state).unwrap();
            // Never half of it.
            let new = self.dir.join("new");
            fs::write(&new, state).unwrap();
            fs::rename(new, self.dir.join("state.json")).unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn listens_while_other_commands_work_and_shows_one_request() {
        let setup = Setup::new().await;
        let tabs = keeper::net(&setup.dir, &setup.address, &Ask::Tabs).await;
        let tabs = list(&tabs.unwrap().unwrap(), false).unwrap();
        assert!(tabs.starts_with("2 tabs.\n3. Shop"), "{tabs}");

        let listening = setup.listening(1);
        setup.until("page-7 Network.enable").await;
        let apps = keeper::ask(&setup.dir, &setup.address, &Request::Apps, &|_| {}, &|| {}).await;
        assert_eq!(apps.unwrap().outcome, Ending::Ok);
        assert!(!listening.is_finished());
        let answer = listening.await.unwrap().unwrap();
        let plain = heard(&setup.dir, &answer, 1, false).unwrap();
        assert!(plain.contains("4 requests: 2 failed"), "{plain}");
        assert!(!plain.contains("SECRET"), "{plain}");
        // It comes back the same.
        assert_eq!(show(&setup.dir, None, false).unwrap(), plain);

        let details = show(&setup.dir, Some(2), false).unwrap();
        assert!(
            details.starts_with("Request 2 of 4.\nMethod: "),
            "{details}"
        );
        assert!(details.contains("Result: 500 server error\n"), "{details}");
        assert!(details.contains("Received body:\nname: text "), "{details}");
        assert!(!details.contains("SECRET"), "{details}");
        let json = show(&setup.dir, Some(2), true).unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!((&json["number"], &json["status"]), (&json!(2), &json!(500)));
        assert_eq!(
            show(&setup.dir, Some(9), false).unwrap_err().code,
            "no_such_request"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(setup.dir.join(FILE)).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
        saves_and_compares(&setup.dir);
        let report = || {
            run(&setup.dir, NetAction::Report, || {
                panic!("must work offline")
            })
        };
        assert_eq!(report().await.unwrap(), ExitCode::SUCCESS);
        setup.owner(|state| {
            state.protected.insert("com.apple.MobileSafari".into());
        });
        assert_eq!(report().await.unwrap(), ExitCode::FAILURE);
        assert!(!setup.dir.join(FILE).exists());
        setup.owner(|_| {});
        heard(&setup.dir, &answer, 1, false).unwrap();
        // Nothing is kept, also not what was there before.
        heard(&setup.dir, &answer, 0, false).unwrap();
        assert!(!setup.dir.join(FILE).exists());
    }

    /// What is kept in this folder.
    fn saves_and_compares(dir: &Path) {
        let report = kept(dir).unwrap();
        for name in ["a.md", "a.txt", "a.html", "a.har", "a.JSON"] {
            let file = dir.join(name);
            let form = Form::of(&file).unwrap();
            save(&report, &file, form).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.contains("shop.example/cart"), "{text}");
            assert!(
                !text.contains("SECRET") && !text.contains("session"),
                "{text}"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&file).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            }
            // Never over another file.
            save(&report, &file, form).unwrap_err();
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
        assert!(Form::of(Path::new("a.pdf")).is_err() && Form::of(Path::new("a")).is_err());

        let before = read_saved(&dir.join("a.JSON")).unwrap();
        assert_eq!(before, report.to_share());
        let same = network::compare(&before, &report.to_share()).unwrap();
        assert_eq!((same.same, same.new.len()), (4, 0));
        let why = read_saved(&dir.join("a.har")).unwrap_err();
        assert_eq!(why.code, "cannot_compare");
        assert!(read_saved(&dir.join("a.txt")).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn tells_what_was_called_after_a_tap() {
        let button = |name: &str, y| RawElement {
            name: Some(name.into()),
            frame: Some([20.0, y, 350.0, 40.0]),
            traits: Some(1),
            ..RawElement::default()
        };
        let phone = Fake::default();
        phone.show(Front::App(network::SAFARI.into()));
        phone.shows(RawTree {
            size: Some((390.0, 844.0)),
            // Without these two, nothing is tapped.
            orientation: Some(Orientation::Portrait),
            app_name: Some("Safari".into()),
            elements: vec![button("Mina Park", 100.0), button("Pay", 200.0)],
            has_ended: true,
            ..RawTree::default()
        });
        let (services, heard_there, go_on) = services_with_more();
        let setup = Setup::with(phone, services, heard_there).await;
        let listening = setup.listening(60);
        setup.until("page-7 Network.enable").await;
        // The first requests come at once, and a finger is never down for so long.
        sleep(Duration::from_secs(1)).await;
        for name in ["Mina Park", "Pay"] {
            let tap = Request::TapNamed {
                named: Named {
                    name: name.into(),
                    kind: None,
                    number: None,
                    screen: None,
                },
                press: Press::Once,
                wait: Wait::Sent,
                show: false,
            };
            let done = keeper::ask(&setup.dir, &setup.address, &tap, &|_| {}, &|| {}).await;
            let done = done.unwrap();
            assert_eq!(done.outcome, Ending::Sent, "{:?}", done.reason);
        }
        go_on.notify_one();
        let answer = listening.await.unwrap().unwrap();
        assert!(!String::from_utf8_lossy(&answer).contains("Mina"));
        let plain = heard(&setup.dir, &answer, 1, false).unwrap();
        let taps = "\nTaps by ohand: 2.\nTap 1, name not kept, ";
        assert!(plain.contains(taps), "{plain}");

        let after = show_tap(&setup.dir, "pay", false).unwrap();
        let lines: Vec<_> = after.lines().collect();
        assert!(lines[0].starts_with("Tap 2, \"Pay\", "), "{after}");
        assert!(lines[0].ends_with(": 2 requests, 1 failed."), "{after}");
        assert_eq!(lines[1], "Failed:");
        assert!(lines[2].starts_with("6. GET shop.example/paid: 500 "));
        assert!(lines[4].starts_with("5. POST shop.example/pay: 302 "));
        assert_eq!(show_tap(&setup.dir, "2", false).unwrap(), after);
        let json = show_tap(&setup.dir, "1", true).unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["taps"][0]["requests"], json!([]));
        let why = show_tap(&setup.dir, "Mina Park", false).unwrap_err();
        assert_eq!(why.code, "no_such_tap");
    }

    #[tokio::test]
    async fn only_a_tap_in_safari_counts_as_one() {
        let control = Control::start(Fake::default(), Limits::default());
        let sent = |kinds: &[(Kind, &str)]| {
            let mut inputs = Inputs::of(&control);
            for ((kind, app), seq) in kinds.iter().zip(1..) {
                inputs.take(&Event {
                    v: 1,
                    seq,
                    at: SystemTime::now(),
                    kind: *kind,
                    input: None,
                    state: (*kind == Kind::Tap).then_some(event::State::Sent),
                    app: Some((*app).into()),
                    point: None,
                    since_ms: None,
                    evidence: None,
                    reason: None,
                    labs: Vec::new(),
                });
            }
            inputs.ends();
            assert!(!inputs.has_gap);
            let is_tap = |(_, what): &(Instant, What)| matches!(what, What::Tap(_));
            inputs.sent.iter().map(is_tap).collect::<Vec<_>>()
        };
        let (start, done) = ((Kind::CommandStarted, ""), (Kind::CommandDone, ""));
        let tap = (Kind::Tap, network::SAFARI);
        assert_eq!(sent(&[start, tap, done]), [true]);
        assert_eq!(sent(&[start, (Kind::Tap, "com.example.a"), done]), [false]);
        // Such as a swipe or a text.
        assert_eq!(sent(&[start, tap, done, start, done]), [true, false]);
        // Still going on.
        assert_eq!(sent(&[start, tap, done, start]), [true, false]);
        let failed = (Kind::CommandFailed, "");
        assert_eq!(sent(&[start, tap, done, start, failed]), [true]);
    }

    #[tokio::test]
    async fn a_tap_right_before_the_end_is_not_lost() {
        let phone = Fake::default();
        phone.show(Front::App(network::SAFARI.into()));
        let control = Control::start(phone, Limits::default());
        let seen = control.capture().await.unwrap().id;
        let mut inputs = Inputs::of(&control);
        let tap = control::Tap {
            expect: Some(control::Expect::App(network::SAFARI.into())),
            seen: Some(seen),
            target: control::Target::Point(Point::new(0.5, 0.5).unwrap()),
            press: control::Press::Once,
            wait: control::Wait::Sent,
        };
        let report = control.tap(tap).await;
        assert_eq!(report.outcome, control::Outcome::Sent, "{report:?}");
        let tapped = Instant::now();
        sleep(Duration::from_millis(50)).await;
        // Nobody listened so far.
        inputs.read_rest().await;
        let [(at, What::Tap(_))] = inputs.sent[..] else {
            panic!("{} inputs", inputs.sent.len());
        };
        assert!(at <= tapped, "it counts from when it was read");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stops_as_soon_as_the_owner_forbids_it() {
        let took = |state: &mut State| {
            state.take();
        };
        let protected = |state: &mut State| {
            state.protected.insert("com.apple.MobileSafari".into());
        };
        type Change = fn(&mut State);
        let changes: [(Change, &str); 2] = [(took, "taken_over"), (protected, "protected")];
        for (change, code) in changes {
            let setup = Setup::new().await;
            let listening = setup.listening(60);
            setup.until("page-7 Network.getResponseBody").await;
            let began = Instant::now();
            setup.owner(change);
            let why = listening.await.unwrap().unwrap_err();
            assert_eq!(why.code, code);
            assert!(began.elapsed() < Duration::from_secs(5));
            assert!(setup.has_heard("page-7 Network.disable"));
            assert!(setup.has_heard("_rpc_forwardDidClose:"));
            // It would have asked for them at the end.
            assert!(!setup.has_heard("page-7 Page.getCookies"));
            // Nor does it begin again.
            let count = setup.heard.lock().unwrap().len();
            let tabs = keeper::net(&setup.dir, &setup.address, &Ask::Tabs).await;
            assert_eq!(tabs.unwrap().unwrap_err().code, code);
            assert_eq!(setup.heard.lock().unwrap().len(), count);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn control_that_was_taken_and_given_back_also_ends_it() {
        let setup = Setup::new().await;
        let listening = setup.listening(60);
        setup.until("page-7 Network.enable").await;
        setup.owner(|state| {
            state.take();
            state.give();
        });
        assert_eq!(listening.await.unwrap().unwrap_err().code, "taken_over");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lets_go_of_the_tab_when_nobody_listens_any_more() {
        let setup = Setup::new().await;
        let listening = setup.listening(60);
        setup.until("page-7 Network.enable").await;
        listening.abort();
        setup.until("_rpc_forwardDidClose:").await;
    }

    #[test]
    fn what_is_kept_goes_in_time() {
        let name = uuid::Uuid::new_v4().to_string();
        let dir = std::env::temp_dir().join(format!("ohand-net-{name}"));
        write(&dir, b"{}", Duration::from_secs(60)).unwrap();
        forget_old(&dir);
        let file = dir.join(FILE);
        assert!(file.exists());
        let far = now() + 100 * MOST_MINUTES * 60;
        for until in [
            "x\n{}",
            "a report without a time in front of it",
            &format!("{}\n{{}}", now()),
            &format!("{far}\n{{}}"),
        ] {
            fs::write(&file, until).unwrap();
            assert!(read(&dir).is_none());
            forget_old(&dir);
            assert!(!file.exists(), "{until}");
        }
        // It is just being written.
        for begun in ["", "17"] {
            fs::write(&file, begun).unwrap();
            assert!(read(&dir).is_none());
            forget_old(&dir);
            assert!(file.exists(), "{begun}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    mod recording;
}
