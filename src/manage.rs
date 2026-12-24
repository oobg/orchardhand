//! Commands for the owner of this computer. They work on the server's files, so
//! they need no running server and nothing on the network can use them.

use std::io::{BufRead, Write};

use clap::{Subcommand, ValueEnum};
use orchardhand::{
    phone::{Error, Result},
    serve::{
        approval_warnings, journal,
        state::{Rights, Store, is_bundle_id},
    },
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Subcommand)]
pub enum Manage {
    /// Allow or refuse the AI agent whose page shows this number
    Approve {
        /// The 6 digits on the page
        number: String,
        /// Give only one of the permissions that it asks for
        #[arg(long, value_name = "PERMISSION")]
        only: Option<Only>,
    },
    /// List the agents that are connected
    Connections,
    /// Disconnect one agent, or all of them
    #[command(group = clap::ArgGroup::new("which").required(true))]
    Disconnect {
        /// From `ohand connections`
        #[arg(group = "which")]
        id: Option<String>,
        /// All agents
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
    /// Show what agents did
    Activity {
        /// How many entries, the latest last
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Only {
    See,
    Control,
}

#[derive(Subcommand)]
pub enum Protected {
    /// List the protected apps
    List,
    /// Protect an app, e.g. com.example.bank
    Add {
        /// From `ohand apps`
        bundle_id: String,
    },
    /// Let agents use an app again
    Remove {
        /// From `ohand protected list`
        bundle_id: String,
    },
}

pub fn run(command: Manage) -> Result<()> {
    let store = Store::open_default()?;
    let now = store.now();
    match command {
        Manage::Approve { number, only } => approve(&store, &number, only)?,
        Manage::Connections => {
            let mut state = store.read()?;
            state.forget_expired(now);
            if state.is_paused() {
                println!("Paused. `ohand resume` lets agents continue.");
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
                None => s.disconnect_all(),
            })?;
            if gone == 0 && id.is_some() {
                return Err(Error::Invalid("there is no connection with this ID".into()));
            }
            println!("Disconnected: {gone}");
        }
        Manage::Pause => {
            store.update(|s| s.pause())?;
            println!("Paused. Agents can do nothing until `ohand resume`.");
            println!(
                "A running input stops now. If the iPhone does not confirm that the finger or key \
                 was lifted, `ohand activity` shows \"may still be pressed\"."
            );
        }
        Manage::Resume => {
            store.update(|s| s.resume())?;
            println!("Agents can continue.");
        }
        Manage::Protected(command) => protected(&store, command)?,
        Manage::Activity { limit } => {
            let entries = journal::read(&store, limit)
                .map_err(|e| Error::Invalid(format!("cannot read the activity log: {e}")))?;
            for e in entries {
                let times = match e.times {
                    1 => String::new(),
                    times => format!("  {times} times"),
                };
                println!(
                    "{}  {}  {}  {}  {}{times}",
                    date(e.time / 1_000_000),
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

fn approve(store: &Store, number: &str, only: Option<Only>) -> Result<()> {
    let gone = || {
        Error::Invalid("no page waits with this number. It may have expired. Connect again".into())
    };
    let state = store.read()?;
    let asking = state.asking(store.now(), number).ok_or_else(gone)?;
    if asking.given.is_some() {
        return Err(Error::Invalid("this number was answered already".into()));
    }
    let chosen = match only {
        None => Rights::ALL,
        Some(Only::See) => Rights {
            read: true,
            control: false,
        },
        Some(Only::Control) => Rights {
            read: false,
            control: true,
        },
    };
    let rights = chosen.and(asking.rights);
    if rights == Rights::default() {
        return Err(Error::Invalid("the app did not ask for this".into()));
    }
    println!("App:         {}", asking.name);
    println!("App ID:      {}", asking.client_id);
    println!("Returns to:  {}", asking.returns_to);
    println!("Opened on:   {}", asking.device);
    println!("It may:      {rights}");
    println!();
    for warning in approval_warnings(asking) {
        println!("! {warning}");
    }
    println!("! Allow it only if you opened this page yourself, on the device above.");
    print!("\nAllow this app to use your iPhone? [y/N] ");
    let mut answer = String::new();
    std::io::stdout()
        .flush()
        .and_then(|()| std::io::stdin().lock().read_line(&mut answer))
        .map_err(|e| Error::Invalid(format!("cannot ask: {e}")))?;
    let yes = matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    let given = if yes { rights } else { Rights::default() };
    if !store.update(|s| s.answer(store.now(), number, asking, given))? {
        return Err(gone());
    }
    println!("{}", if yes { "Allowed." } else { "Refused." });
    Ok(())
}

fn protected(store: &Store, command: Protected) -> Result<()> {
    match command {
        Protected::List => {
            for id in store.read()?.protected {
                println!("{id}");
            }
        }
        Protected::Add { bundle_id } => {
            if !is_bundle_id(&bundle_id) {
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
