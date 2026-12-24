//! The last part of the setup, once the iPhone is saved: a server that runs, and
//! the text that lets the first agent in.

use std::{io, path::Path, process::Stdio, time::Duration};

use tokio::{io::AsyncWriteExt, process::Command, time::sleep};

use super::{
    DEFAULT_PORT, Options, Security, handover,
    invite::{Message, invite, serving},
    run,
    state::{Rights, Store},
};
use crate::{
    cli::{keeper, saved::Address},
    control::iphone::Tailscale,
    phone::{Error, Result},
};

/// What `ohand connections` calls an agent that nobody gave a name.
pub const NAME: &str = "Invited agent";
/// A new program can be checked by the system before it runs the first time.
const STARTING: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(200);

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
    if !is_running(&store) {
        let iphone = Address::load(store.dir())?.ok_or_else(|| {
            Error::Invalid("no iPhone is saved yet. Pair one, then save it with `ohand use`".into())
        })?;
        match start {
            Start::Here => return here(store, iphone, tell).await,
            Start::AtLogin => at_login().await?,
        }
    }
    let is_there = async {
        while serving(&store).is_none() {
            sleep(POLL).await;
        }
    };
    if tokio::time::timeout(STARTING, is_there).await.is_err() {
        return Err(Error::Invalid(
            "the server did not start. Run `ohand serve` to see why".into(),
        ));
    }
    tell(invite(&store, NAME, Rights::ALL)?);
    Ok(())
}

async fn here(
    store: Store,
    iphone: Address,
    tell: impl FnOnce(Message) + Send + 'static,
) -> Result<()> {
    let options = Options {
        port: DEFAULT_PORT,
        address: None,
        names: Vec::new(),
        security: Security::Own,
        switcher: Some(store.dir().to_owned()),
        store: store.clone(),
        screen: None,
        iphone: None,
    };
    let server = with_iphone(options, iphone);
    let invited = async {
        while serving(&store).is_none() {
            sleep(POLL).await;
        }
        match invite(&store, NAME, Rights::ALL) {
            // Not a task of tokio, which would wait for its end after Ctrl-C.
            Ok(message) => drop(std::thread::spawn(|| tell(message))),
            Err(e) => eprintln!("warning: {e}. The server runs. Try `ohand invite`"),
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
        iphone: Some(iphone.host),
        ..options
    };
    // The commands and the server would both send inputs to the iPhone.
    let _claim = keeper::take_over(options.store.dir()).await?;
    let phone = move || {
        println!(
            "Connecting to the iPhone now. If its developer image is missing, it is restored."
        );
        let phone = Tailscale::new(iphone.host, iphone.pairing_file).port(iphone.port);
        match iphone.proxy {
            Some(proxy) => phone.proxy(proxy),
            None => phone,
        }
    };
    run(options, phone).await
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
    run_script(&mut bash(program, at_login)).await
}

fn bash(program: &Path, at_login: bool) -> Command {
    let mut command = Command::new("bash");
    command.args(["-s", "--", "--from"]).arg(program);
    command.args(at_login.then_some("--autostart"));
    command
}

/// Without a file, which someone else could change.
async fn run_script(command: &mut Command) -> io::Result<bool> {
    let mut script = command.stdin(Stdio::piped()).spawn()?;
    if let Some(mut input) = script.stdin.take() {
        let all = include_bytes!("../../scripts/install.sh");
        input.write_all(all).await?;
    }
    Ok(script.wait().await?.success())
}

async fn with_powershell(program: &Path, at_login: bool) -> io::Result<bool> {
    let name = format!("ohand-install-{}.ps1", uuid::Uuid::new_v4());
    let file = std::env::temp_dir().join(name);
    crate::cli::saved::write_new(&file, include_bytes!("../../scripts/install.ps1"))?;
    let ended = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .arg("-From")
        .arg(program)
        .args(at_login.then_some("-Autostart"))
        .stdin(Stdio::null())
        .status()
        .await;
    let _ = std::fs::remove_file(&file);
    Ok(ended?.success())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::serve::state::temporary;

    #[tokio::test]
    async fn installs_itself_without_a_checkout() {
        let folder = temporary();
        let folder = folder.dir();
        let program = folder.join("a new ohand");
        std::fs::write(&program, "#!/bin/sh\necho 'ohand 1'\n").unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o700)).unwrap();
        let bin = folder.join("home/bin");
        let mut command = bash(&program, false);
        command
            .env("HOME", folder.join("home"))
            .env("OHAND_INSTALL_DIR", &bin)
            .env_remove("XDG_CONFIG_HOME")
            .stdout(Stdio::null());
        // Again, as after an update.
        for _ in 0..2 {
            assert!(run_script(&mut command).await.unwrap());
            let installed = std::fs::read(bin.join("ohand")).unwrap();
            assert_eq!(installed, std::fs::read(&program).unwrap());
        }
    }
}
