//! `ohand update`: puts a new version in place of this one when the owner says so, and
//! the old one back when the new one does not work here.
//!
//! Nothing is replaced before it is certain who built the new one. The script that
//! installed this version replaces it, because it knows what it installed and what
//! starts at login. This process is still the old version, and stays until the end.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime},
};

use serde_json::Value;
use tokio::{
    process::Command,
    time::{Instant, sleep, timeout},
};

use super::{
    attested::{self, Signer},
    keeper, question,
    saved::{self, Address},
    setup::words::{Line, Words},
    terminal::{Terminal, letter},
    versions::{self, Version},
    why::{self, Why},
};
use crate::{
    ending::asked_to_end,
    phone::{Error, Result},
    serve::{
        begin::{self, Change},
        handover::{self, LetGo},
        invite,
        state::Store,
    },
};

const DOWNLOADS: &str = "https://github.com/oobg/orchardhand/releases/download";
/// The release workflow gives its files these names. They have to stay, because every
/// `ohand` that is out there asks for them.
const ATTESTATIONS: &str = "attestation.json";
/// Much more than a release has.
const LARGEST: usize = 300 << 20;
/// Without a word from the server.
const SILENCE: Duration = Duration::from_secs(30);
/// For a command or batch that is running.
const TASK: Duration = Duration::from_secs(10 * 60);
/// For an iPhone that does not answer when the owner takes control.
const LETTING_GO: Duration = Duration::from_secs(40);
const ONE_LOOK: Duration = Duration::from_secs(60);
/// A new program can be checked by the system before it runs the first time.
const WORKING: Duration = Duration::from_secs(120);
const PAUSE: Duration = Duration::from_secs(2);
const REMIND: Duration = Duration::from_secs(30);

/// Archive names shared by the updater and the check of a release draft.
const PACKAGES: [(&str, &str, &str); 5] = [
    ("macos", "aarch64", "ohand-aarch64-apple-darwin.tar.gz"),
    ("macos", "x86_64", "ohand-x86_64-apple-darwin.tar.gz"),
    ("linux", "x86_64", "ohand-x86_64-unknown-linux-gnu.tar.gz"),
    ("linux", "aarch64", "ohand-aarch64-unknown-linux-gnu.tar.gz"),
    ("windows", "x86_64", "ohand-x86_64-pc-windows-msvc.zip"),
];

fn package() -> Option<&'static str> {
    use std::env::consts::{ARCH, OS};
    if OS == "linux" && !cfg!(target_env = "gnu") {
        return None;
    }
    PACKAGES
        .into_iter()
        .find_map(|(os, arch, name)| (os == OS && arch == ARCH).then_some(name))
}

const PROGRAM: &str = if cfg!(windows) { "ohand.exe" } else { "ohand" };
/// The version before, in the folder [`UPDATE`] while the new one is tried.
const OLD: &str = if cfg!(windows) {
    "old-ohand.exe"
} else {
    "old-ohand"
};
const UPDATE: &str = "update";

/// Only the owner can answer, so there is no option for it. It is a rule for agents and
/// no lock: one that can type in a terminal could type this too.
pub async fn run(dir: &Path, terminal: &Terminal) -> Result<()> {
    let given = |name: &&str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    ask_owner(&Here::new(dir)?, ELSEWHERE.iter().any(given), terminal).await
}

async fn ask_owner(here: &Here, is_elsewhere: bool, terminal: &Terminal) -> Result<()> {
    let (dir, this) = (&here.dir, here.this);
    let newest = versions::ask_at(dir, &here.releases.newest).await?;
    let only_tell =
        |is_far| terminal.show(&versions::answer(newest, this, is_far, terminal.language()));
    let Some(new) = newest.filter(|newest| *newest > this) else {
        only_tell(false);
        return Ok(());
    };
    let is_far = is_far(Address::load(dir)?.as_ref(), is_elsewhere) || is_agents(dir);
    if !terminal.is_there() || is_far || package().is_none() || !here.is_ours().await {
        only_tell(is_far);
        return Ok(());
    }
    let version = |line| Words::with(line, new.to_string());
    terminal.say(&version(Line::UpdateAsks));
    loop {
        terminal.forget_lines().await;
        let Some(line) = question::waiting(dir, terminal.line()).await else {
            return Ok(());
        };
        match letter(&line).as_str() {
            "y" => {
                let work = here.install(new, terminal);
                let every = here.remind;
                return terminal.reminding(every, Line::UpdateGoesOn, work).await;
            }
            "l" => terminal.say(&Line::UpdateLater.into()),
            "s" => {
                versions::skip(dir, new)?;
                terminal.say(&version(Line::UpdateSkipped));
            }
            "n" => {
                versions::switch(dir, false)?;
                terminal.say(&Line::UpdateOff.into());
            }
            other => {
                terminal.say(&match other {
                    "w" => Words::with(Line::UpdateNews, new.page()),
                    _ => Line::UpdateNotUnderstood.into(),
                });
                terminal.say(&Line::UpdateLetters.into());
                continue;
            }
        }
        return Ok(());
    }
}

/// These name another way to the iPhone than the saved one.
pub const ELSEWHERE: [&str; 4] = [
    "OHAND_HOST",
    "OHAND_PAIRING_FILE",
    "OHAND_RUNNER",
    "OHAND_PROXY",
];

/// An agent in the cloud has `ohand` to itself and reaches the iPhone through a proxy. Who
/// may say yes there is not decided yet, so it only hears of a new version.
fn is_far(saved: Option<&Address>, is_elsewhere: bool) -> bool {
    is_elsewhere || saved.is_some_and(|address| address.proxy.is_some())
}

/// While this file is there, the computer is that of an agent. It is no part of the saved
/// iPhone, because `ohand use` writes that anew and an older version has to read it.
const AGENTS: &str = "agents-computer";

/// Only an agent's computer gets its pairing from another one, so that is where this is
/// noted. A pairing file that somebody moved here by hand leaves no such trace.
pub fn note_agents(dir: &Path) -> std::io::Result<()> {
    saved::secure(dir)?;
    saved::write_private(&dir.join(AGENTS), b"")
}

/// Also when that cannot be found out.
fn is_agents(dir: &Path) -> bool {
    !matches!(dir.join(AGENTS).try_exists(), Ok(false))
}

/// What is installed here.
struct Here {
    dir: PathBuf,
    program: PathBuf,
    this: Version,
    releases: Releases,
    /// Only for tests: what the scripts and programs see differently.
    env: Vec<(&'static str, OsString)>,
    task: Duration,
    working: Duration,
    /// How long it may be quiet.
    remind: Duration,
}

/// Whether this file, under this name, has this attestation for this version.
#[cfg(test)]
type IsSigned = fn(&str, &[u8], &str, Version) -> bool;

/// Where the releases are. Only tests have others than the ones on GitHub.
struct Releases {
    newest: String,
    downloads: String,
    /// Nobody but the release workflow can make an attestation that is good, so a test has
    /// to bring its own signer to see what comes after the check.
    #[cfg(test)]
    is_signed: Option<IsSigned>,
}

impl Releases {
    fn on_github() -> Self {
        Self {
            newest: versions::NEWEST.into(),
            downloads: DOWNLOADS.into(),
            #[cfg(test)]
            is_signed: None,
        }
    }

    fn check(
        &self,
        package: &str,
        archive: &[u8],
        attestations: &str,
        new: Version,
    ) -> std::result::Result<(), String> {
        #[cfg(test)]
        if let Some(is_signed) = self.is_signed {
            return match is_signed(package, archive, attestations, new) {
                true => Ok(()),
                false => Err("the signer of the test did not sign this".into()),
            };
        }
        attested::check(package, archive, attestations, &Signer::of_release(new))
    }
}

fn failed(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("{what}: {e}"))
}

