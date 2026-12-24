//! `ohand net`: what a Safari tab sends and receives.
//!
//! The process in the background reads it over the connection that it keeps, so
//! that other commands work meanwhile. While it reads, it looks again and again
//! whether the owner still allows it.

use std::{
    fs,
    io::{self, BufRead, BufReader},
    path::Path,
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
};
use crate::{
    check::visible_json,
    control::{Control, Link, Services},
    network::{self, Asked, Inspector, Report, Tab},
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
    /// Show what was heard last, or everything about one request
    Show {
        /// The number of a request
        request: Option<usize>,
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

/// The owner's rules, unless they forbid this now.
fn allowed(rules: &Rules) -> std::result::Result<Vec<String>, Why> {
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

/// The result as JSON. `left` ends once the person has heard enough or is gone.
/// When the owner forbids it halfway, nothing that was heard is handed out.
pub(super) async fn answer(
    ask: &Ask,
    rules: &Rules,
    control: &Control,
    services: Option<&Services>,
    say: impl Fn(&str),
    left: impl Future<Output = ()>,
) -> std::result::Result<Vec<u8>, Why> {
    let mut rules = rules.clone();
    // Control that was taken and given back meanwhile also ends it.
    rules.asked_at(rules.arrive()?);
    let protected = allowed(&rules)?;
    let services = services.ok_or_else(|| failed("this connection cannot read Safari"))?;
    let mut left = std::pin::pin!(left);
    let opening = async {
        connected(control, &say).await?;
        let connect = || services(network::SERVICE);
        let inspector = Inspector::over(connect, protected).await;
        inspector.map_err(|e| failed(&e.to_string()))
    };
    let mut inspector = tokio::select! {
        biased;
        why = refused(&rules) => return Err(why),
        () = &mut left => return Err(Why::new(Code::Stopped, "stopped before it began")),
        inspector = opening => inspector?,
    };
    let done = match ask {
        Ask::Tabs => tokio::select! {
            biased;
            why = refused(&rules) => return Err(why),
            tabs = inspector.tabs() => tabs.map(|tabs| visible_json(&tabs)),
        },
        Ask::Listen { tab, asked } => {
            let seconds = asked.time.as_secs();
            let began = || {
                say(&format!(
                    "Listening for up to {seconds} seconds. Load the page on the iPhone now."
                ));
            };
            let refused = async {
                refused(&rules).await;
            };
            let report = inspector.watch(*tab, asked, began, &mut left, refused);
            report.await.map(|report| report.json())
        }
    };
    allowed(&rules)?;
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
        NetAction::Show { request, json } => {
            let done = allowed(&rules).and_then(|_| show(dir, request, json));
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
    if why.code == Code::Protected.as_str() {
        forget(dir);
    }
    // Nothing was sent, so it only depends on the reason.
    let next = reason::next(Ending::Failed, &why.code);
    if as_json {
        let error = json!({"format": network::FORMAT, "version": network::VERSION, "error": why, "next": next});
        println!("{}", visible_json(&error));
    } else {
        eprintln!("error: {}", why.message);
        if let Some(next) = next {
            eprintln!("Next: {next}");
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

fn show(dir: &Path, number: Option<usize>, as_json: bool) -> std::result::Result<String, Why> {
    let nothing = || {
        Why::new(
            Code::NothingKept,
            "nothing is kept. Listen first: ohand net listen TAB",
        )
    };
    let report = read(dir).ok_or_else(nothing)?;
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

fn is_fresh(file: &mut impl BufRead) -> bool {
    let mut until = String::new();
    // Also not when the clock was changed.
    io::Read::take(file, 25).read_line(&mut until).is_ok()
        && until.trim_end().parse().is_ok_and(|until: u64| {
            let now = now();
            (now + 1..=now + MOST_MINUTES * 60).contains(&until)
        })
}

/// Whoever comes first deletes it: the next `ohand net`, or the process in the
/// background.
pub(super) fn forget_old(dir: &Path) {
    if let Ok(file) = fs::File::open(dir.join(FILE))
        && !is_fresh(&mut BufReader::new(file))
    {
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
            answer::{Ending, Request},
            saved::Address,
        },
        control::{Connect, Fault, Say},
        fake::Fake,
        network::tests::{Heard, services},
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
            let name = uuid::Uuid::new_v4().simple().to_string();
            // The path of a socket has to be short.
            let dir = std::env::temp_dir().join(format!("ohn-{}", &name[..8]));
            saved::secure(&dir).unwrap();
            let pairing = dir.join("pairing.plist");
            saved::write_new(&pairing, b"").unwrap();
            let address = Address::new("100.64.0.0".parse().unwrap(), 1, &pairing).unwrap();
            let (services, heard) = services();
            let phone = WithSafari(Fake::default(), services);
            let (folder, saved) = (dir.clone(), address.clone());
            let keeping = tokio::spawn(async move {
                keeper::keep(&folder, saved, phone, Duration::from_secs(60)).await
            });
            while keeper::describe(&dir).await.is_none() {
                assert!(!keeping.is_finished());
                sleep(Duration::from_millis(5)).await;
            }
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
        // Nothing is kept, also not what was there before.
        heard(&setup.dir, &answer, 0, false).unwrap();
        assert!(!setup.dir.join(FILE).exists());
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
            "",
            "x\n{}",
            &format!("{}\n{{}}", now()),
            &format!("{far}\n{{}}"),
        ] {
            fs::write(&file, until).unwrap();
            assert!(read(&dir).is_none());
            forget_old(&dir);
            assert!(!file.exists(), "{until}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
