//! The server for the saved iPhone, for the end of `ohand setup`: in the same process,
//! or run by the system from now on.

use std::{
    future::Future, io, path::Path, process::Stdio, sync::atomic::Ordering::Relaxed, time::Duration,
};

use tokio::{io::AsyncWriteExt, process::Command, time::sleep};

use super::{DEFAULT_PORT, Options, Security, invite::serving, run_until, state::Store};
use crate::{
    cli::{keeper, saved::Address},
    control::iphone::Tailscale,
    ending::asked_to_end,
    identity::Pairing,
    phone::{Error, Result},
};

/// What `ohand connections` calls an agent that nobody gave a name.
pub const NAME: &str = "Invited agent";
/// A new program can be checked by the system before it runs the first time.
const STARTING: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(200);
const SCRIPT: &[u8] = include_bytes!("../../scripts/install.sh");

/// Whether a server runs, and is ready for agents.
pub enum Running {
    No,
    /// For the saved iPhone.
    Yes,
    ForAnother,
}

pub fn running(store: &Store) -> Result<Running> {
    let Some(serving) = serving(store) else {
        return Ok(Running::No);
    };
    Ok(match serving.iphone == saved(store)?.1 {
        true => Running::Yes,
        false => Running::ForAnother,
    })
}

fn saved(store: &Store) -> Result<(Address, String)> {
    let iphone = Address::load(store.dir())?.ok_or_else(|| {
        Error::Invalid("no iPhone is saved yet. Pair one, then save it with `ohand use`".into())
    })?;
    let name = Pairing::read(&iphone.pairing_file)?.iphone();
    Ok((iphone, name))
}

/// Serves the saved iPhone in this process, until `end`. Says only what goes wrong.
pub async fn here(store: Store, end: impl Future<Output = ()>) -> Result<()> {
    let (iphone, _) = saved(&store)?;
    let options = Options {
        port: DEFAULT_PORT,
        address: None,
        names: Vec::new(),
        security: Security::Own,
        store,
        commands: None,
        screen: None,
    };
    crate::IS_QUIET.store(true, Relaxed);
    let ended = with_iphone_until(options, iphone, end).await;
    crate::IS_QUIET.store(false, Relaxed);
    ended
}

/// From now on, everything that the server of [`here`] says is printed again.
pub fn talk_again() {
    crate::IS_QUIET.store(false, Relaxed);
}

/// Waits until the server for the saved iPhone is ready.
pub async fn is_ready(store: &Store) -> Result<()> {
    let ready = async {
        loop {
            if let Running::Yes = running(store)? {
                return Ok(());
            }
            sleep(POLL).await;
        }
    };
    let late = |_| match running(store) {
        Ok(Running::ForAnother) => Err(another_iphone()),
        _ => Err(Error::Invalid(
            "the server did not start. Run `ohand serve` to see why".into(),
        )),
    };
    tokio::time::timeout(STARTING, ready)
        .await
        .unwrap_or_else(late)
}

pub fn another_iphone() -> Error {
    Error::Invalid(
        "`ohand serve` runs for another iPhone than the saved one. Stop it and try again. If it \
         starts at login with its own --host or --fake, those arguments were kept. Install the \
         autostart again with the ones you want"
            .into(),
    )
}

/// The system runs the server from now on and after every login.
pub async fn at_login(store: &Store) -> Result<()> {
    set_at_login(AtLogin::On).await?;
    is_ready(store).await
}

/// Ends that. A server that it started ends too.
pub async fn not_at_login() -> Result<()> {
    set_at_login(AtLogin::Off).await
}

/// Serves an iPhone on Tailscale until Ctrl-C, and keeps the commands away from it.
pub async fn with_iphone(options: Options, iphone: Address) -> Result<()> {
    with_iphone_until(options, iphone, asked_to_end()).await
}

async fn with_iphone_until(
    options: Options,
    iphone: Address,
    end: impl Future<Output = ()>,
) -> Result<()> {
    let options = Options {
        commands: Some(iphone.clone()),
        ..options
    };
    // The commands and the server would both send inputs to the iPhone.
    let _claim = keeper::take_over(options.store.dir()).await?;
    let phone = move || {
        say!("Connecting to the iPhone now. If its developer image is missing, it is restored.");
        tailscale(iphone)
    };
    run_until(options, phone, end).await
}