impl Here {
    fn new(dir: &Path) -> Result<Self> {
        Ok(Self {
            dir: dir.to_owned(),
            program: std::env::current_exe().map_err(|e| failed("cannot find ohand", e))?,
            this: Version::of_this(),
            releases: Releases::on_github(),
            env: Vec::new(),
            task: TASK,
            working: WORKING,
            remind: REMIND,
        })
    }

    async fn change(&self, change: Change<'_>) -> Result<()> {
        begin::change(change, &self.env).await
    }

    /// Whether the script installed this program, and nobody changed it since.
    async fn is_ours(&self) -> bool {
        self.change(Change::Look(&self.program)).await.is_ok()
    }

    async fn install(&self, new: Version, terminal: &Terminal) -> Result<()> {
        // Never an older one, whoever says that it is new.
        if new <= self.this {
            return Err(why::NOT_NEWER.error(&[&new.to_string(), &self.this.to_string()]));
        }
        // Two at once would each keep the program of the other as the old one.
        let _one = saved::lock(&self.dir, "update")?;
        let every = self.remind.as_secs().to_string();
        terminal.say(&Words::with(Line::UpdateBegins, every));
        self.wait_for_task(terminal).await?;
        let had_iphone = self.works().await.map_err(|why| self.with_old(&why))?;
        terminal.say(&Line::UpdateGets.into());
        let work = Work::new(&self.dir)?;
        let next = self.releases.fetch(new, &work.0).await?;
        // Something may have begun while that took its time.
        self.wait_for_task(terminal).await?;
        self.swap(new, &next, had_iphone, &work, terminal).await
    }

    /// `true` when there is an iPhone to try the new version with. Without a look at it
    /// before, nobody could tell afterwards whose fault it is.
    async fn has_iphone(&self) -> Result<bool> {
        if Address::load(&self.dir)?.is_none() {
            return Ok(false);
        }
        let why = match self.look().await {
            Some(status) if status["connected"] == true => return Ok(true),
            Some(status) => status["reason"]["message"].as_str().map(by_status),
            None => None,
        };
        let why = why.unwrap_or_else(|| why::NO_STATUS.text(&[]));
        Err(why::NOT_REACHED.error(&[&why]))
    }

    /// What [`Self::has_iphone`] says, when this version works. Only then does nobody need
    /// the old one any more that an update left behind.
    async fn works(&self) -> Result<bool> {
        if !self.says(self.this).await {
            return Err(why::OTHER_VERSION.error(&[&self.this.to_string()]));
        }
        self.has_iphone().await
    }

    /// Adds where the version before this one is, if an update was cut off.
    fn with_old(&self, why: &Error) -> Error {
        let old = self.dir.join(UPDATE).join(OLD);
        if !old.exists() {
            return Error::Invalid(why.to_string());
        }
        why::OLD_IS_KEPT.error(&[&why.to_string(), &old.display().to_string()])
    }

    async fn says(&self, version: Version) -> bool {
        let said = self.ask(&["--version"]).await;
        said.is_some_and(|said| {
            String::from_utf8_lossy(&said.stdout).trim() == format!("ohand {version}")
        })
    }

    async fn wait_for_task(&self, terminal: &Terminal) -> Result<()> {
        let until = Instant::now() + self.task;
        let mut is_told = false;
        while (self.look().await).is_some_and(|status| is_busy(&status)) {
            if Instant::now() > until {
                return Err(why::STILL_IN_USE.error(&[]));
            }
            if !std::mem::replace(&mut is_told, true) {
                terminal.say(&minutes(Line::UpdateWaits, self.task));
            }
            sleep(PAUSE).await;
        }
        Ok(())
    }

    /// Runs the program that is installed now, whichever version that is.
    async fn ask(&self, args: &[&str]) -> Option<std::process::Output> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .envs(self.env.iter().cloned())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        begin::apart(&mut command);
        timeout(ONE_LOOK, command.output()).await.ok()?.ok()
    }

    async fn look(&self) -> Option<Value> {
        let answer = self.ask(&["status", "--json"]).await?;
        serde_json::from_slice(&answer.stdout).ok()
    }

    /// From here on, nothing ends it halfway.
    async fn swap(
        &self,
        new: Version,
        next: &Path,
        had_iphone: bool,
        work: &Work,
        terminal: &Terminal,
    ) -> Result<()> {
        let store = Store::open(&self.dir)?;
        let is_served = handover::is_served(&store);
        if is_served {
            if self.change(Change::IsAtLogin).await.is_err() {
                return Err(why::SERVED_ELSEWHERE.error(&[]));
            }
            if !begin::can_be_at_login() {
                return Err(why::OTHER_FOLDER.error(&[]));
            }
        }
        // It would not connect, so nobody could tell whether the new version works.
        if is_served && store.read()?.is_taken() {
            return Err(why::GIVE_FIRST.error(&[]));
        }
        let old = work.0.join(OLD);
        fs::copy(&self.program, &old).map_err(|e| failed("cannot copy ohand", e))?;

        let say = terminal.voice();
        let _patient = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
            loop {
                asked_to_end().await;
                say(&Line::UpdateHalfway.into());
            }
        }));
        let mut control = Control::default();
        control.take(&store)?;
        let version = |line| Words::with(line, new.to_string());
        terminal.say(&version(Line::UpdateInstalls));
        if had_iphone {
            terminal.say(&minutes(Line::UpdateTries, self.working));
        }
        let tried = self
            .replace(next, Some(new), had_iphone, is_served, &store, &mut control)
            .await;
        let ended = match tried {
            Ok(Seen::Works) => Ok(version(Line::UpdateDone)),
            Ok(Seen::Nothing) => Ok(version(Line::UpdateDoneUnseen)),
            Err(why) if is_same(&self.program, &old) => {
                Err(why::THIS_STAYS.error(&[&why.to_string()]))
            }
            Err(why) => {
                terminal.say(&Line::UpdateGoesBack.into());
                // Without it, the old one comes back all the same.
                if let Some(warning) = control.take_again(&store) {
                    terminal.say(&warning.into());
                }
                let back = self
                    .replace(&old, None, had_iphone, is_served, &store, &mut control)
                    .await;
                let (new, this) = (new.to_string(), self.this.to_string());
                let why = why.to_string();
                Err(match back {
                    Ok(_) => why::IS_BACK.error(&[&new, &this, &why]),
                    Err(e) if is_same(&self.program, &old) => {
                        why::IS_BACK_AND_BAD.error(&[&new, &why, &this, &e.to_string()])
                    }
                    Err(e) => {
                        let old = work.keep(&old).display().to_string();
                        why::NOT_BACK.error(&[&new, &why, &e.to_string(), &old])
                    }
                })
            }
        };
        control.give(&store);
        if control.is_left(&store) {
            terminal.say(&Line::UpdateControlStays.into());
        }
        ended.map(|words| terminal.say(&words))
    }

    /// Puts it there and sees whether it works. The agents get control back in between: a
    /// server that starts while the owner has control does not connect to the iPhone.
    async fn replace(
        &self,
        program: &Path,
        version: Option<Version>,
        had_iphone: bool,
        is_served: bool,
        store: &Store,
        control: &mut Control,
    ) -> Result<Seen> {
        keeper::stop_unless_served(&self.dir).await?;
        let server = is_served.then(|| Before::of(store));
        self.put(program).await?;
        if let Some(version) = version
            && !self.says(version).await
        {
            return Err(why::NO_VERSION_SAID.error(&[]));
        }
        let until = Instant::now() + self.working;
        while server.as_ref().is_some_and(|before| !before.serves_again()) {
            if Instant::now() > until {
                return Err(why::SERVER_STAYED_OFF.error(&[]));
            }
            sleep(PAUSE).await;
        }
        control.give(store);
        // The owner may have taken it meanwhile, on the iPhone for example, or it could not
        // be returned. Then a server cannot connect, and that says nothing against the new
        // version.
        if is_served && store.read()?.is_taken() {
            return Ok(Seen::Nothing);
        }
        if had_iphone {
            self.reaches_iphone().await?;
        }
        Ok(Seen::Works)
    }

    async fn put(&self, program: &Path) -> Result<()> {
        let replaced = &self.program;
        self.change(Change::Replace { replaced, program }).await
    }

    async fn reaches_iphone(&self) -> Result<()> {
        let began = Instant::now();
        loop {
            // One that does not answer looks as if it were busy, so that is not enough. But
            // an agent may go on with its work already.
            let (why, longest) = match self.look().await {
                Some(status) if is_busy(&status) => (why::HANGS.text(&[]), self.task),
                Some(status) if status["connected"] == true => return Ok(()),
                Some(status) => {
                    let said = status["reason"]["message"].as_str();
                    let why = said.map_or_else(|| why::NOT_CONNECTED.text(&[]), by_status);
                    (why, self.working)
                }
                None => (why::NO_STATUS.text(&[]), self.working),
            };
            if began.elapsed() > longest {
                return Err(Error::Invalid(why));
            }
            sleep(PAUSE).await;
        }
    }
}

