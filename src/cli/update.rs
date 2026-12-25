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
    keeper,
    saved::{self, Address},
    terminal::{Terminal, letter},
    versions::{self, Version},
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

/// Where the files for this system are, as in the release workflow.
fn package() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "ohand-aarch64-apple-darwin.tar.gz",
        ("macos", "x86_64") => "ohand-x86_64-apple-darwin.tar.gz",
        ("linux", "x86_64") if cfg!(target_env = "gnu") => "ohand-x86_64-unknown-linux-gnu.tar.gz",
        ("linux", "aarch64") if cfg!(target_env = "gnu") => {
            "ohand-aarch64-unknown-linux-gnu.tar.gz"
        }
        ("windows", "x86_64") => "ohand-x86_64-pc-windows-msvc.zip",
        _ => return None,
    })
}

const PROGRAM: &str = if cfg!(windows) { "ohand.exe" } else { "ohand" };

/// Only the owner can answer, so there is no option for it. It is a rule for agents and
/// no lock: one that can type in a terminal could type this too.
pub async fn run(dir: &Path, terminal: &Terminal) -> Result<()> {
    let this = Version::of_this();
    let newest = versions::ask(dir).await?;
    let Some(new) = newest.filter(|newest| *newest > this) else {
        terminal.show(&versions::answer(newest, this));
        return Ok(());
    };
    let here = Here::new(dir)?;
    // Who may say yes next to an agent in the cloud is not decided yet.
    let is_far = Address::load(dir).is_ok_and(|a| a.is_some_and(|a| a.proxy.is_some()));
    if !terminal.is_there() || is_far || package().is_none() || !here.is_ours().await {
        terminal.show(&versions::answer(newest, this));
        return Ok(());
    }
    terminal.show(&format!(
        "There is a new version of ohand, {new}. This is {this}.\nWhat is new: {}\n\nIt is only \
         installed when this can prove that it was built from the public code. When it does not \
         work here, this version comes back.",
        new.page()
    ));
    loop {
        terminal.show(
            "\ny  install it now\nl  later\ns  skip this version\nn  do not look for new versions \
             any more\n\nType a letter and press Return:",
        );
        terminal.forget_lines().await;
        let Some(line) = terminal.line().await else {
            return Ok(());
        };
        match letter(&line).as_str() {
            "y" => return here.install(new, terminal).await,
            "l" => terminal.show("Nothing was changed. `ohand update` asks again."),
            "s" => {
                versions::skip(dir, new)?;
                terminal.show(&format!("ohand does not mention {new} any more."));
            }
            "n" => {
                versions::switch(dir, false)?;
                terminal.show("ohand does not look any more. `ohand update on` begins again.");
            }
            _ => continue,
        }
        return Ok(());
    }
}

/// What is installed here.
struct Here {
    dir: PathBuf,
    program: PathBuf,
    /// Only for tests: what the scripts and programs see differently.
    env: Vec<(&'static str, OsString)>,
    working: Duration,
}

fn failed(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("{what}: {e}"))
}

