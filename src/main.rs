mod manage;

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Args, Parser, Subcommand};
use orchardhand::{
    STACK_SIZE,
    control::iphone::Tailscale,
    fake::Fake,
    launch,
    native::{Native, NativeAt, REMOTE_PAIRING_PORT},
    phone::{Error, Phone, Point, Reach, Result},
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
    /// when it fails [env: OHAND_PROXY]
    // Not read by clap, which could not tell `--proxy-trusted` where it is from.
    #[arg(long, value_name = "[http://]IP:PORT", global = true)]
    proxy: Option<String>,
    /// Also accept a private address of another computer in --proxy, but not in
    /// OHAND_PROXY. Whoever runs the proxy sees when and how much is sent, and
    /// could pretend to be the iPhone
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
    let needs_none = matches!(
        command,
        Command::Pair { .. }
            | Command::Start { .. }
            | Command::Manage(_)
            | Command::Serve { fake: true, .. }
    );
    if needs_none && (target.proxy.is_some() || target.proxy_trusted) {
        return Err(Error::Invalid(
            "this command does not use a proxy. Leave out --proxy and --proxy-trusted".into(),
        ));
    }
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
            let options = || {
                Ok(serve::Options {
                    port,
                    address,
                    names: allow_host,
                    tls: tls_cert.clone().zip(tls_key),
                    store: Store::open_default()?,
                })
            };
            if fake {
                return serve::run(options()?, Fake::default).await;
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
            return serve::run(options()?, phone).await;
        }
        _ => {}
    }
    if let Some(url) = &target.runner {
        if target.proxy()?.is_some() {
            return Err(no_host());
        }
        return control(RunnerAt(url.clone()).reach().await?, command).await;
    }
    let phone = native_at(target)?;
    let phone = if matches!(command, Command::Status { verbose: true }) {
        phone
            .reach_in_steps(&Steps::new(&|line| println!("{line}")))
            .await?
    } else {
        phone.reach().await?
    };
    control(phone, command).await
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
        Command::Status { .. } => println!("{}", phone.status().await?),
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
    write(
        std::fs::OpenOptions::new().create_new(true),
        &file,
        &pairing.to_bytes(),
    )
    .inspect_err(|_| {
        eprintln!("The iPhone now lists a pairing that this computer lost. Remove it there.");
    })?;
    println!("Saved. Anyone with this file can control the iPhone, so keep it private.");
    Ok(())
}

fn write_private(file: &Path, data: &[u8]) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    write(options.create(true).truncate(true), file, data)
}

/// Screenshots and pairing files are only for the current user.
fn write(options: &mut std::fs::OpenOptions, file: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
        .write(true)
        .open(file)
        .and_then(|mut f| f.write_all(data))
        .map_err(|e| Error::Invalid(format!("cannot write {}: {e}", file.display())))
}
