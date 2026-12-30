mod manage;

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, error::ErrorKind};
use orchardhand::{
    STACK_SIZE,
    cli::{
        self, for_agent, help, keeper, listening,
        saved::{self, Address, write_new},
        setup::{
            self, World,
            words::{Language, Line},
        },
        status::{self, Status},
        terminal::Terminal,
        through::{self, check_new},
        versions,
        way::{self, Kind, Way},
        why, wrong,
    },
    developer_mode,
    fake::Fake,
    launch,
    native::{Native, NativeAt, REMOTE_PAIRING_PORT, usb_provider},
    phone::{Error, Phone, Reach, Result},
    plain,
    proxy::LocalProxy,
    runner::RunnerAt,
    serve::{self, shortcut::Works, state::Store, voice},
    steps::Steps,
};

/// Give your AI agent a real iPhone.
#[derive(Parser)]
#[command(name = "ohand", version, disable_help_subcommand = true)]
struct Cli {
    #[command(flatten)]
    target: Target,
    /// Print no columns, for screen readers. A list then has one line for each entry, with
    /// commas between its parts [env: OHAND_PLAIN=1]
    #[arg(long, global = true)]
    plain: bool,
    /// Without one, the help is shown.
    #[command(subcommand)]
    command: Option<Command>,
}

/// Without any of these, the iPhone from `ohand use` is used, or else the one on
/// the USB cable.
// clap does not read the environment, because a wrong value there would then stop
// `ohand take` too.
#[derive(Args)]
#[command(next_help_heading = "Another iPhone than the saved one")]
struct Target {
    /// Use a WebDriverAgent runner at this address, e.g. http://<iphone>:8100
    /// [env: OHAND_RUNNER]
    #[arg(long, global = true, conflicts_with = "host")]
    runner: Option<String>,
    /// Reach the iPhone at this IP address instead of over the cable
    /// [env: OHAND_HOST]
    #[arg(long, global = true)]
    host: Option<IpAddr>,
    /// Port the iPhone accepts paired computers on
    #[arg(long, global = true, default_value_t = REMOTE_PAIRING_PORT)]
    host_port: u16,
    /// Pairing file made by `ohand pair` [env: OHAND_PAIRING_FILE]
    #[arg(long, global = true)]
    pairing_file: Option<PathBuf>,
    /// Reach the iPhone's Tailscale address through this proxy: 127.0.0.1:1055
    /// for SOCKS5, http://127.0.0.1:1055 for HTTP. For Tailscale in userspace
    /// mode. It has to run on this computer, and nothing connects without it
    /// when it fails [env: OHAND_PROXY]
    // Not read by clap, which could not tell `--proxy-trusted` where it is from.
    #[arg(long, value_name = "[http://]IP:PORT", global = true)]
    proxy: Option<String>,
    /// Also accept a private address of another computer in --proxy, but not in
    /// OHAND_PROXY. Whoever runs the proxy sees when and how much is sent, and
    /// can end the connection
    #[arg(long, global = true)]
    proxy_trusted: bool,
}