impl Here {
    fn new(dir: &Path) -> Result<Self> {
        Ok(Self {
            dir: dir.to_owned(),
            program: std::env::current_exe().map_err(|e| failed("cannot find ohand", e))?,
            env: Vec::new(),
            working: WORKING,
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
        // Two at once would each keep the program of the other as the old one.
        let _one = saved::lock(&self.dir, "update")?;
        self.wait_for_task(terminal).await?;
        let had_iphone = self.has_iphone().await?;
        terminal.show("Getting it and checking who built it.");
        let work = Work::new(&self.dir)?;
        let next = fetch(DOWNLOADS, new, &Signer::of_release(new), &work.0).await?;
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
            Some(status) => status["reason"]["message"].as_str().map(str::to_owned),
            None => None,
        };
        Err(Error::Invalid(format!(
            "nothing was changed. ohand does not reach the iPhone now, so this could not tell \
             whether the new version works: {}",
            why.as_deref().unwrap_or("`ohand status` did not answer")
        )))
    }

    async fn wait_for_task(&self, terminal: &Terminal) -> Result<()> {
        let until = Instant::now() + TASK;
        let mut is_told = false;
        while (self.look().await).is_some_and(|status| status["reason"]["code"] == "in_use") {
            if Instant::now() > until {
                return Err(Error::Invalid(
                    "nothing was changed, because the iPhone is still in use. Try again later"
                        .into(),
                ));
            }
            if !std::mem::replace(&mut is_told, true) {
                terminal.show("Something is still running on the iPhone. This waits for it.");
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
                return Err(Error::Invalid(
                    "nothing was changed, because `ohand serve` runs in another terminal. End it \
                     there with Control-C, run `ohand update` again, and start it afterwards"
                        .into(),
                ));
            }
            if !begin::can_be_at_login() {
                return Err(Error::Invalid(
                    "nothing was changed. The server that starts at login uses the usual settings \
                     folder, so leave OHAND_STATE_DIR out"
                        .into(),
                ));
            }
        }
        let old = work.0.join(format!("old-{PROGRAM}"));
        fs::copy(&self.program, &old).map_err(|e| failed("cannot copy ohand", e))?;

        let control = Control::take(&store, terminal)?;
        let _patient = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
            loop {
                asked_to_end().await;
                say!("Wait a moment. Ending now would leave it halfway.");
            }
        }));
        terminal.show(&format!("Installing {new}."));
        let server = is_served.then(|| Before::of(&store));
        let tried = async {
            keeper::stop_unless_served(&self.dir).await?;
            self.put(next).await?;
            self.works(Some(new), had_iphone, server.as_ref()).await
        };
        let ended = match tried.await {
            Ok(()) => Ok(format!("ohand {new} is installed and works.")),
            Err(why) if is_same(&self.program, &old) => Err(Error::Invalid(format!(
                "{why}. This version is still there"
            ))),
            Err(why) => {
                terminal.show("The new version does not work here. Putting the old one back.");
                let _ = keeper::stop_unless_served(&self.dir).await;
                let server = is_served.then(|| Before::of(&store));
                let back = async {
                    self.put(&old).await?;
                    self.works(None, had_iphone, server.as_ref()).await
                };
                Err(match back.await {
                    Ok(()) => Error::Invalid(format!(
                        "{new} does not work here, so ohand {} is back: {why}",
                        Version::of_this()
                    )),
                    Err(e) if is_same(&self.program, &old) => Error::Invalid(format!(
                        "{new} does not work here: {why}. ohand {} is back, but it does not work \
                         now either: {e}",
                        Version::of_this()
                    )),
                    Err(e) => {
                        let old = work.keep(&old);
                        Error::Invalid(format!(
                            "{new} does not work here: {why}. The old version could not be put \
                             back: {e}. It is in {}",
                            old.display()
                        ))
                    }
                })
            }
        };
        control.give_back(&store, terminal);
        ended.map(|text| terminal.show(&text))
    }

    async fn put(&self, program: &Path) -> Result<()> {
        let replaced = &self.program;
        self.change(Change::Replace { replaced, program }).await
    }

    /// Whether what is installed now runs, serves again and still reaches the iPhone.
    async fn works(
        &self,
        new: Option<Version>,
        had_iphone: bool,
        server: Option<&Before<'_>>,
    ) -> Result<()> {
        if let Some(new) = new {
            let said = self.ask(&["--version"]).await;
            let said = said.map(|said| String::from_utf8_lossy(&said.stdout).trim().to_owned());
            if said != Some(format!("ohand {new}")) {
                return Err(Error::Invalid("it does not say its version".into()));
            }
        }
        let until = Instant::now() + self.working;
        let mut why = String::new();
        loop {
            if server.is_some_and(|before| !before.serves_again()) {
                why = "`ohand serve` did not start again".into();
            } else if !had_iphone {
                return Ok(());
            } else if let Some(status) = self.look().await {
                if status["connected"] == true {
                    return Ok(());
                }
                let said = status["reason"]["message"].as_str();
                why = said.unwrap_or("it does not reach the iPhone").to_owned();
            } else {
                why = "`ohand status` did not answer".into();
            }
            if Instant::now() > until {
                return Err(Error::Invalid(why));
            }
            sleep(PAUSE).await;
        }
    }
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
        invite::noted(self.store) != self.noted && handover::is_served(self.store)
    }
}

fn is_same(one: &Path, other: &Path) -> bool {
    matches!((fs::read(one), fs::read(other)), (Ok(one), Ok(other)) if one == other)
}

