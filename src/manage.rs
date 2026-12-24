//! Commands for the owner of this computer. They work on the server's files, so
//! they need no running server and nothing on the network can use them.

use clap::Subcommand;
use orchardhand::{
    control::HiddenApp,
    phone::{Error, Result},
    serve::{
        journal,
        state::{PAIRING_CODE_LIFE, Rights, Store},
    },
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Subcommand)]
pub enum Manage {
    /// Show a code that lets one AI agent connect
    Connect,
    /// List the agents that are connected
    Connections,
    /// Disconnect one agent, or all of them
    #[command(group = clap::ArgGroup::new("which").required(true))]
    Disconnect {
        /// From `ohand connections`
        #[arg(group = "which")]
        id: Option<String>,
        #[arg(long, group = "which")]
        all: bool,
    },
    /// Stop everything agents are doing, until `ohand resume`
    Pause,
    /// Let agents continue after `ohand pause`
    Resume,
    /// Apps that agents can neither see nor use
    #[command(subcommand)]
    Protected(Protected),
    /// Allow inputs that rely on a screenshot alone, on an iPhone that does not
    /// say which app is in front. Protected apps cannot be blocked there
    TrustCaptures { setting: Setting },
    /// Show what agents did
    Activity {
        /// How many entries, the latest last
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum Setting {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum Protected {
    List,
    /// Protect an app, e.g. com.example.bank
    Add {
        bundle_id: String,
    },
    Remove {
        bundle_id: String,
    },
}

pub fn run(command: Manage) -> Result<()> {
    let store = Store::open_default()?;
    let now = store.now();
    match command {
        Manage::Connect => {
            let code = store.update(|s| s.new_code(now))?.map_err(|seconds| {
                Error::Invalid(format!(
                    "someone entered too many wrong codes. Try again in {} minutes",
                    seconds.div_ceil(60)
                ))
            })?;
            println!("{} {}", &code[..3], &code[3..]);
            println!(
                "Enter it on the page that the agent opened. It works once, for {} minutes.",
                PAIRING_CODE_LIFE / 60
            );
        }
        Manage::Connections => {
            let mut state = store.read()?;
            state.forget_expired(now);
            if state.paused {
                println!("Paused. `ohand resume` lets agents continue.");
            }
            if state.trust_captures {
                println!("{TRUSTING}");
            }
            for (id, connection) in &state.connections {
                println!(
                    "{id}  {}  {}  since {}",
                    rights(connection.rights),
                    connection.name,
                    date(connection.created)
                );
            }
            if state.connections.is_empty() {
                println!("No agent is connected.");
            }
        }
        Manage::Disconnect { id, .. } => {
            let gone = store.update(|s| match &id {
                Some(id) => usize::from(s.connections.remove(id).is_some()),
                None => std::mem::take(&mut s.connections).len(),
            })?;
            if gone == 0 && id.is_some() {
                return Err(Error::Invalid("there is no connection with this ID".into()));
            }
            println!("Disconnected: {gone}");
        }
        Manage::Pause => {
            store.update(|s| s.paused = true)?;
            println!("Paused. Agents can do nothing until `ohand resume`.");
        }
        Manage::Resume => {
            store.update(|s| s.paused = false)?;
            println!("Agents can continue.");
        }
        Manage::Protected(command) => protected(&store, command)?,
        Manage::TrustCaptures { setting } => {
            let on = setting == Setting::On;
            store.update(|s| s.trust_captures = on)?;
            journal::write(
                &store,
                "-",
                "owner",
                "trust_captures",
                if on { "on" } else { "off" },
            );
            if on {
                println!("{}", HiddenApp::WARNING);
                println!(
                    "Protected apps are not blocked there. Each input needs a new screenshot, so \
                     only agents that may see the screen can use this."
                );
                println!("`ohand trust-captures off` ends it.");
            } else {
                println!(
                    "While the iPhone does not say which app is in front, agents are blocked."
                );
            }
        }
        Manage::Activity { limit } => {
            if store.read()?.trust_captures {
                println!("{TRUSTING}");
            }
            let entries = journal::read(&store, limit)
                .map_err(|e| Error::Invalid(format!("cannot read the activity log: {e}")))?;
            for e in entries {
                println!(
                    "{}  {}  {}  {}  {}",
                    date(e.time),
                    e.connection,
                    e.app,
                    e.action,
                    e.result
                );
            }
        }
    }
    Ok(())
}

const TRUSTING: &str = "Inputs may rely on a screenshot alone while the iPhone does not say which app \
is in front. Protected apps are not blocked then. `ohand trust-captures off` ends it.";

/// For `ohand status`, which otherwise has nothing to do with the server.
pub fn notice() {
    let state = Store::default_dir()
        .ok()
        .filter(|dir| dir.join("state.json").exists())
        .and_then(|dir| Store::open(&dir).ok()?.read().ok());
    if state.is_some_and(|s| s.trust_captures) {
        println!("Agents: {TRUSTING}");
    }
}

fn protected(store: &Store, command: Protected) -> Result<()> {
    match command {
        Protected::List => {
            for id in store.read()?.protected {
                println!("{id}");
            }
        }
        Protected::Add { bundle_id } => {
            let valid = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_';
            if !bundle_id.contains('.') || !bundle_id.chars().all(valid) {
                return Err(Error::Invalid(
                    "give the app's bundle ID, e.g. com.example.bank".into(),
                ));
            }
            store.update(|s| s.protected.insert(bundle_id))?;
        }
        Protected::Remove { bundle_id } => {
            let removed = store.update(|s| {
                let before = s.protected.len();
                s.protected
                    .retain(|id| !id.eq_ignore_ascii_case(&bundle_id));
                before != s.protected.len()
            })?;
            if !removed {
                return Err(Error::Invalid("this app is not protected".into()));
            }
        }
    }
    Ok(())
}

fn rights(rights: Rights) -> &'static str {
    match (rights.read, rights.control) {
        (true, true) => "see+control",
        (true, false) => "see        ",
        _ => "control    ",
    }
}

fn date(seconds: u64) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
        .and_then(|t| t.format(&Rfc3339).ok())
        .unwrap_or_default()
}
