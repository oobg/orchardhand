mod manage;

use std::{net::IpAddr, path::PathBuf, process::ExitCode, sync::Arc};

use clap::{Args, Parser, Subcommand};
use orchardhand::{
    STACK_SIZE,
    cli::{
        self, keeper,
        saved::{self, Address, write_new},
    },
    control::iphone::Tailscale,
    fake::Fake,
    launch,
    native::{Native, NativeAt, REMOTE_PAIRING_PORT},
    phone::{Error, Phone, Reach, Result},
    proxy::LocalProxy,
    runner::RunnerAt,
    serve::{self, state::Store},
    steps::Steps,
};

/// Give your AI agent a real iPhone.
#[derive(Parser)]
#[command(name = "ohand", version)]
struct Cli {
    #[command(flatten)]
    target: Target,
    #[command(subcommand)]
    command: Command,
}

/// Without any of these, the iPhone from `ohand use` is used, or else the one on
/// the USB cable.
#[derive(Args)]
struct Target {
    /// Use a WebDriverAgent runner at this address, e.g. http://<iphone>:8100
    #[arg(
        long,
        env = "OHAND_RUNNER",
        hide_env_values = true,
        global = true,
        conflicts_with = "host"
    )]
    runner: Option<String>,
    /// Reach the iPhone at this IP address instead of over the cable
    #[arg(long, env = "OHAND_HOST", hide_env_values = true, global = true)]
    host: Option<IpAddr>,
    /// Port the iPhone accepts paired computers on
    #[arg(long, global = true, default_value_t = REMOTE_PAIRING_PORT)]
    host_port: u16,
    /// Pairing file made by `ohand pair`
    #[arg(
        long,
        env = "OHAND_PAIRING_FILE",
        hide_env_values = true,
        global = true
    )]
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
    /// Check that the iPhone can be controlled
    Status {
        /// Show every step of connecting, with its port and time. Shows
        /// neither the iPhone's address nor keys
        #[arg(long, short)]
        verbose: bool,
    },
    #[command(flatten)]
    Phone(cli::Command),
    /// Turn the screen off. Only you can unlock it again
    Lock,
    /// Pair a new iPhone over Wi-Fi so --host works later. No cable needed
    Pair {
        /// Where to save the pairing. The file must not exist yet
        file: PathBuf,
        /// Pair over the USB cable instead
        #[arg(long)]
        cable: bool,
    },
    /// Start a runner that is already installed
    Start {
        bundle_id: String,
        /// iPhone address the runner listens on. It has NO authentication:
        /// anyone who can reach this address can control the iPhone
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
        #[arg(long, default_value_t = 8100)]
        port: u16,
    },
    #[command(flatten)]
    Manage(manage::Manage),
    /// Let AI agents on your tailnet control the iPhone over MCP. Each agent
    /// needs your approval, see `ohand approve`
    Serve {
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
        /// Serve HTTPS with this certificate (PEM), e.g. from `tailscale cert`.
        /// Needs --allow-host with the certificate's name. A real iPhone needs
        /// this or --insecure-http
        #[arg(long, value_name = "FILE", requires_all = ["tls_key", "allow_host"])]
        tls_cert: Option<PathBuf>,
        /// The certificate's key. Only your user may be able to read it
        #[arg(long, value_name = "FILE", requires = "tls_cert")]
        tls_key: Option<PathBuf>,
        /// Serve a real iPhone over plain HTTP. Agents cannot tell then whether
        /// they talk to this server or to another program on its address
        #[arg(long, conflicts_with = "tls_cert")]
        insecure_http: bool,
    },
}

const NEEDS_HTTPS: &str = "not started: a real iPhone needs HTTPS. Over plain HTTP, agents cannot \
tell whether they talk to this server or to another program on its address.