/// The owner has control until it is known whether the new version works, so that no
/// agent does anything in between.
struct Control(Option<handover::Returns>);

impl Control {
    fn take(store: &Store, terminal: &Terminal) -> Result<Self> {
        if store.read()?.is_taken() {
            return Ok(Self(None));
        }
        let take = handover::take(store)?;
        let returns = handover::returns(store)?;
        let let_go = match &take.trouble {
            None => handover::wait(store, &take, LETTING_GO),
            Some(_) => LetGo::Unknown,
        };
        if !matches!(let_go, LetGo::NoServer | LetGo::Released) {
            return Err(Error::Invalid(
                "nothing was changed. You have control now, but this cannot tell whether \
                 everything stopped. Look at the iPhone, and return control with `ohand give`"
                    .into(),
            ));
        }
        terminal.show("Agents do nothing on the iPhone until this is done.");
        Ok(Self(Some(returns)))
    }

    fn give_back(self, store: &Store, terminal: &Terminal) {
        // Not when the owner took it meanwhile. And a new version may write settings that
        // this one cannot read.
        if self.0.is_some_and(|returns| returns.give(store).is_err()) {
            terminal.show("You still have control. `ohand give` returns it to the agents.");
        }
    }
}

/// A folder for the new and the old program, until this is dropped.
struct Work(PathBuf);

