//! The last part of the setup, once the iPhone is saved: a server that runs, and
//! the text that lets the first agent in.

use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::{io::AsyncWriteExt, process::Command, time::sleep};

use super::{
    DEFAULT_PORT, Options, Security, handover,
    invite::{Message, another_iphone, invite_to, look, serving},
    run,
    state::{Rights, Store},
};
use crate::{
    cli::{keeper, saved::Address},
    control::{Connect, Fault, Say, Services, iphone::Tailscale},
    identity::Pairing,
    phone::{Error, Result},
};

/// What `ohand connections` calls an agent that nobody gave a name.
pub const NAME: &str = "Invited agent";
/// A new program can be checked by the system before it runs the first time.
const STARTING: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(200);
const SCRIPT: &[u8] = include_bytes!("../../scripts/install.sh");

/// Who keeps the server running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The system, from now on and after every login.
    AtLogin,
    /// This process, until Ctrl-C.
    Here,
}

pub fn is_running(store: &Store) -> bool {
    handover::is_served(store)
}

/// Starts the server for the saved iPhone, unless one runs, and makes an
/// invitation. `tell` gets it once. It may ask the owner something, because the
/// server does not wait for it. With [`Start::Here`] this returns when the server
/// ends.
pub async fn begin(
    store: Store,
    start: Start,
    tell: impl FnOnce(Message) + Send + 'static,
) -> Result<()> {
    let iphone = Address::load(store.dir())?.ok_or_else(|| {
        Error::Invalid("no iPhone is saved yet. Pair one, then save it with `ohand use`".into())
    })?;
    let saved = Pairing::read(&iphone.pairing_file)?.iphone();
    let is_for_it = || serving(&store).is_some_and(|serving| serving.iphone == saved);
    if !is_for_it() {
        match start {
            Start::Here if is_running(&store) => return Err(another_iphone()),
            Start::Here => return here(store, iphone, &saved, tell).await,
            Start::AtLogin => at_login().await?,
        }
    }
    let is_there = async {
        while !is_for_it() {
            sleep(POLL).await;
        }
    };
    if tokio::time::timeout(STARTING, is_there).await.is_err() {
        return Err(match look(&store) {
            Ok(_) => another_iphone(),
            Err(why) if is_running(&store) => Error::Invalid(why.into()),
            Err(_) => {
                Error::Invalid("the server did not start. Run `ohand serve` to see why".into())
            }
        });
    }
    tell(invite_to(&store, Some(&saved), NAME, Rights::ALL)?);
    Ok(())
}