impl Target {
    fn proxy(&self) -> Result<Option<LocalProxy>> {
        match (&self.proxy, self.proxy_trusted) {
            (Some(text), true) => LocalProxy::trusted(text).map(Some),
            (Some(text), false) => text.parse().map(Some).map_err(Error::Invalid),
            (None, true) => Err(Error::Invalid(
                "--proxy-trusted only works together with --proxy, not with OHAND_PROXY".into(),
            )),
            (None, false) => match std::env::var_os("OHAND_PROXY") {
                Some(text) => text
                    .to_string_lossy()
                    .parse()
                    .map(Some)
                    .map_err(|e| Error::Invalid(format!("OHAND_PROXY: {e}"))),
                None => Ok(None),
            },
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// Connect your iPhone, one step at a time. Run it again at any time: it only
    /// does what is missing
    Setup {
        /// Pair again, for example after the iPhone was erased. Keeps the old
        /// pairing file
        #[arg(long)]
        pair_again: bool,
        /// Which of your iPhones it is, by its name in Tailscale. Otherwise setup asks
        /// when several are online
        #[arg(long, value_name = "NAME")]
        iphone: Option<String>,
        /// Start the server when you log in to this computer, without asking
        #[arg(long)]
        at_login: bool,
        /// Only stop starting the server when you log in
        #[arg(long, conflicts_with_all = ["at_login", "pair_again", "iphone"])]
        not_at_login: bool,
    },
    /// Check this computer's connection to the iPhone
    Status {
        /// Also check screen reading without showing the screen or sending input
        #[arg(long)]
        read: bool,
        /// Ask before pressing 7 once in an empty Calculator on the saved iPhone
        #[arg(long, conflicts_with_all = ["json", "read"])]
        try_seven: bool,
        /// Show every step of connecting, with its port and time. Shows
        /// neither the iPhone's address nor keys
        #[arg(long, short)]
        verbose: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    #[command(flatten)]
    Phone(cli::Command),
    /// Any other word is looked up in `ohand alias list`.
    #[command(external_subcommand)]
    Other(Vec<String>),
    /// Turn the screen off. Only you can unlock it again
    Lock,
    /// Pair a new iPhone over Wi-Fi so --host works later. No cable needed
    Pair {
        /// Where to save the pairing. The file must not exist yet
        #[arg(required_unless_present_any = ["show_developer_mode", "for_agent"])]
        file: Option<PathBuf>,
        /// Pair over the USB cable instead
        #[arg(long)]
        cable: bool,
        /// Only ask the iPhone on the cable to show Developer Mode in Settings, if
        /// it is missing there. Does not turn it on, and does not pair
        #[arg(long, conflicts_with_all = ["file", "cable"])]
        show_developer_mode: bool,
        /// For the owner, near the iPhone: help an agent on another computer in your
        /// tailnet to pair. It gets the key, and this computer keeps nothing
        #[arg(long, conflicts_with_all = ["file", "cable", "show_developer_mode"])]
        for_agent: bool,
        /// For the agent: pair through the computer that made this text with
        /// --for-agent. The iPhone can be anywhere. - reads it from standard input
        #[arg(long, value_name = "TEXT", conflicts_with_all = ["cable", "show_developer_mode", "for_agent"])]
        through: Option<String>,
        /// Which of your iPhones it is, by its name in Tailscale, if several are online
        // A flag that conflicts with what is there is not required, so that is said, too.
        #[arg(long, value_name = "NAME", requires = "for_agent", conflicts_with_all = ["file", "show_developer_mode"])]
        iphone: Option<String>,
        /// Where the agent reaches this computer: one of its own Tailscale addresses
        #[arg(long, value_name = "IP", requires = "for_agent", conflicts_with_all = ["file", "show_developer_mode"])]
        address: Option<IpAddr>,
        /// The port for that. It is only open during the pairing
        #[arg(long, requires = "for_agent", conflicts_with_all = ["file", "show_developer_mode"], default_value_t = for_agent::PORT)]
        port: u16,
    },
    /// Start a runner that is already installed
    Start {
        /// The bundle ID of the runner
        bundle_id: String,
        /// iPhone address the runner listens on. It has NO authentication:
        /// anyone who can reach this address can control the iPhone
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
        /// Port the runner listens on
        #[arg(long, default_value_t = 8100)]
        port: u16,
    },
    /// Show how to use ohand
    Help {
        /// A command, or `agent` for what an agent has to know, or `results`
        topic: Vec<String>,
        /// With `agent`: everything on one page, about 90 KB
        #[arg(long, conflicts_with = "json")]
        all: bool,
        /// Print the same content as JSON
        #[arg(long)]
        json: bool,
    },
    #[command(flatten)]
    Manage(manage::Manage),
    /// Let AI agents on your tailnet control the iPhone over MCP. Each agent
    /// needs your approval, see `ohand approve`
    Serve {
        /// Port to listen on
        #[arg(long, default_value_t = serve::DEFAULT_PORT, value_parser = clap::value_parser!(u16).range(1024..))]
        port: u16,
        /// Which of this computer's Tailscale addresses to use, if not the first
        #[arg(long, value_name = "IP")]
        address: Option<IpAddr>,
        /// Another name agents use for this computer, e.g. its MagicDNS name
        #[arg(long, value_name = "NAME")]
        allow_host: Vec<String>,
        /// Use a pretend iPhone, to try the server without touching a real one
        #[arg(long, conflicts_with_all = ["runner", "host"])]
        fake: bool,
        /// Use this certificate (PEM), e.g. from `tailscale cert`, and not the one
        /// that ohand makes. For agents that cannot be given a certificate. Needs
        /// --allow-host with the certificate's name
        #[arg(long, value_name = "FILE", requires_all = ["tls_key", "allow_host"])]
        tls_cert: Option<PathBuf>,
        /// The certificate's key. Only your user may be able to read it
        #[arg(long, value_name = "FILE", requires = "tls_cert")]
        tls_key: Option<PathBuf>,
        /// Serve plain HTTP. Agents cannot tell then whether they talk to this
        /// server or to another program on its address
        #[arg(long, conflicts_with = "tls_cert")]
        insecure_http: bool,
    },
}

const INSECURE: &str = "warning: this is plain HTTP. Another program that takes this address could \
get the agents' access to your iPhone.";

fn main() -> ExitCode {
    // Windows gives the main thread 1 MiB of stack, which is too little here, also for
    // reading the arguments.
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(|| {
            // The help is written before the arguments are read.
            if wants_plain() {
                plain::turn_on();
            }
            let root = || help::dress(Cli::command());
            let cli = root()
                .try_get_matches()
                .and_then(|matches| Cli::from_arg_matches(&matches))
                .unwrap_or_else(|e| wrong::exit(&e, &root()));
            if let Some(Command::Phone(command)) = &cli.command
                && let Err(e) = command.check()
            {
                let e = root().error(ErrorKind::MissingRequiredArgument, e);
                wrong::exit(&e, &root());
            }
            // Not after what the background process or `update` itself does.
            let may_tell = !matches!(
                cli.command,
                Some(Command::Phone(
                    cli::Command::Keep | cli::Command::Update { .. }
                ))
            );
            let code = start(cli, root);
            if may_tell && let Ok(dir) = saved::folder() {
                versions::tell_once(&dir);
            }
            code
        })
        .map(|thread| thread.join().unwrap_or(ExitCode::FAILURE))
        .unwrap_or_else(|e| fail(&Error::Invalid(format!("cannot start: {e}"))))
}

/// `--plain` anywhere before a `--`, or the setting for every command, or what the owner
/// said about how they use the screen.
fn wants_plain() -> bool {
    let has = |wanted: &str| {
        let mut words = std::env::args_os().skip(1).take_while(|word| word != "--");
        words.any(|word| word == wanted)
    };
    if has("--plain") {
        return true;
    }
    match std::env::var_os("OHAND_PLAIN").filter(|value| !value.is_empty()) {
        Some(value) => value == "1",
        None => !has("--json") && saved::folder().is_ok_and(|dir| listening::is_default(&dir)),
    }
}

fn start(
    Cli {
        mut target,
        plain: _,
        command,
    }: Cli,
    root: impl Fn() -> clap::Command,
) -> ExitCode {
    let command = command.unwrap_or(Command::Help {
        topic: Vec::new(),
        all: false,
        json: false,
    });
    let command = match command {
        Command::Help {
            mut topic,
            all,
            json,
        } => {
            if all {
                topic.push("--all".into());
            }
            return match show_help(&root(), &topic, json) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    why::say(&e);
                    ExitCode::from(2)
                }
            };
        }
        Command::Other(words) => match cli::aliased(&words, &root()) {
            Ok(command) => Command::Phone(command),
            Err(e) => {
                why::say(&e);
                return ExitCode::from(2);
            }
        },
        command => command,
    };
    if let Err(e) = target.complete(&command) {
        return fail(&e);
    }
    match command {
        // The background process is one of these. It gets its iPhone from the
        // command that started it, not from the environment.
        Command::Phone(command) if command.needs_no_iphone() => cli::run(command, None),
        Command::Phone(command) if target.runner.is_none() || command.is_local() => {
            match target.address(&command) {
                Ok(address) => cli::run(command, address),
                Err(e) => fail(&e),
            }
        }
        Command::Lock if target.runner.is_none() => match target.over_network() {
            Ok(Some(address)) => cli::run(cli::Command::lock(), Some(address)),
            Ok(None) => finish(run(target, Command::Lock)),
            Err(e) => fail(&e),
        },
        Command::Setup {
            not_at_login: true, ..
        } => finish(not_at_login()),
        Command::Setup {
            pair_again,
            at_login,
            iphone,
            ..
        } => set_up(&target, pair_again, iphone.as_deref(), at_login).unwrap_or_else(|e| fail(&e)),
        Command::Pair {
            for_agent: true,
            iphone,
            address,
            port,
            ..
        } => pair_for_agent(iphone.as_deref(), address, port).unwrap_or_else(|e| fail(&e)),
        Command::Status {
            verbose,
            json,
            read,
            try_seven,
        } => status(&target, verbose, json, read || try_seven, try_seven),
        command => finish(run(target, command)),
    }
}

fn finish(result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e),
    }
}