impl Work {
    fn new(dir: &Path) -> Result<Self> {
        let work = dir.join("update");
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
        let kept = self.0.with_file_name(format!("old-{PROGRAM}"));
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

/// The program of this version, once it is certain that `signer` built it.
async fn fetch(from: &str, new: Version, signer: &Signer, work: &Path) -> Result<PathBuf> {
    let package = package().ok_or_else(|| Error::Invalid("there is no file for it".into()))?;
    let client = reqwest::Client::builder()
        .connect_timeout(SILENCE)
        .read_timeout(SILENCE)
        .https_only(from.starts_with("https://"))
        .build();
    let client = client.map_err(|e| failed("cannot download", e))?;
    let get = async |name: &str| {
        let got = download(&client, &format!("{from}/v{new}/{name}")).await;
        got.map_err(|why| Error::Invalid(format!("nothing was changed. Cannot get {name}: {why}")))
    };
    let attestations = get(ATTESTATIONS).await?;
    let archive = get(package).await?;
    // Before a byte of it is used. What is checked is also what is unpacked.
    attested::check(
        package,
        &archive,
        &String::from_utf8_lossy(&attestations),
        signer,
    )
    .map_err(|why| {
        Error::Invalid(format!(
            "nothing was changed, because this cannot prove who built {package}: {why}. If that \
             stays so, look at {} and use the install script",
            new.page()
        ))
    })?;
    let file = work.join(package);
    saved::write_new(&file, &archive).map_err(|e| failed("cannot save it", e))?;
    unpack(&file, work).await
}

async fn download(client: &reqwest::Client, address: &str) -> std::result::Result<Vec<u8>, String> {
    // The error of the library would repeat the address.
    let why = |e: reqwest::Error| match e.status() {
        Some(status) => format!("GitHub said {status}"),
        None if e.is_timeout() => "it took too long".into(),
        None => "GitHub was not reached".to_owned(),
    };
    let answer = client.get(address).send().await;
    let mut answer = answer.and_then(|a| a.error_for_status()).map_err(why)?;
    let mut data = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(why)? {
        if data.len() + part.len() > LARGEST {
            return Err("it is too large".into());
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
        return Err(Error::Invalid(
            "nothing was changed. Cannot unpack it".into(),
        ));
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
    use crate::serve::state::temporary;

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    /// Answers with what is under the end of the address.
    async fn github(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(client.read_u8().await.unwrap());
                }
                let request = String::from_utf8(request).unwrap();
                let path = request.split(' ').nth(1).unwrap();
                let file = files.iter().find(|(name, _)| path.ends_with(name));
                let (status, body) = file.map_or(("404 No", &[][..]), |(_, body)| ("200 OK", body));
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n"
                );
                let _ = client.write_all(head.as_bytes()).await;
                let _ = client.write_all(body).await;
            }
        });
        address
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
            let address = github(files).await;
            let got = fetch(&address, new, &Signer::of_release(new), &work.0).await;
            let said = got.unwrap_err().to_string();
            assert!(said.contains(why), "{said}");
            assert!(said.contains("nothing was changed"), "{said}");
            assert_eq!(fs::read_dir(&work.0).unwrap().count(), 0);
        }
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
        let archive = store.dir().join("archive.tar.gz");
        let pack = |names: &[&str]| {
            let mut tar = std::process::Command::new("tar");
            tar.arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(&from)
                .args(names);
            assert!(tar.status().unwrap().success());
        };
        pack(&["LICENSE"]);
        assert!(unpack(&archive, &work.0).await.is_err());
        pack(&[PROGRAM, "LICENSE"]);
        let program = unpack(&archive, &work.0).await.unwrap();
        assert_eq!(fs::read_to_string(program).unwrap(), PROGRAM);
        assert!(!work.0.join("LICENSE").exists());
        let folder = work.0.clone();
        drop(work);
        assert!(!folder.exists());
    }

    /// With the real install script in a home folder of its own, and programs that only
    /// say what they are told to.
    #[cfg(unix)]
    mod swapping {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        struct Home {
            store: Store,
            here: Here,
        }

        const CONNECTS: &str = r#"{"connected": true}"#;
        const FAILS: &str = r#"{"connected": false, "reason": {"code": "x", "message": "no way"}}"#;

        impl Home {
            async fn with(old: &str) -> Self {
                let store = temporary();
                let home = store.dir().join("home");
                fs::create_dir(&home).unwrap();
                let mut path = std::env::var_os("PATH").unwrap();
                path.push(":/usr/bin:/bin");
                let env = vec![
                    ("HOME", home.clone().into_os_string()),
                    ("XDG_CONFIG_HOME", home.join("config").into_os_string()),
                    ("PATH", path),
                ];
                let here = Here {
                    dir: store.dir().to_owned(),
                    program: home.join(".local/bin/ohand"),
                    env,
                    working: Duration::from_millis(10),
                };
                let this = Self { store, here };
                let first = this.program("first", old);
                let mut script = Command::new("bash");
                script
                    .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh"))
                    .args(["--no-setup", "--from"])
                    .arg(first)
                    .envs(this.here.env.iter().cloned())
                    .env_remove("OHAND_INSTALL_DIR");
                assert!(script.output().await.unwrap().status.success());
                this
            }

            fn program(&self, name: &str, text: &str) -> PathBuf {
                let file = self.store.dir().join(name);
                fs::write(&file, text).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
                file
            }

            async fn swap(&self, next: &str) -> Result<()> {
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

            fn installed(&self) -> String {
                fs::read_to_string(&self.here.program).unwrap()
            }
        }

        fn says(version: &str, status: &str) -> String {
            format!(
                "#!/bin/sh\ncase \"$1\" in --version) echo 'ohand {version}' ;; status) echo '{status}' ;; esac\n"
            )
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
            let said = home.swap("nothing").await.unwrap_err().to_string();
            assert!(said.contains("still there"), "{said}");
            assert_eq!(home.installed(), old);
        }

        #[tokio::test]
        async fn control_that_the_owner_had_stays() {
            let home = Home::with(&says("1.0.0", CONNECTS)).await;
            handover::take(&home.store).unwrap();
            let next = home.program("next", &says("2.0.0", CONNECTS));
            let work = Work::new(&home.here.dir).unwrap();
            let new = version("2.0.0");
            let done = home.here.swap(new, &next, true, &work, &Terminal::new());
            done.await.unwrap();
            assert!(home.store.read().unwrap().is_taken());
        }

        #[tokio::test]
        async fn replaces_only_what_the_script_installed() {
            let mut home = Home::with(&says("1.0.0", CONNECTS)).await;
            // Changed since.
            fs::write(&home.here.program, says("1.0.1", CONNECTS)).unwrap();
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
            Address {
                host: "100.64.0.1".parse().unwrap(),
                port: 1,
                pairing_file: "x".into(),
                proxy: None,
            }
            .save(home.store.dir())
            .unwrap();
            let why = home.here.has_iphone().await.unwrap_err().to_string();
            assert!(
                why.contains("nothing was changed") && why.contains("no way"),
                "{why}"
            );
            fs::write(&home.here.program, says("1.0.0", CONNECTS)).unwrap();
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
    }
}
