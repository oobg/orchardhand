use std::{net::IpAddr, path::PathBuf, process::ExitCode};

use clap::{Args, Parser, Subcommand};
use orchardhand::{
    launch,
    native::Native,
    phone::{Error, Phone, Point, Result},
    runner::Runner,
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
    /// Pairing file made by `ohand pair`
    #[arg(long, env = "OHAND_PAIRING_FILE", global = true)]
    pairing_file: Option<PathBuf>,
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
    /// Type into the focused field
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
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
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
        _ => {}
    }
    match target {
        Target {
            runner: Some(url), ..
        } => control(Runner::new(&url)?, command).await,
        Target {
            host: Some(host),
            pairing_file: Some(file),
            ..
        } => control(Native::over_network(host, &file).await?, command).await,
        _ => control(Native::over_usb().await?, command).await,
    }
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
        Command::Type { text } => phone.type_text(&text).await?,
        Command::Pair { .. } | Command::Start { .. } => unreachable!("handled in run"),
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
