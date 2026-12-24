use std::{net::IpAddr, path::PathBuf, process::ExitCode};

use clap::{Args, Parser, Subcommand};
use orchardhand::{
    cli::{
        self,
        saved::{Address, write_private},
    },
    launch,
    native::{Native, REMOTE_PAIRING_PORT},
    phone::{Error, Phone, Result},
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
}

#[derive(Subcommand)]
enum Command {
    /// Check that the iPhone can be controlled
    Status,
    #[command(flatten)]
    Phone(cli::Command),
    /// Any other word is looked up in `ohand alias list`.
    #[command(external_subcommand)]
    Other(Vec<String>),
    /// Turn the screen off. Only you can unlock it again
    Lock,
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    // Windows gives the main thread 1 MiB of stack, which is too little here.
    std::thread::Builder::new()
        .stack_size(cli::STACK_SIZE)
        .spawn(|| start(cli))
        .map(|thread| thread.join().unwrap_or(ExitCode::FAILURE))
        .unwrap_or_else(|e| fail(&Error::Invalid(format!("cannot start: {e}"))))
}

fn start(Cli { target, command }: Cli) -> ExitCode {
    let command = match command {
        Command::Other(words) => match cli::aliased(&words) {
            Ok(command) => Command::Phone(command),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        },
        command => command,
    };
    match command {
        Command::Phone(command) if target.runner.is_none() || command.is_local() => {
            match target.address(&command) {
                Ok(address) => cli::run(command, address),
                Err(e) => fail(&e),
            }
        }
        command => match run(target, command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&e),
        },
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
            (Some(host), Some(file)) => Address::new(host, self.host_port, file).map(Some),
            (Some(_), None) => Err(no_pairing_file()),
            (None, _) => Ok(None),
        }
    }
}

/// Not left to clap, which does not see `--pairing-file` after the command when
/// the address comes from the environment.
fn no_pairing_file() -> Error {
    Error::Invalid("an address also needs --pairing-file".into())
}

#[tokio::main]
async fn run(target: Target, command: Command) -> Result<()> {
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
    if let Some(url) = &target.runner {
        return control(Runner::new(url)?, command).await;
    }
    let mut phone = match (target.host, &target.pairing_file) {
        (Some(host), Some(file)) => Native::over_network(host, target.host_port, file).await?,
        (Some(_), None) => return Err(no_pairing_file()),
        (None, _) => Native::over_usb().await?,
    };
    phone.prepare().await?;
    control(phone, command).await
}

async fn control(mut phone: impl Phone, command: Command) -> Result<()> {
    match command {
        Command::Status => println!("{}", phone.status().await?),
        Command::Phone(command) => cli::run_on(phone, command).await?,
        Command::Lock => phone.lock().await?,
        Command::Pair { .. } | Command::Start { .. } | Command::Other(_) => {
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
    write_private(&file, &pairing.to_bytes())
        .map_err(|e| Error::Invalid(format!("cannot write {}: {e}", file.display())))?;
    println!("Saved. Anyone with this file can control the iPhone, so keep it private.");
    Ok(())
}