fn by_status(why: &str) -> String {
    why::STATUS_SAID.text(&[why])
}

fn minutes(line: Line, time: Duration) -> Words {
    Words::with(line, (time.as_secs() / 60).to_string())
}

fn is_busy(status: &Value) -> bool {
    let code = &status["reason"]["code"];
    code == "in_use" || code == "other_ohand"
}

/// The server that ran before a change. The next one writes its own file.
struct Before<'a> {
    store: &'a Store,
    noted: Option<SystemTime>,
}

impl<'a> Before<'a> {
    fn of(store: &'a Store) -> Self {
        let noted = invite::noted(store);
        Self { store, noted }
    }

    fn serves_again(&self) -> bool {
        let now = invite::noted(self.store);
        now.is_some() && now != self.noted && handover::is_served(self.store)
    }
}

fn is_same(one: &Path, other: &Path) -> bool {
    matches!((fs::read(one), fs::read(other)), (Ok(one), Ok(other)) if one == other)
}

/// What is known about a program that was put there.
#[derive(Debug, PartialEq)]
enum Seen {
    Works,
    /// The owner has control, so a server does not connect.
    Nothing,
}

/// The owner has control while the program is replaced, so that no agent does anything
/// in between.
#[derive(Default)]
struct Control {
    /// Whether it was ever taken here.
    was_taken: bool,
    returns: Option<handover::Returns>,
}

impl Control {
    /// Nothing when the owner has it already. When it is not certain that everything
    /// stopped, only the owner returns it.
    fn take(&mut self, store: &Store) -> Result<()> {
        if store.read()?.is_taken() {
            return Ok(());
        }
        let mut take = handover::take(store)?;
        self.was_taken = true;
        let returns = take.returns.take();
        let let_go = match &take.trouble {
            None => handover::wait(store, &take, LETTING_GO),
            Some(_) => LetGo::Unknown,
        };
        if !matches!(let_go, LetGo::NoServer | LetGo::Released) {
            return Err(why::MAY_STILL_MOVE.error(&[]));
        }
        self.returns = returns;
        Ok(())
    }

    /// For putting the old version back, which goes on without it. Says what the owner has
    /// to know then.
    fn take_again(&mut self, store: &Store) -> Option<Line> {
        self.take(store).err()?;
        Some(if store.read().is_ok_and(|state| state.is_taken()) {
            Line::UpdateMayMove
        } else {
            Line::UpdateNoControl
        })
    }

    /// Only what was taken here. It stays with the owner when they took it meanwhile, or
    /// when a new version wrote settings that this one cannot read. The next call tries
    /// again, so [`Self::is_left`] says in the end what became of it.
    fn give(&mut self, store: &Store) {
        self.returns.take_if(|returns| returns.give(store).is_ok());
    }

    /// Whether the owner has control after it was taken here. Also when nobody can tell.
    fn is_left(&self, store: &Store) -> bool {
        self.was_taken && store.read().map_or(true, |state| state.is_taken())
    }
}

/// A folder for the new and the old program, until this is dropped.
struct Work(PathBuf);