async fn here(
    store: Store,
    iphone: Address,
    saved: &str,
    tell: impl FnOnce(Message) + Send + 'static,
) -> Result<()> {
    let options = Options {
        port: DEFAULT_PORT,
        address: None,
        names: Vec::new(),
        security: Security::Own,
        store: store.clone(),
        commands: None,
        screen: None,
    };
    let server = with_iphone(options, iphone);
    let invited = async {
        while serving(&store).is_none() {
            sleep(POLL).await;
        }
        match invite_to(&store, Some(saved), NAME, Rights::ALL) {
            // Not a task of tokio, which would wait for its end after Ctrl-C.
            Ok(message) => drop(std::thread::spawn(|| tell(message))),
            Err(e) => complain!("warning: {e}. The server runs. Try `ohand invite`"),
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        ended = server => ended,
        () = invited => unreachable!("never ends"),
    }
}

/// Serves an iPhone on Tailscale until Ctrl-C, and keeps the commands away from it.
pub async fn with_iphone(options: Options, iphone: Address) -> Result<()> {
    let options = Options {
        commands: Some(iphone.clone()),
        ..options
    };
    // The commands and the server would both send inputs to the iPhone.
    let _claim = keeper::take_over(options.store.dir()).await?;
    let file = iphone.pairing_file.clone();
    let phone = move |key| {
        say!("Connecting to the iPhone now. If its developer image is missing, it is restored.");
        let phone = tailscale(iphone);
        Same { phone, file, key }
    };
    run(options, phone).await
}

/// Never connects to another iPhone than the server started with, because the agents
/// were let in for that one.
struct Same<C> {
    phone: C,
    file: PathBuf,
    key: String,
}

impl<C: Connect> Same<C> {
    fn check(&self) -> std::result::Result<(), Fault> {
        let now = Pairing::read(&self.file).map_err(|e| Fault::Failed(e.to_string()))?;
        if now.iphone() == self.key {
            return Ok(());
        }
        Err(Fault::Failed(
            "the pairing file is for another iPhone than when `ohand serve` started. Stop it and \
             start it again"
                .into(),
        ))
    }
}

impl<C: Connect> Connect for Same<C> {
    type Device = C::Device;

    async fn connect(&mut self, say: Say<'_>) -> std::result::Result<C::Device, Fault> {
        self.check()?;
        let device = self.phone.connect(say).await?;
        // The file may have changed meanwhile.
        self.check()?;
        Ok(device)
    }

    fn services(&self) -> Option<Services> {
        self.phone.services()
    }
}

pub(super) fn tailscale(iphone: Address) -> Tailscale {
    let phone = Tailscale::new(iphone.host, iphone.pairing_file).port(iphone.port);
    match iphone.proxy {
        Some(proxy) => phone.proxy(proxy),
        None => phone,
    }
}

/// The script that installs ohand also knows how to start it at login, and how to
/// remove all of that again.
async fn at_login() -> Result<()> {
    if std::env::var_os("OHAND_STATE_DIR").is_some() {
        return Err(Error::Invalid(
            "a server that starts at login uses the usual settings folder. Leave OHAND_STATE_DIR \
             out"
            .into(),
        ));
    }
    let program = std::env::current_exe().map_err(|e| cannot_install(&e))?;
    install(&program, true).await
}

fn cannot_install(e: &io::Error) -> Error {
    Error::Invalid(format!("cannot install ohand: {e}"))
}

/// Installs this program for the current user. What the script says goes to the
/// owner.
pub async fn install(program: &Path, at_login: bool) -> Result<()> {
    let done = if cfg!(windows) {
        with_powershell(program, at_login).await
    } else {
        with_bash(program, at_login).await
    };
    match done.map_err(|e| cannot_install(&e))? {
        true => Ok(()),
        false => Err(Error::Invalid(
            "ohand was not installed, for the reason above".into(),
        )),
    }
}

async fn with_bash(program: &Path, at_login: bool) -> io::Result<bool> {
    run_script(&mut bash(program, at_login), SCRIPT).await
}

fn bash(program: &Path, at_login: bool) -> Command {
    let mut command = Command::new("bash");
    // Setup itself may be what runs this.
    command
        .args(["-s", "--", "--no-setup", "--from"])
        .arg(program);
    command.args(at_login.then_some("--autostart"));
    command
}

/// Without a file, which someone else could change.
async fn run_script(command: &mut Command, text: &[u8]) -> io::Result<bool> {
    let mut script = command.stdin(Stdio::piped()).spawn()?;
    let mut written = Ok(());
    if let Some(mut input) = script.stdin.take() {
        written = input.write_all(text).await;
    }
    let is_done = script.wait().await?.success();
    // One that ended early has said why. That it read no further says nothing.
    if is_done {
        written?;
    }
    Ok(is_done)
}

async fn with_powershell(program: &Path, at_login: bool) -> io::Result<bool> {
    let name = format!("ohand-install-{}.ps1", uuid::Uuid::new_v4());
    let file = std::env::temp_dir().join(name);
    crate::cli::saved::write_new(&file, include_bytes!("../../scripts/install.ps1"))?;
    let ended = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .args(["-NoSetup", "-From"])
        .arg(program)
        .args(at_login.then_some("-Autostart"))
        .stdin(Stdio::null())
        .status()
        .await;
    let _ = std::fs::remove_file(&file);
    Ok(ended?.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::state::temporary;

    #[tokio::test]
    async fn another_pairing_needs_another_server() {
        let store = temporary();
        let file = store.dir().join("iphone.plist");
        let save = |pairing: &Pairing| std::fs::write(&file, pairing.to_bytes()).unwrap();
        let paired = crate::identity::tests::pairing();
        save(&paired);
        let phone = crate::fake::Fake::default();
        let mut same = Same {
            phone: phone.clone(),
            file: file.clone(),
            key: paired.iphone(),
        };
        assert!(same.connect(&|_| {}).await.is_ok());
        assert_eq!(phone.connections(), 1);

        save(&crate::identity::tests::another_pairing());
        let Err(Fault::Failed(why)) = same.connect(&|_| {}).await else {
            panic!("it connected");
        };
        assert!(why.contains("start it again"), "{why}");
        assert_eq!(phone.connections(), 1);
        // The same iPhone, paired again.
        save(&crate::identity::tests::pairing());
        assert!(same.connect(&|_| {}).await.is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_script_that_ends_early_is_not_an_error_of_its_own() {
        let mut long = b"exit 3\n".to_vec();
        long.resize(1 << 20, b'#');
        let mut command = Command::new("bash");
        let done = run_script(command.arg("-s"), &long).await;
        assert!(!done.unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn installs_itself_without_a_checkout() {
        let folder = temporary();
        let folder = folder.dir();
        let program = folder.join("a new ohand");
        std::fs::write(&program, "#!/bin/sh\necho 'ohand 1'\n").unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let bin = folder.join("home/bin");
        let mut command = bash(&program, false);
        command
            .env("HOME", folder.join("home"))
            .env("OHAND_INSTALL_DIR", &bin)
            .env_remove("XDG_CONFIG_HOME")
            .stdout(Stdio::null());
        // Again, as after an update.
        for _ in 0..2 {
            assert!(run_script(&mut command, SCRIPT).await.unwrap());
            let installed = std::fs::read(bin.join("ohand")).unwrap();
            assert_eq!(installed, std::fs::read(&program).unwrap());
        }
    }
}