`tailscale cert` makes the certificate. It puts the name of this computer and of your tailnet in \
public logs, and they stay there. If the name should not be public, rename the computer in \
Tailscale first. Then run:

  tailscale cert <computer>.<tailnet>.ts.net
  ohand serve --allow-host <computer>.<tailnet>.ts.net \\
    --tls-cert <computer>.<tailnet>.ts.net.crt --tls-key <computer>.<tailnet>.ts.net.key

To accept the risk of plain HTTP instead, add --insecure-http";
const INSECURE: &str = "warning: this is plain HTTP. Another program that takes this address could \
get the agents' access to your iPhone.";

fn main() -> ExitCode {
    let cli = Cli::parse();
    // Windows gives the main thread 1 MiB of stack, which is too little here.
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(|| start(cli))
        .map(|thread| thread.join().unwrap_or(ExitCode::FAILURE))
        .unwrap_or_else(|e| fail(&Error::Invalid(format!("cannot start: {e}"))))
}

fn start(Cli { target, command }: Cli) -> ExitCode {
    let uses_no_proxy = match &command {
        Command::Pair { .. }
        | Command::Start { .. }
        | Command::Manage(_)
        | Command::Serve { fake: true, .. } => true,
        Command::Phone(command) => command.needs_no_iphone(),
        _ => false,
    };
    if uses_no_proxy && (target.proxy.is_some() || target.proxy_trusted) {
        return fail(&Error::Invalid(
            "this command does not use a proxy. Leave out --proxy and --proxy-trusted".into(),
        ));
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
        Command::Lock if target.names_none() => match target.saved() {
            Ok(Some(address)) => cli::run(cli::Command::lock(), Some(address)),
            Ok(None) => finish(run(target, Command::Lock)),
            Err(e) => fail(&e),
        },
        command => finish(run(target, command)),
    }
}

fn finish(result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e),
    }
}

fn fail(e: &Error) -> ExitCode {
    eprintln!("error: {e}");
    ExitCode::FAILURE
}

impl Target {
    /// The iPhone that the command line names.
    fn address(&self, command: &cli::Command) -> Result<Option<Address>> {
        let host = match command {
            cli::Command::Use { address } => Some(*address),
            _ => self.host,
        };
        match (host, &self.pairing_file) {
            (Some(host), Some(file)) => {
                let address = Address::new(host, self.host_port, file)?;
                Ok(Some(address.through(self.proxy()?)))
            }
            (Some(_), None) => Err(no_pairing_file()),
            // Without the proxy the iPhone would be reached directly.
            (None, _) if self.proxy()?.is_some() => self.saved(),
            (None, _) => Ok(None),
        }
    }

    fn names_none(&self) -> bool {
        self.host.is_none() && self.runner.is_none()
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
        Command::Pair { file, cable } => return pair(file, cable).await,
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
        Command::Manage(command) => return manage::run(command),
        Command::Serve {
            port,
            address,
            allow_host,
            fake,
            tls_cert,
            tls_key,
            insecure_http,
        } => {
            let options = |screen| {
                Ok(serve::Options {
                    port,
                    address,
                    names: allow_host,
                    tls: tls_cert.clone().zip(tls_key),
                    store: Store::open_default()?,
                    screen,
                })
            };
            if fake {
                let fake = Fake::default();
                return serve::run(options(Some(Arc::new(fake.clone())))?, || fake).await;
            }
            let proxy = target.proxy()?;
            let (Some(host), Some(pairing_file), None) =
                (target.host, target.pairing_file, target.runner)
            else {
                return Err(Error::Invalid(
                    "ohand serve reaches the iPhone over Tailscale only. Give --host and \
                     --pairing-file, or --fake to try it"
                        .into(),
                ));
            };
            if tls_cert.is_none() {
                if !insecure_http {
                    return Err(Error::Invalid(NEEDS_HTTPS.into()));
                }
                eprintln!("{INSECURE}");
            }
            let port = target.host_port;
            let phone = move || {
                println!(
                    "Connecting to the iPhone now. If its developer image is missing, it is restored."
                );
                let phone = Tailscale::new(host, pairing_file).port(port);
                match proxy {
                    Some(proxy) => phone.proxy(proxy),
                    None => phone,
                }
            };
            let options = options(None)?;
            // The commands and the server would both send inputs to the iPhone.
            let _claim = keeper::take_over(options.store.dir()).await?;
            return serve::run(options, phone).await;
        }
        _ => {}
    }
    if let Some(url) = &target.runner {
        if target.proxy()?.is_some() {
            return Err(no_host());
        }
        return control(RunnerAt(url.clone()).reach().await?, command).await;
    }
    if target.names_none()
        && let Command::Status { verbose } = command
        && let Some(address) = target.saved()?
    {
        return status_of_saved(address, verbose).await;
    }
    let phone = native_at(target)?;
    let verbose = matches!(command, Command::Status { verbose: true });
    control(reach(&phone, verbose).await?, command).await
}