impl Work {
    fn new(dir: &Path) -> Result<Self> {
        let work = dir.join(UPDATE);
        let failed = |e| failed("cannot make a folder for the update", e);
        // From an update that was cut off. Only one runs at a time.
        match fs::remove_dir_all(&work) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e)),
            _ => {}
        }
        saved::secure(dir).map_err(failed)?;
        fs::create_dir(&work).map_err(failed)?;
        Ok(Self(work))
    }

    /// Out of the way of the next update.
    fn keep(&self, old: &Path) -> PathBuf {
        let kept = self.0.with_file_name(OLD);
        match fs::rename(old, &kept) {
            Ok(()) => kept,
            Err(_) => old.to_owned(),
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Releases {
    /// The program of this version, once it is certain that our workflow built it.
    async fn fetch(&self, new: Version, work: &Path) -> Result<PathBuf> {
        let from = &self.downloads;
        let package = package().ok_or_else(|| Error::Invalid("there is no file for it".into()))?;
        let client = reqwest::Client::builder()
            .connect_timeout(SILENCE)
            .read_timeout(SILENCE)
            .https_only(from.starts_with("https://"))
            .build();
        let client = client.map_err(|e| failed("cannot download", e))?;
        let get = async |name: &str| {
            let got = download(&client, &format!("{from}/v{new}/{name}")).await;
            got.map_err(|why| why::CANNOT_GET.error(&[name, &why]))
        };
        let attestations = get(ATTESTATIONS).await?;
        let archive = get(package).await?;
        // Before a byte of it is used. What is checked is also what is unpacked.
        let attestations = String::from_utf8_lossy(&attestations);
        self.check(package, &archive, &attestations, new)
            .map_err(|why| why::NOT_PROVEN.error(&[package, &why, &new.page()]))?;
        let file = work.join(package);
        saved::write_new(&file, &archive).map_err(|e| failed("cannot save it", e))?;
        unpack(&file, work).await
    }
}

async fn download(client: &reqwest::Client, address: &str) -> std::result::Result<Vec<u8>, String> {
    // The error of the library would repeat the address.
    let because = |e: reqwest::Error, other: Why| match e.status() {
        Some(status) => why::GITHUB_SAID.text(&[status.as_str()]),
        None if e.is_timeout() => why::TOOK_TOO_LONG.text(&[]),
        None => other.text(&[]),
    };
    let why = |e| because(e, why::NO_GITHUB);
    let answer = client.get(address).send().await;
    let mut answer = answer.and_then(|a| a.error_for_status()).map_err(why)?;
    let mut data = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|e| because(e, why::CUT_OFF))? {
        if data.len() + part.len() > LARGEST {
            return Err(why::TOO_LARGE.text(&[]));
        }
        data.extend_from_slice(&part);
    }
    Ok(data)
}

/// Every system that has a release has this program, and on Windows it reads ZIP too.
async fn unpack(archive: &Path, to: &Path) -> Result<PathBuf> {
    let tar = match std::env::var_os("SystemRoot") {
        Some(windows) if cfg!(windows) => Path::new(&windows).join("System32").join("tar.exe"),
        _ => "tar".into(),
    };
    let done = Command::new(tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(to)
        .arg(PROGRAM)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| failed("cannot unpack it", e))?;
    let program = to.join(PROGRAM);
    if !done.status.success() || !program.is_file() {
        return Err(why::CANNOT_UNPACK.error(&[]));
    }
    Ok(program)
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;
    use crate::{cli::setup::words::Language, serve::state::temporary};

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    /// Run on the tagged checkout before publishing. Nothing is unpacked or installed.
    #[test]
    #[ignore = "needs the draft release assets in OHAND_RELEASE_DIR"]
    fn verify_release_draft() {
        use sha2::{Digest, Sha256};

        let dir = PathBuf::from(std::env::var_os("OHAND_RELEASE_DIR").expect("OHAND_RELEASE_DIR"));
        let sums = fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
        let bundle = fs::read_to_string(dir.join(ATTESTATIONS)).unwrap();
        assert!(bundle.len() <= LARGEST);
        let releases = Releases::on_github();
        assert_eq!(sums.lines().count(), PACKAGES.len());
        for (_, _, name) in PACKAGES {
            let file = fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(file.len() <= LARGEST, "{name} is too large to update");
            let line = format!("{:x}  {name}", Sha256::digest(&file));
            assert!(sums.lines().any(|sum| sum == line), "expected {line}");
            releases
                .check(name, &file, &bundle, Version::of_this())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    struct Reply {
        head: String,
        body: Vec<u8>,
    }

    impl Reply {
        fn new(status: &str, body: &[u8]) -> Self {
            Self::long(status, body, body.len())
        }

        fn long(status: &str, body: &[u8], length: usize) -> Self {
            Self {
                head: format!("{status}\r\ncontent-length: {length}"),
                body: body.to_vec(),
            }
        }
    }

    /// Answers each address in the way that it is told to.
    async fn serve(answer: impl Fn(&str) -> Reply + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(client.read_u8().await.unwrap());
                }
                let request = String::from_utf8(request).unwrap();
                let Reply { head, body } = answer(request.split(' ').nth(1).unwrap());
                let head = format!("HTTP/1.1 {head}\r\nconnection: close\r\n\r\n");
                let _ = client.write_all(head.as_bytes()).await;
                let _ = client.write_all(&body).await;
            }
        });
        address
    }

    /// Answers with what is under the end of the address.
    async fn github(files: Vec<(&'static str, Vec<u8>)>) -> Releases {
        let downloads = serve(move |path| {
            let file = files.iter().find(|(name, _)| path.ends_with(name));
            file.map_or_else(
                || Reply::new("404 No", b""),
                |(_, body)| Reply::new("200 OK", body),
            )
        });
        Releases {
            downloads: downloads.await,
            ..Releases::on_github()
        }
    }

    /// Like `tar` in the release workflow. On Windows that is a ZIP file.
    fn pack(archive: &Path, from: &Path, names: &[&str]) {
        let mut tar = std::process::Command::new("tar");
        tar.arg("-acf").arg(archive).arg("-C").arg(from).args(names);
        assert!(tar.status().unwrap().success());
    }

    /// Only the release workflow could make a good one, so this sees the refusals.
    #[tokio::test]
    async fn what_nobody_signed_is_not_even_saved() {
        let Some(package) = package() else { return };
        let real = include_bytes!("../../tests/attestations/one.jsonl").to_vec();
        for (files, why) in [
            (vec![], "404"),
            (
                vec![(package, b"new".to_vec())],
                "Cannot get attestation.json",
            ),
            (vec![(ATTESTATIONS, real.clone())], package),
            (
                vec![(package, b"new".to_vec()), (ATTESTATIONS, real)],
                "cannot prove who built",
            ),
            (
                vec![(package, b"new".to_vec()), (ATTESTATIONS, b"{}".to_vec())],
                "cannot prove who built",
            ),
        ] {
            let store = temporary();
            let work = Work::new(store.dir()).unwrap();
            let new = version("999.0.0");
            let got = github(files).await.fetch(new, &work.0).await;
            let said = got.unwrap_err().to_string();
            assert!(said.contains(why), "{said}");
            assert!(said.contains("nothing was changed"), "{said}");
            assert_eq!(fs::read_dir(&work.0).unwrap().count(), 0);
        }
    }

    #[test]
    fn next_to_an_agent_in_the_cloud_it_only_tells() {
        let mut address = Address {
            host: "100.64.0.1".parse().unwrap(),
            port: 1,
            pairing_file: "x".into(),
            proxy: None,
        };
        assert!(!is_far(None, false));
        assert!(!is_far(Some(&address), false));
        assert!(is_far(Some(&address), true));
        address.proxy = Some("http://127.0.0.1:1".parse().unwrap());
        assert!(is_far(Some(&address), false));
    }

    #[tokio::test]
    async fn unpacks_only_the_program() {
        let store = temporary();
        let work = Work::new(store.dir()).unwrap();
        let from = store.dir().join("from");
        fs::create_dir(&from).unwrap();
        for name in [PROGRAM, "LICENSE"] {
            fs::write(from.join(name), name).unwrap();
        }
        let archive = store.dir().join(package().unwrap_or("x.tar.gz"));
        pack(&archive, &from, &["LICENSE"]);
        assert!(unpack(&archive, &work.0).await.is_err());
        pack(&archive, &from, &[PROGRAM, "LICENSE"]);
        let program = unpack(&archive, &work.0).await.unwrap();
        assert_eq!(fs::read_to_string(program).unwrap(), PROGRAM);
        assert!(!work.0.join("LICENSE").exists());
        let folder = work.0.clone();
        drop(work);
        assert!(!folder.exists());
    }

    /// With the real install script in a home folder of its own, and programs that only
    /// say what they are told to.
    mod swapping {
        use std::{
            collections::HashMap,
            sync::{Arc, LazyLock, Mutex, PoisonError},
        };

        use tokio::{
            io::{AsyncBufReadExt, BufReader},
            sync::mpsc,
        };
        use tokio_util::task::AbortOnDropHandle;

        use super::*;

        struct Home {
            store: Store,
            here: Here,
        }

        const CONNECTS: &str = r#"{"connected": true}"#;
        const FAILS: &str = r#"{"connected": false, "reason": {"code": "x", "message": "no way"}}"#;
        const BUSY: &str = r#"{"connected": false, "reason": {"code": "in_use"}}"#;
        /// Names the folder where a program looks for the two files below.
        const FOLDER: &str = "OHAND_PRETEND";
        /// While it is there, every program says that the iPhone is in use.
        const IN_USE: &str = "in-use";
        /// With it, a program that says its version writes the file of a server that starts.
        const STARTS: &str = "starts";

        /// A program for this system. It also runs until its input ends, when asked to.
        fn says(version: &str, status: &str) -> Vec<u8> {
            if cfg!(windows) {
                return compiled(version, status);
            }
            format!(
                "#!/bin/sh\ncase \"$1\" in\n--version) if [ -e \"${FOLDER}/{STARTS}\" ]; then : > \
                 \"${FOLDER}/serving.json\"; fi; echo 'ohand {version}' ;;\nstatus) if [ -e \
                 \"${FOLDER}/{IN_USE}\" ]; then echo '{BUSY}'; else echo '{status}'; fi ;;\nhold) \
                 echo runs; read -r _ || : ;;\nesac\n"
            )
            .into_bytes()
        }

        /// Windows only runs real programs. The compiler is there, because it made this test.
        fn compiled(version: &str, status: &str) -> Vec<u8> {
            static MADE: LazyLock<Mutex<HashMap<String, Vec<u8>>>> = LazyLock::new(Mutex::default);
            let source = format!(
                r#"
                use std::{{env, fs, io, path::PathBuf}};
                fn main() {{
                    let folder = PathBuf::from(env::var_os({FOLDER:?}).unwrap_or_default());
                    match env::args().nth(1).as_deref() {{
                        Some("--version") => {{
                            if folder.join({STARTS:?}).exists() {{
                                fs::write(folder.join("serving.json"), "").unwrap();
                            }}
                            println!("ohand {{}}", {version:?});
                        }}
                        Some("status") => {{
                            let is_busy = folder.join({IN_USE:?}).exists();
                            println!("{{}}", if is_busy {{ {BUSY:?} }} else {{ {status:?} }});
                        }}
                        Some("hold") => {{
                            println!("runs");
                            io::stdin().read_line(&mut String::new()).unwrap();
                        }}
                        _ => {{}}
                    }}
                }}
                "#
            );
            let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
            let make = |source: &String| {
                let folder = temporary();
                let (text, program) = (folder.dir().join("a.rs"), folder.dir().join(PROGRAM));
                fs::write(&text, source).unwrap();
                let mut rustc = std::process::Command::new("rustc");
                rustc.args(["--edition", "2021", "-o"]).arg(&program);
                let done = rustc.arg(&text).output().unwrap();
                let why = String::from_utf8_lossy(&done.stderr);
                assert!(done.status.success(), "{why}");
                fs::read(&program).unwrap()
            };
            made.entry(source).or_insert_with_key(make).clone()
        }

        /// So that a mistake in the programs for Windows shows on every system.
        #[cfg(unix)]
        #[test]
        fn both_kinds_of_programs_say_the_same() {
            let store = temporary();
            let folder = store.dir();
            let serving = folder.join("serving.json");
            let run = |program: &[u8], args: &[&str]| {
                let file = folder.join("program");
                write_program(&file, program);
                let mut command = std::process::Command::new(&file);
                let done = command.args(args).env(FOLDER, folder);
                let done = done.stdin(Stdio::null()).output().unwrap();
                assert!(done.status.success());
                let has_started = fs::remove_file(&serving).is_ok();
                (String::from_utf8(done.stdout).unwrap(), has_started)
            };
            let (one, other) = (says("1.2.3", FAILS), compiled("1.2.3", FAILS));
            for file in ["", STARTS, IN_USE] {
                if !file.is_empty() {
                    fs::write(folder.join(file), "").unwrap();
                }
                for args in [&["--version"][..], &["status", "--json"], &["hold"]] {
                    let said = run(&one, args);
                    assert_eq!(run(&other, args), said, "{file} {args:?}");
                    assert!(!said.0.is_empty());
                }
            }
        }

        #[cfg(unix)]
        use crate::program::write_program;

        #[cfg(windows)]
        fn write_program(file: &Path, program: &[u8]) {
            fs::write(file, program).unwrap();
        }

        impl Home {
            async fn with(old: &[u8]) -> Self {
                let store = temporary();
                let home = store.dir().join("home");
                fs::create_dir(&home).unwrap();
                let mut path = std::env::var_os("PATH").unwrap();
                let (env, program) = if cfg!(windows) {
                    let local = home.join("local");
                    let program = local.join("Programs").join("orchardhand").join(PROGRAM);
                    let env = vec![
                        ("USERPROFILE", home.into_os_string()),
                        ("LOCALAPPDATA", local.into_os_string()),
                    ];
                    (env, program)
                } else {
                    path.push(":/usr/bin:/bin");
                    let env = vec![
                        ("HOME", home.clone().into_os_string()),
                        ("XDG_CONFIG_HOME", home.join("config").into_os_string()),
                        ("PATH", path),
                    ];
                    (env, home.join(".local/bin").join(PROGRAM))
                };
                let mut here = Here {
                    dir: store.dir().to_owned(),
                    program,
                    this: version("1.0.0"),
                    releases: Releases::on_github(),
                    env,
                    task: Duration::from_millis(10),
                    working: Duration::from_millis(10),
                    // `says_now_and_then_that_it_goes_on` is about that.
                    remind: Duration::from_secs(60 * 60),
                };
                here.env
                    .insert(0, (FOLDER, store.dir().as_os_str().to_owned()));
                let this = Self { store, here };
                let first = this.program("first", old);
                let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
                let mut script = if cfg!(windows) {
                    let mut script = Command::new("powershell.exe");
                    script
                        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                        .arg(scripts.join("install.ps1"))
                        .args(["-NoSetup", "-From"])
                        .env_remove("PSModulePath");
                    script
                } else {
                    let mut script = Command::new("bash");
                    script
                        .arg(scripts.join("install.sh"))
                        .args(["--no-setup", "--from"]);
                    script
                };
                script
                    .arg(first)
                    .envs(this.here.env.iter().cloned())
                    .env_remove("OHAND_INSTALL_DIR");
                let done = script.stdin(Stdio::null()).output().await.unwrap();
                let why = String::from_utf8_lossy(&done.stderr);
                assert!(done.status.success(), "{why}");
                assert_eq!(this.installed(), old);
                this
            }

            fn program(&self, name: &str, program: &[u8]) -> PathBuf {
                let file = self.store.dir().join(name);
                write_program(&file, program);
                file
            }

            /// Not through the script.
            #[cfg(unix)]
            async fn overwrite(&self, program: &[u8]) {
                write_program(&self.here.program, program);
            }

            /// Not through the script. Windows can hold a program for a moment after it ended.
            #[cfg(windows)]
            async fn overwrite(&self, program: &[u8]) {
                for _ in 0..50 {
                    if fs::write(&self.here.program, program).is_ok() {
                        return;
                    }
                    sleep(Duration::from_millis(100)).await;
                }
                panic!("the program is still in use");
            }

            async fn swap(&self, next: &[u8]) -> Result<()> {
                let next = self.program("next", next);
                let work = Work::new(&self.here.dir).unwrap();
                let new = version("2.0.0");
                let terminal = Terminal::new();
                let done = self.here.swap(new, &next, true, &work, &terminal).await;
                // The script still knows it, so that the next update works too.
                assert!(self.here.is_ours().await);
                assert!(!self.store.read().unwrap().is_taken());
                done
            }

            fn save_iphone(&self) {
                let pairing = self.store.dir().join("pairing.plist");
                saved::write_new(&pairing, b"").unwrap();
                Address {
                    host: "100.64.0.1".parse().unwrap(),
                    port: 1,
                    pairing_file: pairing,
                    proxy: None,
                }
                .save(self.store.dir())
                .unwrap();
            }

            fn installed(&self) -> Vec<u8> {
                fs::read(&self.here.program).unwrap()
            }
        }

        #[tokio::test]
        async fn a_version_that_works_stays() {
            let home = Home::with(&says("1.0.0", CONNECTS)).await;
            assert!(home.here.is_ours().await);
            let new = says("2.0.0", CONNECTS);
            home.swap(&new).await.unwrap();
            assert_eq!(home.installed(), new);
        }

        #[tokio::test]
        async fn a_version_that_does_not_work_goes_again() {
            let old = says("1.0.0", CONNECTS);
            let home = Home::with(&old).await;
            for (new, why) in [
                (says("2.0.0", FAILS), "no way"),
                // Another version than was wanted.
                (says("1.5.0", CONNECTS), "does not say its version"),
                (says("2.0.0", "?"), "did not answer"),
            ] {
                let said = home.swap(&new).await.unwrap_err().to_string();
                assert!(said.contains(why) && said.contains("is back"), "{said}");
                assert_eq!(home.installed(), old);
            }
            // It does not even run, so the script leaves the old one.
            let said = home.swap(b"nothing").await.unwrap_err().to_string();
            assert!(said.contains("still there"), "{said}");
            assert_eq!(home.installed(), old);
        }

        #[tokio::test]
        async fn an_older_version_is_never_installed() {
            let old = says("1.0.0", CONNECTS);
            let home = Home::with(&old).await;
            for new in ["1.0.0", "0.9.9", "0.10.0"] {
                let done = home.here.install(version(new), &Terminal::new()).await;
                let said = done.unwrap_err().to_string();
                assert!(said.contains("is not newer than 1.0.0"), "{said}");
            }
            assert_eq!(home.installed(), old);
        }

        #[tokio::test]
        async fn control_that_the_owner_had_stays() {
            let home = Home::with(&says("1.0.0", CONNECTS)).await;
            handover::take(&home.store).unwrap();
            let next = home.program("next", &says("2.0.0", CONNECTS));
            let work = Work::new(&home.here.dir).unwrap();
            let new = version("2.0.0");
            let terminal = Terminal::new();
            let done = home.here.swap(new, &next, true, &work, &terminal);
            done.await.unwrap();
            assert!(home.store.read().unwrap().is_taken());
        }

        #[tokio::test]
        async fn a_server_that_may_not_connect_says_nothing_about_the_version() {
            let home = Home::with(&says("1.0.0", CONNECTS)).await;
            let mut control = Control::default();
            control.take(&home.store).unwrap();
            let _server = handover::serve(&home.store).unwrap();
            // On the iPhone, for example. Only the owner returns that.
            handover::take(&home.store).unwrap();
            home.program(STARTS, b"");
            let next = home.program("next", &says("2.0.0", FAILS));
            let new = Some(version("2.0.0"));
            let seen = home
                .here
                .replace(&next, new, true, true, &home.store, &mut control);
            assert_eq!(seen.await.unwrap(), Seen::Nothing);
            control.give(&home.store);
            assert!(control.is_left(&home.store));
            // And once they did, it has to work.
            handover::give(&home.store).unwrap();
            assert!(!control.is_left(&home.store));
            fs::remove_file(home.store.dir().join("serving.json")).unwrap();
            let seen = home
                .here
                .replace(&next, new, true, true, &home.store, &mut control);
            assert!(seen.await.unwrap_err().to_string().contains("no way"));
        }

        #[tokio::test]
        async fn control_that_could_not_be_returned_is_tried_again() {
            let store = temporary();
            let mut control = Control::default();
            assert!(!control.is_left(&store));
            control.take(&store).unwrap();
            let state = store.dir().join("state.json");
            let good = fs::read(&state).unwrap();
            fs::write(&state, "{").unwrap();
            control.give(&store);
            assert!(control.is_left(&store));
            fs::write(&state, good).unwrap();
            control.give(&store);
            assert!(!control.is_left(&store));
        }

        #[tokio::test]
        async fn the_owner_hears_when_agents_may_go_on() {
            let store = temporary();
            let mut control = Control::default();
            assert_eq!(control.take_again(&store), None);
            control.give(&store);
            assert!(!control.is_left(&store));
            // Something was down, and nobody says that it was lifted.
            handover::mark_held(store.dir(), store.holder);
            let said = control.take_again(&store).unwrap();
            assert_eq!(said, Line::UpdateMayMove);
            handover::give(&store).unwrap();
            fs::write(store.dir().join("state.json"), "{").unwrap();
            let said = control.take_again(&store).unwrap();
            assert_eq!(said, Line::UpdateNoControl);
        }

        #[tokio::test]
        async fn an_old_version_stays_while_this_one_does_not_work() {
            let home = Home::with(&says("1.0.0", FAILS)).await;
            let folder = home.here.dir.join(UPDATE);
            fs::create_dir(&folder).unwrap();
            let old = folder.join(OLD);
            fs::write(&old, "old").unwrap();
            home.save_iphone();
            for (installed, why) in [
                (says("1.0.0", FAILS), "no way"),
                (says("1.5.0", CONNECTS), "does not say that it is 1.0.0"),
                (b"nothing".to_vec(), "does not say that it is 1.0.0"),
            ] {
                home.overwrite(&installed).await;
                let new = version("2.0.0");
                let done = home.here.install(new, &Terminal::new()).await;
                let said = done.unwrap_err().to_string();
                assert!(said.contains(why), "{said}");
                assert!(said.contains(&old.display().to_string()), "{said}");
                assert_eq!(fs::read_to_string(&old).unwrap(), "old");
            }
        }

        /// As on a full disk. The script then leaves or puts back what was there.
        /// `tests/install.ps1` has this for Windows.
        #[cfg(unix)]
        #[tokio::test]
        async fn without_a_record_the_old_version_stays() {
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with(&old).await;
            let tools = home.store.dir().join("tools");
            fs::create_dir(&tools).unwrap();
            // Fails only for the record, after the program was moved.
            home.program(
                "tools/mv",
                b"#!/bin/sh\ncase \"$3\" in */installed) exit 1 ;; esac\nexec /bin/mv \"$@\"\n",
            );
            let path = &mut home.here.env.last_mut().unwrap().1;
            let mut with_tools = tools.into_os_string();
            with_tools.push(":");
            with_tools.push(&path);
            *path = with_tools;
            let said = home.swap(&says("2.0.0", CONNECTS)).await.unwrap_err();
            assert!(said.to_string().contains("still there"), "{said}");
            assert_eq!(home.installed(), old);
        }

        #[tokio::test]
        async fn replaces_only_what_the_script_installed() {
            let mut home = Home::with(&says("1.0.0", CONNECTS)).await;
            // Changed since.
            home.overwrite(&says("1.0.1", CONNECTS)).await;
            assert!(!home.here.is_ours().await);
            // Another program next to it, such as one that cargo built.
            home.here.program = home.program("built", &says("1.0.0", CONNECTS));
            assert!(!home.here.is_ours().await);
        }

        #[tokio::test]
        async fn begins_only_when_the_iphone_is_reached() {
            let home = Home::with(&says("1.0.0", FAILS)).await;
            // Without a saved one there is nothing to try.
            assert!(!home.here.has_iphone().await.unwrap());
            home.save_iphone();
            let why = home.here.has_iphone().await.unwrap_err().to_string();
            assert!(
                why.contains("nothing was changed") && why.contains("no way"),
                "{why}"
            );
            home.overwrite(&says("1.0.0", CONNECTS)).await;
            assert!(home.here.has_iphone().await.unwrap());
        }

        #[tokio::test]
        async fn a_server_in_another_terminal_is_left_alone() {
            let old = says("1.0.0", CONNECTS);
            let home = Home::with(&old).await;
            let _server = handover::serve(&home.store).unwrap();
            let said = home.swap(&says("2.0.0", CONNECTS)).await.unwrap_err();
            assert!(said.to_string().contains("another terminal"), "{said}");
            assert_eq!(home.installed(), old);
        }

        // From here on, the whole command: a question to a pretend GitHub, the answer of the
        // owner, and what is installed in the end.

        const NEWEST: &str = "/releases/latest";
        const YES: &str = "y";

        #[derive(Clone)]
        struct Release {
            newest: Option<&'static str>,
            archive: Vec<u8>,
            attestations: Vec<u8>,
            /// Of this file, only a part comes.
            is_cut: Option<&'static str>,
        }

        /// What was asked for, in order.
        type Asked = Arc<Mutex<Vec<String>>>;

        fn all(asked: &Asked) -> Vec<String> {
            asked.lock().unwrap().clone()
        }

        /// Stands in for the signature. It is good for one file, one name and one version.
        fn signature(package: &str, archive: &[u8], new: Version) -> String {
            let digest = openssl::sha::sha256(archive);
            format!("{package} {new} {digest:?}")
        }

        impl Home {
            async fn with_iphone(old: &[u8]) -> Self {
                let mut home = Self::with(old).await;
                home.save_iphone();
                home.here.task = TASK;
                home
            }

            fn release(&self, new: &'static str, program: &[u8]) -> Release {
                let package = package().unwrap();
                let from = self.store.dir().join("from");
                let _ = fs::create_dir(&from);
                write_program(&from.join(PROGRAM), program);
                let archive = self.store.dir().join(package);
                pack(&archive, &from, &[PROGRAM]);
                let archive = fs::read(archive).unwrap();
                Release {
                    newest: Some(new),
                    attestations: signature(package, &archive, version(new)).into_bytes(),
                    archive,
                    is_cut: None,
                }
            }

            /// `before` hears of every address before it is answered.
            async fn offer(
                &mut self,
                release: Release,
                before: impl Fn(&str) + Send + 'static,
            ) -> Asked {
                let asked = Asked::default();
                let log = asked.clone();
                let address = serve(move |path| {
                    before(path);
                    log.lock().unwrap().push(path.to_owned());
                    if path == NEWEST {
                        let page = match release.newest {
                            Some(newest) => version(newest).page(),
                            None => "https://github.com/oobg/orchardhand/releases".into(),
                        };
                        return Reply::new(&format!("302 Found\r\nlocation: {page}"), b"");
                    }
                    let folder = release.newest.map(|newest| format!("/v{newest}/"));
                    let name = folder.and_then(|folder| path.strip_prefix(&folder));
                    let body = match name {
                        Some(ATTESTATIONS) => &release.attestations,
                        Some(name) if Some(name) == package() => &release.archive,
                        _ => return Reply::new("404 No", b""),
                    };
                    match name == release.is_cut {
                        true => Reply::long("200 OK", &body[..body.len() / 2], body.len()),
                        false => Reply::new("200 OK", body),
                    }
                })
                .await;
                self.here.releases = Releases {
                    newest: format!("{address}{NEWEST}"),
                    downloads: address,
                    is_signed: Some(|package, archive, attestations, new| {
                        attestations == signature(package, archive, new)
                    }),
                };
                asked
            }

            /// Gives the answer at the question. Returns all that was said, too.
            async fn update(
                &self,
                answer: &'static str,
                hears: impl Fn(&str) + Send + Sync + 'static,
            ) -> (Result<()>, String) {
                self.update_at(true, false, Language::English, answer, hears)
                    .await
            }

            async fn update_at(
                &self,
                is_there: bool,
                is_elsewhere: bool,
                language: Language,
                answer: &'static str,
                hears: impl Fn(&str) + Send + Sync + 'static,
            ) -> (Result<()>, String) {
                let (types, lines) = mpsc::unbounded_channel();
                // What comes before the question does not count, so once is not enough.
                let _typing = AbortOnDropHandle::new(tokio::spawn(async move {
                    while types.send(answer.to_owned()).is_ok() {
                        sleep(Duration::from_millis(20)).await;
                    }
                }));
                let heard = Arc::new(Mutex::new(String::new()));
                let log = heard.clone();
                let terminal = Terminal::pretend(is_there, language, lines, move |text| {
                    log.lock().unwrap().extend([text, "\n"]);
                    hears(text);
                });
                let done = ask_owner(&self.here, is_elsewhere, &terminal).await;
                let heard = heard.lock().unwrap().clone();
                (done, heard)
            }

            /// Whatever happened, this is so afterwards.
            async fn assert_whole(&self, installed: &[u8]) {
                assert!(self.installed() == installed, "another program is there");
                assert!(self.here.is_ours().await);
                assert!(!self.here.dir.join(UPDATE).exists());
                assert!(!self.store.read().unwrap().is_taken());
                let iphone = Address::load(self.store.dir()).unwrap().unwrap();
                assert_eq!(iphone.host.to_string(), "100.64.0.1");
                assert!(iphone.pairing_file.exists());
            }
        }

        #[tokio::test]
        async fn a_new_version_is_installed_after_a_yes() {
            let Some(package) = package() else { return };
            let mut home = Home::with_iphone(&says("1.0.0", CONNECTS)).await;
            let new = says("2.0.0", CONNECTS);
            let asked = home.offer(home.release("2.0.0", &new), |_| {}).await;
            let (done, heard) = home.update(YES, |_| {}).await;
            done.unwrap();
            home.assert_whole(&new).await;
            let wanted = [
                NEWEST,
                &format!("/v2.0.0/{ATTESTATIONS}"),
                &format!("/v2.0.0/{package}"),
            ];
            assert_eq!(all(&asked), wanted);
            // In the order in which the owner hears it.
            let mut rest = heard.as_str();
            for part in [
                "ohand 2.0.0 is out. To install it now, type y",
                "First I check",
                "check who built it",
                "Installing 2.0.0",
                "ohand 2.0.0 is installed and works.",
            ] {
                rest = rest.split_once(part).expect(&heard).1;
            }
        }

        /// Everything from the question to the end is a sentence that can be heard, and an
        /// address only comes when it is asked for.
        #[tokio::test]
        async fn whoever_only_listens_to_korean_can_update() {
            if package().is_none() {
                return;
            }
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            let release = home.release("2.0.0", &says("2.0.0", CONNECTS));
            home.offer(release, |_| {}).await;
            let korean = async |home: &Home, answer| {
                let update = home.update_at(true, false, Language::Korean, answer, |_| {});
                update.await
            };
            // The keyboard was still on Korean.
            let (done, heard) = korean(&home, "ㅣ").await;
            done.unwrap();
            assert!(heard.contains("바뀐 것은 없습니다."), "{heard}");
            home.assert_whole(&old).await;
            let (done, heard) = korean(&home, "ㅛ").await;
            done.unwrap();
            let lines: Vec<_> = heard.lines().collect();
            assert_eq!(lines.len(), 6, "{heard}");
            for line in &lines {
                assert!(line.ends_with("다.") || line.ends_with("요."), "{line}");
                assert!(!line.contains("http"), "{line}");
            }
            assert!(lines[0].contains("2.0.0입니다. 지금 설치하려면 y를"));
            assert!(lines[5].contains("설치를 마쳤고 잘 됩니다."));
        }

        /// Then the letters are said again, and nothing else happens until one is known.
        #[tokio::test]
        async fn another_letter_is_answered_and_asked_again() {
            if package().is_none() {
                return;
            }
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            let release = home.release("2.0.0", &says("2.0.0", CONNECTS));
            home.offer(release, |_| {}).await;
            for (typed, says) in [("x", "알아듣지 못했습니다."), ("ㅈ", "releases/tag/v2.0.0")]
            {
                let (types, lines) = mpsc::unbounded_channel();
                let heard = Arc::new(Mutex::new(Vec::new()));
                let log = heard.clone();
                let terminal = Terminal::pretend(true, Language::Korean, lines, move |text| {
                    log.lock().unwrap().push(text.to_owned());
                });
                let count = || heard.lock().unwrap().len();
                let typing = async {
                    while count() < 3 {
                        let _ = types.send(typed.to_owned());
                        sleep(Duration::from_millis(20)).await;
                    }
                    let before = "바뀐 것은";
                    while !heard
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|said| said.contains(before))
                    {
                        let _ = types.send("l".to_owned());
                        sleep(Duration::from_millis(20)).await;
                    }
                };
                let (done, ()) = tokio::join!(ask_owner(&home.here, false, &terminal), typing);
                done.unwrap();
                let heard = heard.lock().unwrap();
                assert!(heard[1].contains(says), "{heard:?}");
                assert!(heard[2].starts_with("설치하려면 y,"), "{heard:?}");
            }
            home.assert_whole(&old).await;
        }

        #[tokio::test]
        async fn without_a_newer_version_nothing_is_asked() {
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            for (newest, says) in [
                (None, "There is no release yet"),
                (Some("1.0.0"), "is the newest version"),
                (Some("0.9.9"), "is the newest version"),
            ] {
                let release = Release {
                    newest,
                    archive: Vec::new(),
                    attestations: Vec::new(),
                    is_cut: None,
                };
                let asked = home.offer(release, |_| {}).await;
                let (done, heard) = home.update(YES, |_| {}).await;
                done.unwrap();
                assert!(heard.contains(says), "{heard}");
                assert_eq!(all(&asked), [NEWEST]);
                home.assert_whole(&old).await;
            }
        }

        #[tokio::test]
        async fn only_a_yes_downloads_something() {
            if package().is_none() {
                return;
            }
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            let release = home.release("2.0.0", &says("2.0.0", CONNECTS));
            let asked = home.offer(release, |_| {}).await;
            let dir = home.here.dir.clone();
            for (answer, says) in [
                ("l", "Nothing was changed"),
                ("s", "does not mention 2.0.0"),
                ("n", "does not look for new versions"),
            ] {
                let (done, heard) = home.update(answer, |_| {}).await;
                done.unwrap();
                assert!(heard.contains(says), "{heard}");
                let newer = versions::newer(&dir).map(|newer| newer.to_string());
                assert_eq!(newer.as_deref(), (answer == "l").then_some("2.0.0"));
                assert_eq!(versions::is_on(&dir), answer != "n");
            }
            // Not for a program, and not next to an agent in the cloud.
            for (is_there, is_elsewhere) in [(false, false), (true, true)] {
                let (done, heard) = home
                    .update_at(is_there, is_elsewhere, Language::English, YES, |_| {})
                    .await;
                done.unwrap();
                assert!(heard.contains("Only the owner decides"), "{heard}");
            }
            // Nor on a computer that got its pairing as that of an agent.
            note_agents(home.store.dir()).unwrap();
            for (language, why) in [
                (Language::English, "may be the computer of an agent"),
                (Language::Korean, "에이전트의 컴퓨터일 수 있어서"),
            ] {
                let (done, heard) = home.update_at(true, false, language, YES, |_| {}).await;
                done.unwrap();
                assert!(heard.contains(why), "{heard}");
            }
            fs::remove_file(home.store.dir().join(AGENTS)).unwrap();
            home.assert_whole(&old).await;
            // And not in place of a program that the script did not put there.
            home.overwrite(&says("1.0.1", CONNECTS)).await;
            let (done, heard) = home.update(YES, |_| {}).await;
            done.unwrap();
            assert!(heard.contains("Only the owner decides"), "{heard}");
            assert!(all(&asked).iter().all(|path| path == NEWEST));
        }

        #[tokio::test]
        async fn what_is_not_whole_or_not_ours_is_never_installed() {
            let Some(package) = package() else { return };
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            let good = home.release("2.0.0", &says("2.0.0", CONNECTS));
            let with = |change: fn(&mut Release)| {
                let mut release = good.clone();
                change(&mut release);
                release
            };
            let of_another = with(|release| {
                release.attestations = include_bytes!("../../tests/attestations/one.jsonl").into();
            });
            for (what, release, is_real, why) in [
                (
                    "another content",
                    with(|release| release.archive.push(0)),
                    false,
                    "cannot prove who built",
                ),
                (
                    "signed for another version",
                    with(|release| release.newest = Some("2.0.1")),
                    false,
                    "cannot prove who built",
                ),
                // Signed on GitHub, but by the workflow of another project.
                ("another origin", of_another, true, "cannot prove who built"),
                (
                    "no real signature",
                    good.clone(),
                    true,
                    "cannot prove who built",
                ),
                (
                    "a part of the file",
                    Release {
                        is_cut: Some(package),
                        ..good.clone()
                    },
                    false,
                    "the download was cut off",
                ),
                (
                    "a part of the attestation",
                    Release {
                        is_cut: Some(ATTESTATIONS),
                        ..good.clone()
                    },
                    false,
                    "the download was cut off",
                ),
            ] {
                let _asked = home.offer(release, |_| {}).await;
                if is_real {
                    home.here.releases.is_signed = None;
                }
                let (done, heard) = home.update(YES, |_| {}).await;
                let said = done.expect_err(what).to_string();
                assert!(said.contains("nothing was changed"), "{what}: {said}");
                assert!(said.contains(why), "{what}: {said}");
                assert!(!heard.contains("Installing"), "{what}: {heard}");
                home.assert_whole(&old).await;
            }
        }

        #[tokio::test]
        async fn a_new_version_that_does_not_connect_is_taken_back() {
            if package().is_none() {
                return;
            }
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            home.here.task = Duration::from_millis(10);
            for (new, why) in [
                (says("2.0.0", FAILS), "no way"),
                (says("2.0.0", BUSY), "it is busy or hangs"),
            ] {
                let asked = home.offer(home.release("2.0.0", &new), |_| {}).await;
                let (done, heard) = home.update(YES, |_| {}).await;
                let said = done.unwrap_err().to_string();
                let is_back = "2.0.0 does not work here, so ohand 1.0.0 is back";
                assert!(said.contains(is_back) && said.contains(why), "{said}");
                assert!(heard.contains("Putting the old one back"), "{heard}");
                assert_eq!(all(&asked).len(), 3);
                home.assert_whole(&old).await;
            }
        }

        /// Before the download, and again when something began meanwhile.
        #[tokio::test]
        async fn waits_until_nothing_uses_the_iphone() {
            let Some(package) = package() else { return };
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            let new = says("2.0.0", CONNECTS);
            let in_use = home.program(IN_USE, b"");
            let begins = in_use.clone();
            let release = home.release("2.0.0", &new);
            let asked = home.offer(release, move |path| {
                if path.ends_with(package) {
                    fs::write(&begins, "").unwrap();
                }
            });
            let asked = asked.await;
            let program = home.here.program.clone();
            let log = asked.clone();
            let waited = Arc::new(Mutex::new(Vec::new()));
            let counts = waited.clone();
            let (done, heard) = home
                .update(YES, move |text| {
                    if text.contains("still running on the iPhone") {
                        assert!(fs::read(&program).unwrap() == old);
                        counts.lock().unwrap().push(all(&log).len());
                        fs::remove_file(&in_use).unwrap();
                    }
                })
                .await;
            done.unwrap();
            assert_eq!(*waited.lock().unwrap(), [1, 3], "{heard}");
            home.assert_whole(&new).await;
        }

        #[tokio::test]
        async fn gives_up_when_the_iphone_stays_in_use() {
            if package().is_none() {
                return;
            }
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            home.here.task = Duration::from_millis(10);
            home.program(IN_USE, b"");
            let release = home.release("2.0.0", &says("2.0.0", CONNECTS));
            let asked = home.offer(release, |_| {}).await;
            let (done, _) = home.update(YES, |_| {}).await;
            let said = done.unwrap_err().to_string();
            assert!(said.contains("still in use"), "{said}");
            assert_eq!(all(&asked), [NEWEST]);
            home.assert_whole(&old).await;
        }

        /// `ohand update` itself is the old version, and runs until the end. Windows does not
        /// let anybody write into a program that runs.
        #[tokio::test]
        async fn a_program_that_runs_is_replaced_and_put_back() {
            if package().is_none() {
                return;
            }
            let old = says("1.0.0", CONNECTS);
            let mut home = Home::with_iphone(&old).await;
            let mut runs = Command::new(&home.here.program)
                .arg("hold")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(runs.stdout.take().unwrap()).lines();
            assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("runs"));
            if cfg!(windows) {
                assert!(fs::write(&home.here.program, "x").is_err());
            }

            let bad = says("2.0.0", FAILS);
            home.offer(home.release("2.0.0", &bad), |_| {}).await;
            let said = home.update(YES, |_| {}).await.0.unwrap_err().to_string();
            assert!(said.contains("1.0.0 is back"), "{said}");
            home.assert_whole(&old).await;
            let good = says("2.0.0", CONNECTS);
            home.offer(home.release("2.0.0", &good), |_| {}).await;
            home.update(YES, |_| {}).await.0.unwrap();
            home.assert_whole(&good).await;
            assert!(runs.try_wait().unwrap().is_none(), "it was ended");

            // Once it has ended, the next update leaves nothing of it.
            drop(runs.stdin.take());
            assert!(runs.wait().await.unwrap().success());
            home.here.this = version("2.0.0");
            let newer = says("3.0.0", CONNECTS);
            home.offer(home.release("3.0.0", &newer), |_| {}).await;
            home.update(YES, |_| {}).await.0.unwrap();
            home.assert_whole(&newer).await;
            let folder = home.here.program.parent().unwrap();
            for file in fs::read_dir(folder).unwrap() {
                let file = file.unwrap().path();
                assert!(
                    fs::read(&file).unwrap() != old,
                    "{} is left",
                    file.display()
                );
            }
        }
    }
}
