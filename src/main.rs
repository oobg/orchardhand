mod manage;

use std::{net::IpAddr, path::PathBuf, process::ExitCode};

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use orchardhand::{
    STACK_SIZE,
    cli::{
        self, help, keeper,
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
};

/// Give your AI agent a real iPhone.
#[derive(Parser)]
#[command(name = "ohand", version, disable_help_subcommand = true)]
struct Cli {
    #[command(flatten)]
    target: Target,
    /// Without one, the help is shown.
    #[command(subcommand)]
    command: Option<Command>,
}

/// Without any of these, the iPhone on the USB cable is used.
#[derive(Args)]
#[command(next_help_heading = "Another iPhone than the saved one")]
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
    /// Reach the iPhone's Tailscale address through this SOCKS5 proxy, e.g.
    /// 127.0.0.1:1055. For Tailscale in userspace mode. It has to run on this
    /// computer, and nothing connects without it when it fails
    #[arg(
        long,
        env = "OHAND_PROXY",
        value_name = "IP:PORT",
        global = true,
        conflicts_with = "runner"
    )]
    proxy: Option<LocalProxy>,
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
        /// A command, or `agent` for everything on one page, or `results`
        topic: Vec<String>,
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
    let root = help::dress(Cli::command());
    let cli = Cli::from_arg_matches(&root.clone().get_matches()).unwrap_or_else(|e| e.exit());
    // Windows gives the main thread 1 MiB of stack, which is too little here.
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || start(cli, &root))
        .map(|thread| thread.join().unwrap_or(ExitCode::FAILURE))
        .unwrap_or_else(|e| fail(&Error::Invalid(format!("cannot start: {e}"))))
}

fn start(Cli { target, command }: Cli, root: &clap::Command) -> ExitCode {
    let command = command.unwrap_or(Command::Help {
        topic: Vec::new(),
        json: false,
    });
    let command = match command {
        Command::Help { topic, json } => {
            return match show_help(root, &topic, json) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(2)
                }
            };
        }
        Command::Other(words) => match cli::aliased(&words, root) {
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
                Ok(Some(address.through(self.proxy)))
            }
            (Some(_), None) => Err(no_pairing_file()),
            // Without the proxy the iPhone would be reached directly.
            (None, _) if self.proxy.is_some() => {
                let saved = Address::load(&saved::folder()?)?;
                Ok(saved.map(|address| address.through(self.proxy)))
            }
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
            let (port, proxy) = (target.host_port, target.proxy);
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
            let options = options()?;
            // The commands and the server would both send inputs to the iPhone.
            let _claim = keeper::take_over(options.store.dir()).await?;
            return serve::run(options, phone).await;
        }
        _ => {}
    }
    if let Some(url) = target.runner {
        return control(RunnerAt(url).reach().await?, command).await;
    }
    let phone = native_at(target)?;
    control(phone.reach().await?, command).await
}

fn native_at(target: Target) -> Result<NativeAt> {
    match (target.host, target.pairing_file) {
        (Some(host), Some(pairing_file)) => Ok(NativeAt::Network {
            host,
            port: target.host_port,
            pairing_file,
            proxy: target.proxy,
        }),
        (Some(_), None) => Err(no_pairing_file()),
        (None, _) if target.proxy.is_some() => {
            Err(Error::Invalid("--proxy also needs --host".into()))
        }
        (None, _) => Ok(NativeAt::Cable),
    }
}

async fn control(mut phone: impl Phone, command: Command) -> Result<()> {
    match command {
        Command::Status => println!("{}", phone.status().await?),
        Command::Phone(command) => cli::run_on(phone, command).await?,
        Command::Lock => phone.lock().await?,
        Command::Pair { .. }
        | Command::Start { .. }
        | Command::Serve { .. }
        | Command::Manage(_)
        | Command::Help { .. }
        | Command::Other(_) => unreachable!("handled in run"),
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

#[cfg(test)]
mod tests {
    use super::*;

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
            for field in more
                .fields
                .iter()
                .filter(|_| !["devices", "events"].contains(&more.command))
            {
                assert!(
                    help::FIELDS.iter().any(|(name, ..)| name == field),
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn every_example_is_a_command_that_exists() {
        let dir = std::env::temp_dir().join("ohand-no-such-folder");
        let (root, mut found) = (root(), 0);
        for topic in ["", "agent", "results", "alias", "preset", "labs", "run"] {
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
    fn a_mistyped_command_names_the_nearest_one() {
        let near = |word| help::unknown(&root(), word).to_string();
        for (word, wanted) in [
            ("tpa", "tap"),
            ("opne", "open"),
            ("screens", "screen"),
            ("alais", "alias"),
        ] {
            assert!(near(word).contains(&format!("`ohand {wanted}`?")), "{word}");
        }
        assert!(!near("photograph").contains("Did you mean"));
    }
}