pub(super) fn tailscale(iphone: Address) -> Tailscale {
    let phone = Tailscale::new(iphone.host, iphone.pairing_file).port(iphone.port);
    match iphone.proxy {
        Some(proxy) => phone.proxy(proxy),
        None => phone,
    }
}

/// Whether a server at login would use the settings folder of this command.
pub fn can_be_at_login() -> bool {
    std::env::var_os("OHAND_STATE_DIR").is_none()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtLogin {
    On,
    Off,
}

/// The script that installs ohand also knows how to start it at login, and how to
/// remove all of that again.
async fn set_at_login(at_login: AtLogin) -> Result<()> {
    if !can_be_at_login() {
        return Err(Error::Invalid(
            "a server that starts at login uses the usual settings folder. Leave OHAND_STATE_DIR \
             out"
            .into(),
        ));
    }
    let failed = |e: io::Error| Error::Invalid(format!("cannot install ohand: {e}"));
    let program = std::env::current_exe().map_err(failed)?;
    let done = if cfg!(windows) {
        with_powershell(&program, at_login).await
    } else {
        run_script(&mut bash(&program, at_login), SCRIPT).await
    };
    done.map_err(failed)?
        .map_err(|why| Error::Invalid(format!("ohand was not installed: {why}")))
}

fn bash(program: &Path, at_login: AtLogin) -> Command {
    let mut command = Command::new("bash");
    // Setup itself may be what runs this.
    command
        .args(["-s", "--", "--no-setup", "--from"])
        .arg(program)
        .arg(match at_login {
            AtLogin::On => "--autostart",
            AtLogin::Off => "--no-autostart",
        });
    command
}

/// Without a file, which someone else could change. What the script says is only
/// returned when it failed.
async fn run_script(
    command: &mut Command,
    text: &[u8],
) -> io::Result<std::result::Result<(), String>> {
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    let mut script = command.stdin(Stdio::piped()).spawn()?;
    let input = script.stdin.take();
    let write = async {
        match input {
            Some(mut input) => input.write_all(text).await,
            None => Ok(()),
        }
    };
    let (written, ended) = tokio::join!(write, script.wait_with_output());
    let ended = said(&ended?);
    // One that ended early has said why. That it read no further says nothing.
    if ended.is_ok() {
        written?;
    }
    Ok(ended)
}

fn said(ended: &std::process::Output) -> std::result::Result<(), String> {
    if ended.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&ended.stderr);
    let last = said.lines().map(str::trim).rfind(|line| !line.is_empty());
    let last = last.unwrap_or("the script did not say why");
    Err(last.trim_start_matches("error: ").to_owned())
}

async fn with_powershell(
    program: &Path,
    at_login: AtLogin,
) -> io::Result<std::result::Result<(), String>> {
    let name = format!("ohand-install-{}.ps1", uuid::Uuid::new_v4());
    let file = std::env::temp_dir().join(name);
    crate::cli::saved::write_new(&file, include_bytes!("../../scripts/install.ps1"))?;
    let ended = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .args(["-NoSetup", "-From"])
        .arg(program)
        .arg(match at_login {
            AtLogin::On => "-Autostart",
            AtLogin::Off => "-NoAutostart",
        })
        .stdin(Stdio::null())
        .output()
        .await;
    let _ = std::fs::remove_file(&file);
    Ok(said(&ended?))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::serve::state::temporary;

    #[tokio::test]
    async fn a_script_that_ends_early_is_not_an_error_of_its_own() {
        let mut long = b"exit 3\n".to_vec();
        long.resize(1 << 20, b'#');
        let mut command = Command::new("bash");
        let done = run_script(command.arg("-s"), &long).await;
        assert!(done.unwrap().is_err());
    }

    #[tokio::test]
    async fn installs_itself_without_a_checkout() {
        let folder = temporary();
        let folder = folder.dir();
        let program = folder.join("a new ohand");
        std::fs::write(&program, "#!/bin/sh\necho 'ohand 1'\n").unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o700)).unwrap();
        let bin = folder.join("home/bin");
        let mut command = bash(&program, AtLogin::Off);
        command
            .env("HOME", folder.join("home"))
            .env("OHAND_INSTALL_DIR", &bin)
            .env_remove("XDG_CONFIG_HOME")
            .stdout(Stdio::null());
        // Again, as after an update.
        for _ in 0..2 {
            assert!(run_script(&mut command, SCRIPT).await.unwrap().is_ok());
            let installed = std::fs::read(bin.join("ohand")).unwrap();
            assert_eq!(installed, std::fs::read(&program).unwrap());
        }
    }
}
