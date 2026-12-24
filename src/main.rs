mod manage;

use std::{net::IpAddr, path::PathBuf, process::ExitCode};

use clap::{Args, Parser, Subcommand};
use orchardhand::{
    STACK_SIZE,
    fake::Fake,
    launch,
    native::{Native, NativeAt, REMOTE_PAIRING_PORT},
    phone::{Error, Phone, Point, Reach, Result},
    proxy::LocalProxy,
    runner::RunnerAt,
    serve::{self, state::Store},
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

/// Without any of these, the iPhone on the USB cable is used.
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
    #[arg(
        long,
        env = "OHAND_HOST",
        hide_env_values = true,
        global = true,
        requires = "pairing_file"
    )]
    host: Option<IpAddr>,
    /// Port the iPhone accepts paired computers on
    #[arg(long, global = true, default_value_t = REMOTE_PAIRING_PORT)]
    host_port: u16,
    /// Pairing file made by `ohand pair`
    #[arg(long, env = "OHAND_PAIRING_FILE", global = true)]
    pairing_file: Option<PathBuf>,
    /// Reach the iPhone's Tailscale address through this proxy: 127.0.0.1:1055
    /// for SOCKS5, http://127.0.0.1:1055 for HTTP. For Tailscale in userspace
    /// mode. It has to run on this computer, and nothing connects without it
    /// when it fails
    #[arg(
        long,
        env = "OHAND_PROXY",
        value_name = "[http://]IP:PORT",
        global = true
    )]
    proxy: Option<String>,
    /// Also accept a --proxy with a private address of another computer. Whoever
    /// runs it sees when and how much is sent, and could pretend to be the
    /// iPhone. No environment variable can turn this on
    #[arg(long, global = true)]
    proxy_trusted: bool,
}

impl Target {
    /// What it needs is not left to clap, which does not see options before the
    /// command when the proxy comes from the environment.
    fn proxy(&self) -> Result<Option<LocalProxy>> {
        if self.proxy_trusted && self.proxy.is_none() {
            return Err(Error::Invalid("--proxy-trusted also needs --proxy".into()));
        }
        let read = |text: &String| {
            if self.proxy_trusted {
                LocalProxy::trusted(text)
            } else {
                text.parse().map_err(Error::Invalid)
            }
        };
        self.proxy.as_ref().map(read).transpose()
    }
}

#[derive(Subcommand)]
enum Command {
    /// Check that the iPhone can be controlled
    Status,
    /// Print what is on screen, or save it as a PNG
    Screen {
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
    },
    /// Tap a point, given as fractions of the screen (0.5 0.5 is the center)
    Tap { x: f64, y: f64 },
    /// Bring an app to the front, e.g. com.apple.calculator
    Open { bundle_id: String },
    /// Turn the screen off. Only you can unlock it again
    Lock,
    /// Put text into the focused field. Without a runner this pastes, which
    /// replaces the iPhone's clipboard
    Type { text: String },
    /// Pair over the cable so --host works later
    Pair { file: PathBuf },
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
    let result = std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(|| tokio::runtime::Runtime::new()?.block_on(async { Ok(run(cli).await) }))
        .and_then(|thread| {
            thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
        .unwrap_or_else(|e: std::io::Error| Err(Error::Invalid(format!("cannot start: {e}"))));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(Cli { target, command }: Cli) -> Result<()> {
    match command {
        Command::Pair { file } => return pair(file).await,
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
            if !fake && tls_cert.is_none() {
                if !insecure_http {
                    return Err(Error::Invalid(NEEDS_HTTPS.into()));
                }
                eprintln!("{INSECURE}");
            }
            let options = serve::Options {
                port,
                address,
                names: allow_host,
                tls: tls_cert.zip(tls_key),
                store: Store::open_default()?,
            };
            return match (fake, target.runner.clone()) {
                (true, _) => serve::run(options, Fake::default()).await,
                (_, Some(_)) if target.proxy.is_some() => Err(no_host()),
                (_, Some(url)) => serve::run(options, RunnerAt(url)).await,
                _ => {
                    let phone = native_at(target)?;
                    serve::run(options, phone).await
                }
            };
        }
        _ => {}
    }
    if let Some(url) = target.runner {
        if target.proxy.is_some() {
            return Err(no_host());
        }
        return control(RunnerAt(url).reach().await?, command).await;
    }
    let phone = native_at(target)?;
    control(phone.reach().await?, command).await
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
        _ if proxy.is_some() => Err(no_host()),
        _ => Ok(NativeAt::Cable),
    }
}

/// A proxy must never be left out without a word.
fn no_host() -> Error {
    Error::Invalid("a proxy also needs --host, and does not work with --runner".into())
}

async fn control(mut phone: impl Phone, command: Command) -> Result<()> {
    match command {
        Command::Status => println!("{}", phone.status().await?),
        Command::Screen { image: None } => {
            for node in phone.read().await? {
                println!("{node}");
            }
        }
        Command::Screen { image: Some(file) } => {
            let png = phone.screenshot().await?;
            write_private(&file, &png)?;
        }
        Command::Tap { x, y } => phone.tap(Point::new(x, y)?).await?,
        Command::Open { bundle_id } => phone.open(&bundle_id).await?,
        Command::Lock => phone.lock().await?,
        Command::Type { text } => phone.type_text(&text).await?,
        Command::Pair { .. }
        | Command::Start { .. }
        | Command::Serve { .. }
        | Command::Manage(_) => {
            unreachable!("handled in run")
        }
    }
    Ok(())
}

async fn pair(file: PathBuf) -> Result<()> {
    if file.exists() {
        return Err(Error::Invalid(format!("{} already exists", file.display())));
    }
    println!("Unlock the iPhone and allow the request if it shows one.");
    let pairing = Native::over_usb().await?.pair("orchardhand").await?;
    write_private(&file, &pairing.to_bytes())?;
    println!("Saved. Anyone with this file can control the iPhone, so keep it private.");
    Ok(())
}

/// Screenshots and pairing files are only for the current user.
fn write_private(file: &PathBuf, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(file)
        .and_then(|mut f| f.write_all(data))
        .map_err(|e| Error::Invalid(format!("cannot write {}: {e}", file.display())))
}