fn show_help(root: &clap::Command, topic: &[String], json: bool) -> Result<()> {
    let dir = saved::folder()?;
    if json {
        println!("{}", help::as_json(root, &dir));
    } else {
        println!("{}", help::text(root, &dir, topic)?.trim_end());
    }
    Ok(())
}

fn fail(e: &Error) -> ExitCode {
    why::say(e);
    ExitCode::FAILURE
}

impl Target {
    /// Adds what the environment says, unless the command needs no iPhone. clap does
    /// not see a conflict when one option comes before the command and the other
    /// after it.
    fn complete(&mut self, command: &Command) -> Result<()> {
        let needs_no_iphone = match command {
            // It may need a proxy on its way to the tailnet.
            Command::Pair {
                through: Some(_), ..
            } => return Ok(()),
            Command::Setup { .. }
            | Command::Pair { .. }
            | Command::Start { .. }
            | Command::Manage(_)
            | Command::Serve { fake: true, .. } => true,
            Command::Phone(command) => command.needs_no_iphone(),
            _ => false,
        };
        if needs_no_iphone {
            return match self.proxy.is_some() || self.proxy_trusted {
                true => Err(Error::Invalid(
                    "this command does not use a proxy. Leave out --proxy and --proxy-trusted"
                        .into(),
                )),
                false => Ok(()),
            };
        }
        let given = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        if self.runner.is_none() {
            self.runner = given("OHAND_RUNNER").map(|url| url.to_string_lossy().into());
        }
        if self.pairing_file.is_none() {
            self.pairing_file = given("OHAND_PAIRING_FILE").map(PathBuf::from);
        }
        if self.host.is_none()
            && let Some(host) = given("OHAND_HOST")
        {
            let host = host.to_string_lossy().parse();
            self.host = Some(
                host.map_err(|_| Error::Invalid("OHAND_HOST has to be an IP address".into()))?,
            );
        }
        match command {
            _ if self.runner.is_none() => Ok(()),
            _ if self.host.is_some() => Err(Error::Invalid(
                "a runner and --host cannot be used together; leave out one of them, also in the \
                 environment"
                    .into(),
            )),
            _ if self.proxy()?.is_some() => Err(no_host()),
            Command::Phone(command) if command.needs_no_runner() => Err(Error::Invalid(
                "this command does not work with a runner; leave out --runner or OHAND_RUNNER"
                    .into(),
            )),
            _ => Ok(()),
        }
    }

