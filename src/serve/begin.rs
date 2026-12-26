//! The server for the saved iPhone, for the end of `ohand setup`: in the same process,
//! or run by the system from now on.

use std::{
    ffi::OsString,
    future::Future,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use tokio::{io::AsyncWriteExt, process::Command, time::sleep};

pub use super::invite::another_iphone;
use super::{
    DEFAULT_PORT, Options, Security, handover,
    invite::{look, serving},
    run_until,
    state::Store,
};
use crate::{
    aloud,
    cli::{keeper, saved::Address, setup::words::Words, versions},
    control::{Connect, Fault, Say, Services, iphone::Tailscale, watching::Film},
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

/// Serves the saved iPhone in this process, until `end`. Only what goes wrong is said,
/// through `say`.
pub async fn here(
    store: Store,
    say: impl Fn(&Words) + Send + 'static,
    end: impl Future<Output = ()>,
) -> Result<()> {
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
    aloud::through(say);
    let ended = with_iphone_until(options, iphone, end).await;
    aloud::no_more();
    ended
}

/// Agents that came before anybody noted for which iPhone cannot use the saved one.
pub fn leave_unknown_agents(store: &Store) -> Result<()> {
    let (_, iphone) = saved(store)?;
    store.update(|s| s.starts_anew(&iphone))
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
    let late = |_| {
        Err(match look(store) {
            Ok(_) => another_iphone(),
            // It is still starting, or another version.
            Err(why) if handover::is_served(store) => Error::Invalid(why),
            Err(_) => {
                Error::Invalid("the server did not start. Run `ohand serve` to see why".into())
            }
        })
    };
    tokio::time::timeout(STARTING, ready)
        .await
        .unwrap_or_else(late)
}

/// The system runs the server from now on and after every login.
pub async fn at_login(store: &Store) -> Result<()> {
    at_login_is(Change::AtLogin(&this_program()?)).await?;
    is_ready(store).await
}

/// Why [`at_login`] would not work. Changes nothing.
pub async fn try_at_login() -> Result<()> {
    at_login_is(Change::TryAtLogin(&this_program()?)).await
}

/// Ends that. A server that it started ends too, and nothing is installed.
pub async fn not_at_login() -> Result<()> {
    at_login_is(Change::NotAtLogin).await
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
    let film = Film::default();
    let options = Options {
        commands: Some(iphone.clone()),
        screen: Some(Arc::new(film.clone())),
        ..options
    };
    // The commands and the server would both send inputs to the iPhone.
    let _claim = keeper::take_over(options.store.dir()).await?;
    versions::follow(options.store.dir(), |notice| say!("{notice}"));
    let file = iphone.pairing_file.clone();
    let phone = move |key| {
        say!("Connecting to the iPhone now. If its developer image is missing, it is restored.");
        let phone = tailscale(iphone).film(film);
        Same { phone, file, key }
    };
    run_until(options, phone, end).await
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

    fn film(&self) -> Option<Film> {
        self.phone.film()
    }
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

/// What the script that installs ohand is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change<'a> {
    /// Only whether [`Change::AtLogin`] would work.
    TryAtLogin(&'a Path),
    /// Installs this program, and starts it at login.
    AtLogin(&'a Path),
    NotAtLogin,
    /// Fails unless it does.
    IsAtLogin,
    /// Only whether the script installed this program, and nobody changed it.
    Look(&'a Path),
    /// Puts a program in place of the installed one. What starts at login starts again.
    Replace {
        replaced: &'a Path,
        program: &'a Path,
    },
}

/// The scripts say this about a program that they did not install.
pub const OTHER_PROGRAM: &str = "was not installed by this script";

/// The script that installs ohand also knows how to start it at login, and how to
/// remove all of that again.
fn cannot_install(e: io::Error) -> Error {
    Error::Invalid(format!("cannot install ohand: {e}"))
}

fn this_program() -> Result<PathBuf> {
    std::env::current_exe().map_err(cannot_install)
}

async fn at_login_is(wanted: Change<'_>) -> Result<()> {
    if !can_be_at_login() {
        return Err(Error::Invalid(
            "a server that starts at login uses the usual settings folder. Leave OHAND_STATE_DIR \
             out"
            .into(),
        ));
    }
    let done = script(wanted, &[]).await.map_err(cannot_install)?;
    done.map_err(|why| {
        Error::Invalid(match wanted {
            Change::AtLogin(_) => format!("ohand was not installed: {why}"),
            _ => why,
        })
    })
}

/// Changes what is installed. `env` is only for tests.
pub async fn change(wanted: Change<'_>, env: &[(&'static str, OsString)]) -> Result<()> {
    let done = script(wanted, env).await;
    done.map_err(|e| Error::Invalid(format!("cannot run the install script: {e}")))?
        .map_err(Error::Invalid)
}

async fn script(
    wanted: Change<'_>,
    env: &[(&'static str, OsString)],
) -> io::Result<std::result::Result<(), String>> {
    if cfg!(windows) {
        return with_powershell(wanted, env).await;
    }
    let mut command = bash(wanted);
    command.envs(env.iter().cloned());
    run_script(&mut command, SCRIPT).await
}

/// Control-C in the terminal does not reach it.
pub fn apart(command: &mut Command) {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
}

fn bash(wanted: Change<'_>) -> Command {
    let mut command = Command::new("bash");
    command.args(["-s", "--"]);
    // Setup itself may be what runs this.
    match wanted {
        Change::TryAtLogin(program) => command
            .args(["--check", "--autostart", "--from"])
            .arg(program),
        Change::AtLogin(program) => command
            .args(["--no-setup", "--autostart", "--from"])
            .arg(program),
        Change::NotAtLogin => command.arg("--remove-autostart"),
        Change::IsAtLogin => command.arg("--has-autostart"),
        Change::Look(program) => command.args(["--check", "--replaces"]).arg(program),
        Change::Replace { replaced, program } => command
            .args(["--no-setup", "--replaces"])
            .arg(replaced)
            .arg("--from")
            .arg(program),
    };
    if matches!(wanted, Change::Look(_) | Change::Replace { .. }) {
        // It is where it is.
        command.env_remove("OHAND_INSTALL_DIR");
        apart(&mut command);
    }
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
    wanted: Change<'_>,
    env: &[(&'static str, OsString)],
) -> io::Result<std::result::Result<(), String>> {
    let name = format!("ohand-install-{}.ps1", uuid::Uuid::new_v4());
    let file = std::env::temp_dir().join(name);
    crate::cli::saved::write_new(&file, include_bytes!("../../scripts/install.ps1"))?;
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        // Of a newer PowerShell that this runs in. This one could not load those modules.
        .env_remove("PSModulePath")
        .envs(env.iter().cloned());
    match wanted {
        Change::TryAtLogin(program) => command.args(["-Check", "-Autostart", "-From"]).arg(program),
        Change::AtLogin(program) => command
            .args(["-NoSetup", "-Autostart", "-From"])
            .arg(program),
        Change::NotAtLogin => command.arg("-RemoveAutostart"),
        Change::IsAtLogin => command.arg("-HasAutostart"),
        Change::Look(program) => command.args(["-Check", "-Replaces"]).arg(program),
        Change::Replace { replaced, program } => command
            .args(["-NoSetup", "-Replaces"])
            .arg(replaced)
            .arg("-From")
            .arg(program),
    };
    if matches!(wanted, Change::Replace { .. }) {
        apart(&mut command);
    }
    let ended = command.stdin(Stdio::null()).output().await;
    let _ = std::fs::remove_file(&file);
    Ok(said(&ended?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{
            calls::{Calls, Measured},
            switcher::{Watch, Watched},
        },
        control::{Control, Limits, watching::VideoFrame},
        serve::{
            state::temporary,
            timing::{Clock, Timed},
        },
    };

    /// An iPhone that has video.
    struct Filmed(crate::fake::Fake, Film);

    impl Connect for Filmed {
        type Device = crate::fake::Fake;

        async fn connect(&mut self, say: Say<'_>) -> std::result::Result<Self::Device, Fault> {
            self.0.connect(say).await
        }

        fn film(&self) -> Option<Film> {
            Some(self.1.clone())
        }
    }

    #[tokio::test]
    async fn the_video_comes_through_everything_around_the_connection() {
        let film = Film::default();
        let same = Same {
            phone: Filmed(crate::fake::Fake::default(), film.clone()),
            file: PathBuf::new(),
            key: String::new(),
        };
        let watched = Watched::new(same, Watch::default());
        let measured = Measured::new(watched, Calls::default());
        let timed = Timed::new(measured, Clock::default());
        let control = Control::start(timed, Limits::default());
        assert!(!film.is_watched());
        let viewers = [control.watch().unwrap(), control.watch().unwrap()];
        film.show(VideoFrame {
            is_key: true,
            data: [1, 2, 3].into(),
            made: None,
            came: tokio::time::Instant::now(),
        });
        for mut viewer in viewers {
            assert_eq!(*viewer.frames.try_recv().unwrap().data, [1, 2, 3]);
        }
        assert!(!film.is_watched());
    }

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
        assert!(done.unwrap().is_err());
    }

    /// Nothing starts with the computer here: the script gets a home folder of its own.
    #[cfg(unix)]
    #[tokio::test]
    async fn looks_first_and_removes_without_installing() {
        let folder = temporary();
        let folder = folder.dir();
        let (home, bin) = (folder.join("home"), folder.join("home/.cargo/bin"));
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("ohand");
        std::fs::write(&program, "#!/bin/sh\necho 'ohand 1'\n").unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let run = async |wanted| {
            let mut command = bash(wanted);
            let path = std::env::var("PATH").unwrap();
            command
                .env("HOME", &home)
                .env("PATH", format!("{}:{path}", bin.display()))
                .env_remove("OHAND_INSTALL_DIR")
                .env_remove("XDG_CONFIG_HOME");
            run_script(&mut command, SCRIPT).await.unwrap()
        };
        // As cargo puts it there.
        let why = run(Change::TryAtLogin(&program)).await.unwrap_err();
        assert!(why.contains(OTHER_PROGRAM), "{why}");
        assert_eq!(run(Change::NotAtLogin).await, Ok(()));
        let found = || std::fs::read_dir(&home).unwrap().count();
        assert_eq!(found(), 1, "it installed something");
    }
}