async fn reach(phone: &NativeAt, verbose: bool) -> Result<Native> {
    let say = |line: &str| {
        if verbose {
            println!("{line}");
        }
    };
    phone.reach_in_steps(&Steps::new(&say)).await
}

/// Only one `ohand` may connect to the iPhone, so the background process answers
/// if it runs.
async fn status_of_saved(address: Address, verbose: bool) -> Result<()> {
    let dir = saved::folder()?;
    if let Some(found) = keeper::check(&dir, &address).await? {
        if verbose {
            println!(
                "The background process has a connection already. To see the steps of a new one, \
                 run `ohand stop` first."
            );
        }
        match (found.connected, found.error) {
            (true, None) => println!("ready (native)"),
            (true, Some(what)) => println!("connected, {what}"),
            (false, why) => {
                return Err(Error::Connect(
                    why.unwrap_or_else(|| "not connected".into()),
                ));
            }
        }
        return Ok(());
    }
    let _claim = keeper::claim(&dir)
        .map_err(|e| Error::Invalid(format!("cannot claim the iPhone: {e}")))?
        .ok_or_else(|| {
            Error::Invalid("another ohand uses the iPhone, for example `ohand serve`".into())
        })?;
    let phone = NativeAt::Network {
        host: address.host,
        port: address.port,
        pairing_file: address.pairing_file,
        proxy: address.proxy,
    };
    control(reach(&phone, verbose).await?, Command::Status { verbose }).await
}

fn native_at(target: Target) -> Result<NativeAt> {
    let proxy = target.proxy()?;
    match (target.host, target.pairing_file) {
        (Some(host), Some(pairing_file)) => Ok(NativeAt::Network {
            host,
            port: target.host_port,
            pairing_file,
            proxy,
        }),
        (Some(_), None) => Err(no_pairing_file()),
        (None, _) if proxy.is_some() => Err(no_host()),
        (None, _) => Ok(NativeAt::Cable),
    }
}

async fn control(mut phone: impl Phone, command: Command) -> Result<()> {
    match command {
        Command::Status { .. } => println!("{}", phone.status().await?),
        Command::Phone(command) => cli::run_on(phone, command).await?,
        Command::Lock => phone.lock().await?,
        Command::Pair { .. }
        | Command::Start { .. }
        | Command::Serve { .. }
        | Command::Manage(_) => unreachable!("handled in run"),
    }
    Ok(())
}

async fn pair(file: PathBuf, cable: bool) -> Result<()> {
    if file.exists() {
        return Err(Error::Invalid(format!("{} already exists", file.display())));
    }
    // Find out now, not after the iPhone has accepted the pairing.
    let folder = file.parent().filter(|f| !f.as_os_str().is_empty());
    if folder.is_some_and(|f| !f.is_dir()) || file.file_name().is_none() {
        return Err(Error::Invalid(format!("cannot save {}", file.display())));
    }
    let pairing = if cable {
        println!("Unlock the iPhone and allow the request if it shows one.");
        Native::over_usb().await?.pair("orchardhand").await?
    } else {
        orchardhand::pair::over_wifi(&|line| println!("{line}"))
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