    /// The proxy for this iPhone, also when only `ohand use` was told about it.
    fn proxy_to(&self, host: IpAddr) -> Result<Option<LocalProxy>> {
        match self.proxy()? {
            Some(proxy) => Ok(Some(proxy)),
            None => saved::proxy_for(&saved::folder()?, host),
        }
    }

    /// The iPhone that the command line names.
    fn address(&self, command: &cli::Command) -> Result<Option<Address>> {
        let host = match command {
            cli::Command::Use { iphone, direct } => {
                // Before anything is looked up or asked.
                let file = self.pairing_file.as_ref().ok_or_else(no_pairing_file)?;
                saved::check_private(file)?;
                if self.proxy()?.is_some() && *direct {
                    return Err(Error::Invalid("use either --direct or --proxy".into()));
                }
                Some(cli::named::find(iphone)?)
            }
            _ => self.host,
        };
        match (host, &self.pairing_file) {
            (Some(host), Some(file)) => {
                let address = Address::new(host, self.host_port, file)?;
                let proxy = match command {
                    cli::Command::Use { direct: true, .. } => None,
                    _ => self.proxy_to(host)?,
                };
                Ok(Some(address.through(proxy)))
            }
            (Some(_), None) => Err(no_pairing_file()),
            // Without the proxy the iPhone would be reached directly.
            (None, _) if self.proxy()?.is_some() => self.saved(),
            (None, _) => Ok(None),
        }
    }

    /// The iPhone that `status` and `lock` use, if it is not on the cable.
    fn over_network(&self) -> Result<Option<Address>> {
        match self.host {
            Some(_) => self.address(&cli::Command::lock()),
            None => self.saved(),
        }
    }

    /// Whether it is the iPhone from `ohand use`, also when its address was given.
    fn is_saved(&self, dir: &Path) -> bool {
        // After the wait, recheck permissions and the current proxy. Without
        // an explicit host this fresh address is itself the saved one.
        if self.host.is_none() {
            return self.saved().is_ok_and(|address| address.is_some());
        }
        let address = self.over_network().ok().flatten();
        address.is_some_and(|address| address.is_saved_in(dir))
    }

    /// The iPhone for `ohand serve`.
    fn to_serve(&self) -> Result<Address> {
        let iphone = match (self.host, &self.pairing_file, &self.runner) {
            (Some(host), Some(file), None) => {
                Some(Address::new(host, self.host_port, file)?.through(self.proxy_to(host)?))
            }
            (None, None, None) => self.saved()?,
            _ => None,
        };
        iphone.ok_or_else(|| {
            Error::Invalid(
                "ohand serve reaches the iPhone over Tailscale only. Save one with `ohand use`, \
                 give --host and --pairing-file, or try it with --fake"
                    .into(),
            )
        })
    }

    /// The iPhone from `ohand use`. A proxy given now replaces the saved one.
    fn saved(&self) -> Result<Option<Address>> {
        let saved = Address::load(&saved::folder()?)?;
        match self.proxy()? {
            Some(_) if saved.is_none() => Err(no_host()),
            Some(proxy) => Ok(saved.map(|address| address.through(Some(proxy)))),
            None => Ok(saved),
        }
    }
}

/// A proxy must never be left out without a word.
fn no_host() -> Error {
    Error::Invalid(
        "a proxy also needs --host or an iPhone saved with `ohand use`, and does not work with \
         --runner"
            .into(),
    )
}

/// Not left to clap, which does not see `--pairing-file` after the command when
/// the address comes from the environment.
fn no_pairing_file() -> Error {
    Error::Invalid("an address also needs --pairing-file".into())
}

#[tokio::main]
async fn run(target: Target, command: Command) -> Result<()> {
    match command {
        Command::Pair {
            file: Some(file),
            through: Some(text),
            ..
        } => {
            let file = check_new(file)?;
            let (dir, proxy) = (saved::folder()?, target.proxy()?);
            let invitation = through::invitation(&text)?;
            return through::until_ended(&dir, &file, &invitation, proxy).await;
        }
        Command::Pair { file, cable, .. } => {
            return match file {
                Some(file) => pair(file, cable).await,
                None => show_developer_mode().await,
            };
        }
        Command::Start {
            bundle_id,
            bind,
            port,
        } => {
            return tokio::select! {
                result = launch::run(&bundle_id, bind, port) => result,
                _ = tokio::signal::ctrl_c() => Ok(()),
            };
        }
        Command::Manage(command) => return manage::run(command).await,
        Command::Serve {
            port,
            address,
            allow_host,
            fake,
            tls_cert,
            tls_key,
            insecure_http,
        } => {
            let security = match tls_cert.zip(tls_key) {
                Some((cert, key)) => serve::Security::Files(cert, key),
                None if insecure_http => {
                    eprintln!("{INSECURE}");
                    serve::Security::PlainHttp
                }
                None => serve::Security::Own,
            };
            let options = |screen| {
                let store = Store::open_default()?;
                Ok(serve::Options {
                    port,
                    address,
                    names: allow_host,
                    security,
                    commands: None,
                    store,
                    screen,
                })
            };
            if fake {
                let fake = Fake::default();
                return serve::run(options(Some(Arc::new(fake.clone())))?, |_| fake).await;
            }
            let iphone = target.to_serve()?.for_connection()?;
            return serve::begin::with_iphone(options(None)?, iphone).await;
        }
        _ => {}
    }
    if let Some(url) = target.runner {
        return control(RunnerAt(url).reach().await?, command).await;
    }
    control(NativeAt::Cable.reach().await?, command).await
}

/// Steps and words around the answer. With --json, only that is on standard output.
type Tell<'a> = &'a (dyn Fn(&str) + Sync);

#[tokio::main]
async fn status(
    target: &Target,
    verbose: bool,
    json: bool,
    read: bool,
    try_seven: bool,
) -> ExitCode {
    let tell = |line: &str| match (verbose, json) {
        (false, _) => {}
        (true, false) => println!("{line}"),
        (true, true) => eprintln!("{line}"),
    };
    let found = match (&target.runner, saved::folder()) {
        (Some(url), _) => match runner_status(url).await {
            Ok(said) if !json && !read => {
                println!("{said}\nScreen reading not checked.\nInput not checked.");
                return ExitCode::SUCCESS;
            }
            Ok(_) => Status {
                connected: true,
                way: Some(Kind::Runner),
                checks: read.then(status::Checks::unsupported),
                ..Status::default()
            },
            Err(e) => Status::runner_failed(&e),
        },
        (None, Ok(dir)) => {
            let found = Box::pin(find_status(target, &dir, &tell, read, try_seven)).await;
            found
                .unwrap_or_else(|e| Status::failed(&e.to_string(), Way::default()))
                .with_last(&dir, target.is_saved(&dir))
        }
        (None, Err(e)) => return fail(&e),
    };
    let store = saved::folder().and_then(|dir| Store::open(&dir));
    let newer = saved::folder().ok().and_then(|dir| versions::newer(&dir));
    let found = Status {
        checks: found.checks.or_else(|| read.then(status::Checks::default)),
        new_version: newer.map(|newer| newer.to_string()),
        shortcut: store.as_ref().ok().and_then(Works::look),
        ask: store.ok().and_then(|store| voice::works(&store)),
        ..found
    };
    let headline = found.headline();
    if json {
        match cli::json(&found) {
            Ok(text) => println!("{text}"),
            Err(e) => return fail(&e),
        }
    } else if Terminal::of_a_command().language() == Language::Korean {
        println!("{}", found.in_korean().join("\n"));
    } else {
        let lines = found.lines();
        match &headline {
            Ok(first) => println!("{first}\n{}", lines.join("\n")),
            Err(why) => eprintln!("error: {why}\n{}", lines.join("\n")),
        }
    }
    if headline.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn runner_status(url: &str) -> Result<String> {
    RunnerAt(url.to_owned()).reach().await?.status().await
}

async fn find_status(
    target: &Target,
    dir: &Path,
    tell: Tell<'_>,
    read: bool,
    try_seven: bool,
) -> Result<Status> {
    if let Some(address) = target.over_network()? {
        let address = address.for_connection()?;
        let mut found = status_of(address.clone(), dir, tell).await?.with_stops();
        if read && found.connected && found.reason.is_none() {
            found.checks = Some(
                Box::pin(status::Checks::run(
                    dir,
                    &address,
                    try_seven,
                    &Terminal::of_a_command(),
                ))
                .await,
            );
        }
        return Ok(found);
    }
    let phone = NativeAt::Cable.reach_in_steps(&Steps::new(tell)).await?;
    let way = Way {
        kind: Some(Kind::Cable),
        ..Way::default()
    };
    // Nobody asked over the cable whether the pairing for the network works.
    let mut found = Status::looked(status::look(phone).await, None, way).with_stops();
    if read && found.reason.is_none() {
        found.checks = Some(status::Checks::unsupported());
    }
    Ok(found)
}

/// Only one `ohand` may connect to the iPhone, so the background process answers
/// if it runs.
async fn status_of(address: Address, dir: &Path, tell: Tell<'_>) -> Result<Status> {
    let way = async {
        match address.proxy {
            // Tailscale here knows nothing of what is behind it.
            Some(_) => Way {
                kind: Some(Kind::Proxy),
                ..Way::default()
            },
            None => way::find(address.host).await,
        }
    };
    let (found, way) = status::with_side(keeper::check(dir, &address), way).await;
    if let Some(found) = found? {
        tell(
            "ohand has a connection already. To see the steps of a new one, run `ohand stop` \
             first, or stop `ohand serve`.",
        );
        return Ok(Status::of(found, way.unwrap_or_default()));
    }
    let _claim = keeper::claim_to_look(dir)
        .map_err(|e| Error::Invalid(format!("cannot claim the iPhone: {e}")))?
        .ok_or_else(|| {
            Error::Invalid("another ohand uses the iPhone, for example `ohand serve`".into())
        })?;
    let (host, is_direct) = (address.host, address.proxy.is_none());
    let phone = NativeAt::Network {
        host,
        port: address.port,
        pairing_file: address.pairing_file,
        proxy: address.proxy,
    };
    let reached = phone.reach_in_steps(&Steps::new(tell)).await;
    // Asked again, because connecting can change the way.
    let again = async {
        match way {
            Some(way) if !is_direct => way,
            _ => way::find(host).await,
        }
    };
    Ok(match reached {
        Ok(phone) => {
            let (health, way) = status::with_side(status::look(phone), again).await;
            Status::looked(health, Some(true), way.unwrap_or_default())
        }
        Err(e) => Status::failed(&e.to_string(), again.await),
    })
}

async fn control(mut phone: impl Phone, command: Command) -> Result<()> {
    match command {
        Command::Phone(command) => cli::run_on(phone, command).await?,
        Command::Lock => phone.lock().await?,
        Command::Setup { .. }
        | Command::Pair { .. }
        | Command::Start { .. }
        | Command::Serve { .. }
        | Command::Manage(_)
        | Command::Status { .. }
        | Command::Help { .. }
        | Command::Other(_) => unreachable!("handled in run"),
    }
    Ok(())
}

#[tokio::main]
async fn set_up(
    target: &Target,
    pair_again: bool,
    iphone: Option<&str>,
    at_login: bool,
) -> Result<ExitCode> {
    let given = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    // Later commands would use that and not what is saved here.
    if let Some(name) = cli::update::ELSEWHERE.into_iter().find(|name| given(name)) {
        return Err(Error::Invalid(format!(
            "`ohand setup` finds the iPhone itself, and {name} names another way. Unset it, or save \
             the iPhone with `ohand use`"
        )));
    }
    if target.host.is_some() || target.runner.is_some() || target.pairing_file.is_some() {
        return Err(Error::Invalid(
            "`ohand setup` finds the iPhone itself. Leave out --host, --runner and --pairing-file, \
             or save the iPhone with `ohand use`"
                .into(),
        ));
    }
    let dir = saved::folder()?;
    let terminal = Terminal::new();
    let world = setup::Real::new(&dir, &terminal);
    let done = tokio::select! {
        biased;
        _ = tokio::signal::ctrl_c() => {
            world.say(&Line::Stopped.into());
            None
        }
        done = Box::pin(setup::run(&dir, pair_again, iphone, &world)) => done?,
    };
    let Some(ready) = done else {
        return Ok(ExitCode::FAILURE);
    };
    let home = setup::end::Real::new(&dir, &terminal)?;
    Ok(
        match Box::pin(setup::end::finish(&home, at_login, ready.is_new)).await? {
            true => ExitCode::SUCCESS,
            false => ExitCode::FAILURE,
        },
    )
}

#[tokio::main]
async fn not_at_login() -> Result<()> {
    serve::begin::not_at_login().await?;
    Terminal::new().say(&Line::NoLongerAtLogin.into());
    Ok(())
}

/// The owner's part, for an agent on another computer.
#[tokio::main]
async fn pair_for_agent(
    iphone: Option<&str>,
    address: Option<IpAddr>,
    port: u16,
) -> Result<ExitCode> {
    let dir = saved::folder()?;
    let terminal = Terminal::new();
    let world = for_agent::Real {
        dir: &dir,
        terminal: &terminal,
        address,
        port,
    };
    Ok(match for_agent::until_ended(&world, iphone).await? {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

async fn show_developer_mode() -> Result<()> {
    let iphone = usb_provider().await?;
    developer_mode::show(&*iphone, developer_mode::PATIENCE, &|line| {
        println!("{line}");
    })
    .await?;
    println!("The iPhone was asked to show Developer Mode. Nothing was turned on.");
    println!(
        "On the iPhone, open Settings, then Privacy & Security. Developer Mode is near the end. \
         If Settings was open, close it first."
    );
    Ok(())
}

async fn pair(file: PathBuf, cable: bool) -> Result<()> {
    let file = check_new(file)?;
    let pairing = if cable {
        println!("Unlock the iPhone and allow the request if it shows one.");
        Native::over_usb().await?.pair("orchardhand").await?
    } else {
        orchardhand::pair::over_wifi(orchardhand::pair::HOW, &|line| println!("{line}"))
            .await
            .inspect_err(|_| eprintln!("To pair over the USB cable instead, add --cable."))?
    };
    // Waiting can take minutes. Do not write over a file that appeared since.
    write_new(&file, &pairing.to_bytes())
        .map_err(|e| Error::Invalid(format!("cannot write {}: {e}", file.display())))
        .inspect_err(|_| {
            eprintln!("The iPhone now lists a pairing that this computer lost. Remove it there.");
        })?;
    println!("Saved. Anyone with this file can control the iPhone, so keep it private.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_checks_the_pairing_file_for_an_explicit_host() {
        let dir = std::env::temp_dir().join(format!("ohand-serve-{}", uuid::Uuid::new_v4()));
        saved::secure(&dir).unwrap();
        let file = dir.join("pairing.plist");
        saved::write_private(&file, b"pairing").unwrap();
        let target = Target {
            host: Some("100.64.0.1".parse().unwrap()),
            host_port: 1056,
            pairing_file: Some(file.clone()),
            proxy: Some("127.0.0.1:1055".into()),
            proxy_trusted: false,
            runner: None,
        };
        let address = target.to_serve().unwrap();
        assert_eq!(address.port, 1056);
        assert!(address.proxy.is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        #[cfg(windows)]
        assert!(
            std::process::Command::new("icacls")
                .arg(&file)
                .args(["/grant", "*S-1-5-32-545:R"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let why = target.to_serve().err().unwrap().to_string();
        assert!(why.contains("pairing file must be private"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn root() -> clap::Command {
        help::dress(Cli::command())
    }

    /// The lines of a text that are examples of `ohand`.
    fn examples(text: &str) -> Vec<String> {
        let lines = text.lines().filter(|line| line.starts_with("  "));
        let lines = lines
            .map(str::trim)
            .filter(|line| line.starts_with("ohand "));
        lines.map(String::from).collect()
    }

    fn parse(root: &clap::Command, line: &str) -> std::result::Result<Cli, clap::Error> {
        let matches = root
            .clone()
            .try_get_matches_from(help::words(line).unwrap())?;
        Cli::from_arg_matches(&matches)
    }

    #[test]
    fn return_and_paste_are_separate_choices_for_a_single_type_command() {
        let root = root();
        for line in [
            "ohand type - --multiline",
            "ohand type - --paste --keyboard korean",
        ] {
            assert!(parse(&root, line).is_ok(), "{line}");
        }
        for options in [
            "--multiline --keyboard english",
            "--multiline --keep-words",
            "--multiline --screen one",
            "--multiline --paste --keyboard english",
            "--paste",
            "--paste --screen one",
            "--paste --keyboard english --keep-words",
        ] {
            assert!(
                parse(&root, &format!("ohand type - {options}")).is_err(),
                "{options}"
            );
        }
    }

    #[test]
    fn every_command_and_argument_has_help() {
        let root = root();
        let commands = help::commands(&root);
        for (name, command) in &commands {
            assert!(
                command.get_about().is_some(),
                "{name} does not say what it does"
            );
            let more = help::more(name).unwrap_or_else(|| panic!("{name} is not in help.rs"));
            assert!(!more.examples.is_empty(), "{name} has no example");
            assert_eq!(
                more.group.is_empty(),
                name.contains(' '),
                "{name} needs a group"
            );
            for arg in help::arguments(command) {
                assert!(arg.get_help().is_some(), "{} of {name}", arg.get_id());
            }
        }
        for more in help::MORE {
            assert!(
                commands.iter().any(|(name, _)| name == more.command),
                "{} is gone",
                more.command
            );
            for field in more.fields.iter().filter(|_| {
                ![
                    "check", "devices", "events", "history", "runs", "state", "status", "wait",
                ]
                .contains(&more.command)
                    && !more.command.starts_with("net")
            }) {
                assert!(
                    help::FIELDS.iter().any(|(name, ..)| name == field),
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn the_list_in_the_docs_has_every_command() {
        // Git can give Windows other ends of lines.
        let page = include_str!("../docs/reference/commands.md").replace("\r\n", "\n");
        let from = page.find("\n## Commands\n").unwrap();
        let list = &page[from..from + page[from..].find("\n\n`start` has").unwrap()];
        // What stands between backticks, such as `skill draft\|list`.
        let named: Vec<Vec<&str>> = list
            .split('`')
            .skip(1)
            .step_by(2)
            .map(|code| {
                let words = code.split(|c: char| !c.is_ascii_lowercase() && c != '-');
                words.filter(|word| !word.is_empty()).collect()
            })
            .collect();
        for (name, _) in help::commands(&root()) {
            let (command, below) = name.split_once(' ').unwrap_or((&name, ""));
            let mut spans = named
                .iter()
                .filter(|words| words.first() == Some(&command))
                .peekable();
            assert!(spans.peek().is_some(), "{name} is not in commands.md");
            // Where some of those below it are named, all are.
            let mut spans = spans.filter(|words| words.len() > 1).peekable();
            let is_there = spans.peek().is_none() || spans.any(|words| words.contains(&below));
            assert!(below.is_empty() || is_there, "{name} is not in commands.md");
        }
    }

    #[test]
    fn every_example_is_a_command_that_exists() {
        let dir = std::env::temp_dir().join("ohand-no-such-folder");
        let (root, mut found) = (root(), 0);
        for topic in [
            "",
            "agent",
            "agent --all",
            "results",
            "alias",
            "preset",
            "labs",
            "run",
        ] {
            let words: Vec<String> = topic.split_whitespace().map(String::from).collect();
            for line in examples(&help::text(&root, &dir, &words).unwrap()) {
                let parsed = parse(&root, &line).unwrap_or_else(|e| panic!("{line}: {e}"));
                // Any unknown word could be an alias.
                assert!(!matches!(parsed.command, Some(Command::Other(_))), "{line}");
                found += 1;
            }
        }
        assert!(found > 100, "{found}");
        for more in help::MORE {
            for line in more.examples {
                let first = format!("ohand {}", more.command);
                assert!(line.starts_with(&first), "{line} is below {}", more.command);
            }
        }
    }

    #[test]
    fn an_agent_gets_a_short_page_with_every_command() {
        let dir = std::env::temp_dir().join("ohand-no-such-folder");
        let root = root();
        let page = |words: &[&str]| {
            let words: Vec<_> = words.iter().map(|word| (*word).to_owned()).collect();
            help::text(&root, &dir, &words).unwrap()
        };
        let short = page(&["agent"]);
        assert!(short.len() < 20_000, "{} bytes", short.len());
        for (name, _) in help::commands(&root) {
            let start = format!("  {name} ");
            assert!(short.lines().any(|line| line.starts_with(&start)), "{name}");
        }
        let place = |title: &str| short.find(&format!("\n## {title}\n")).expect(title);
        for first in ["Is it ready?", "Rules", "Look, act, check", "Problems"] {
            assert!(place(first) < place("Commands"), "{first}");
        }
        // Nothing invites an agent to let itself in.
        for owners in ["approve", "invite", "give", "protected guide"] {
            let line = short
                .lines()
                .find(|line| line.starts_with(&format!("  {owners} ")));
            assert!(line.unwrap().ends_with("(only the owner)"), "{owners}");
        }
        assert!(page(&["agent", "--all"]).contains("\n## Presets\n"));
    }

    #[test]
    fn a_mistyped_command_names_the_nearest_one() {
        let near = |word| help::unknown(&root(), word).to_string();
        for (word, wanted) in [
            ("tpa", "tap"),
            ("opne", "open"),
            ("screens", "screen"),
            ("alais", "alias"),
            ("tkae", "take"),
        ] {
            assert!(near(word).contains(&format!("`ohand {wanted}`?")), "{word}");
        }
        // It would stop every agent.
        assert!(!near("tree").contains("ohand take"));
        assert!(!near("photograph").contains("Did you mean"));
    }

    #[test]
    fn a_wrong_command_is_explained_in_short_korean() {
        let root = root();
        let told = |line: &str| {
            let words = help::words(line).unwrap();
            let wrong = match parse(&root, line) {
                Err(wrong) => wrong,
                Ok(Cli {
                    command: Some(Command::Phone(command)),
                    ..
                }) => root.clone().error(
                    ErrorKind::MissingRequiredArgument,
                    command.check().unwrap_err(),
                ),
                Ok(_) => panic!("{line} is right"),
            };
            let told = wrong::in_korean(&wrong, &root, &words[1..], "ohand");
            assert!(told.starts_with("오류: "), "{told}");
            assert!(told.lines().count() <= 3, "{told}");
            told
        };
        for (line, parts) in [
            (
                "ohand take --nope",
                &[
                    "`ohand take` 명령에는 `--nope` 옵션이 없습니다.",
                    "`ohand take --help`",
                ][..],
            ),
            (
                "ohand --nope",
                &[
                    "`ohand` 명령에는 `--nope` 옵션이 없습니다.",
                    "`ohand --help`",
                ],
            ),
            (
                "ohand invite --txt",
                &["비슷한 명령은 `ohand invite --text`입니다."],
            ),
            ("ohand give extra", &["`extra`"]),
            (
                "ohand point remvoe",
                &[
                    "`ohand point remvoe` 명령은 없습니다.",
                    "비슷한 명령은 `ohand point remove`입니다.",
                ],
            ),
            (
                "ohand vault",
                &[
                    "`allow`, `share`, `list`, `remove` 중에서",
                    "`ohand vault list`",
                    "`ohand vault --help`",
                ],
            ),
            (
                "ohand serve --port abc",
                &["`abc` 값은 쓸 수 없습니다. 숫자를 쓰세요."],
            ),
            ("ohand serve --port 5", &["1024부터 65535까지"]),
            ("ohand serve --port", &["값이 빠졌습니다."]),
            (
                "ohand --host 192.0.2.1 approve",
                &[
                    "`<NUMBER>` 부분이 빠졌습니다.",
                    "`ohand approve 123456`",
                    "`ohand approve --help`",
                ],
            ),
            (
                "ohand tap 0.5 0.5 --double --hold 1",
                &["함께 쓸 수 없습니다."],
            ),
            ("ohand take --plain --plain", &["한 번만"]),
            (
                "ohand tap 1",
                &["점은 숫자 두 개로 씁니다.", "`ohand tap --help`"],
            ),
        ] {
            let told = told(line);
            for part in parts {
                assert!(told.contains(part), "{line}: {told}");
            }
            assert!(!told.contains("영어로"), "{line}: {told}");
        }
    }
}

#[test]
#[ignore]
fn perf_t4_suite_cli_parse_startup() {
    let mut times = vec![];
    for i in 0..110 {
        let start = std::time::Instant::now();
        let root = help::dress(Cli::command());
        let args = root
            .try_get_matches_from(std::hint::black_box(["ohand", "status"]))
            .unwrap();
        std::hint::black_box(Cli::from_arg_matches(&args).unwrap());
        if i >= 10 {
            times.push(start.elapsed());
        }
    }
    times.sort_unstable();
    println!("cli p50={:?} p95={:?}", times[49], times[94]);
}
