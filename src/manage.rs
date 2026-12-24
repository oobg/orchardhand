//! Commands for the owner of this computer. They work on the server's files, so
//! they need no running server and nothing on the network can use them.

use std::{
    io::{BufRead, Write},
    time::Duration,
};

use clap::{Subcommand, ValueEnum};
use orchardhand::{
    control::HiddenApp,
    phone::{Error, Result},
    serve::{
        approval_warnings,
        handover::{self, LetGo},
        journal, shortcut,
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
        #[arg(long, group = "which")]
        all: bool,
    },
    /// Take control: stop the running input, drop everything that waits, and
    /// keep agents out until `ohand give`
    Take,
    /// Return control to the agents. Nothing that was dropped is sent
    Give,
    /// Let a shortcut on the iPhone take control. `on` prints a new key for it,
    /// and `off` removes the key
    Shortcut { setting: Setting },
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

#[derive(Clone, Copy, ValueEnum)]
pub enum Only {
    See,
    Control,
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
        Manage::Approve { number, only } => approve(&store, &number, only)?,
        Manage::Connections => {
            let mut state = store.read()?;
            state.forget_expired(now);
            if state.is_taken() {
                println!("You have control. `ohand give` returns it to the agents.");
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
                None => s.disconnect_all(),
            })?;
            if gone == 0 && id.is_some() {
                return Err(Error::Invalid("there is no connection with this ID".into()));
            }
            println!("Disconnected: {gone}");
        }
        Manage::Take => take(&store)?,
        Manage::Give => {
            if handover::give(&store)? {
                println!("Agents have control. They have to look at the screen again first.");
            } else {
                println!("Agents already have control.");
            }
        }
        Manage::Shortcut { setting } => {
            if setting == Setting::On {
                let key = shortcut::turn_on(&store)?;
                handover::owner_did(&store, "shortcut", "on");
                println!("{key}");
                eprintln!(
                    "\nThis key can only take control. It is shown once, and any key from before \
                     no longer works.\nThe shortcut sends a POST to the address of `ohand serve`, \
                     with {} in place of /mcp, and the header\n  Authorization: Bearer <key>\n\
                     Do not share the shortcut, because the key is in it.",
                    shortcut::PATH
                );
            } else if shortcut::turn_off(&store)? {
                handover::owner_did(&store, "shortcut", "off");
                println!("The shortcut no longer works.");
            } else {
                println!("There was no key.");
            }
        }
        Manage::Protected(command) => protected(&store, command)?,
        Manage::TrustCaptures { setting } => {
            let on = setting == Setting::On;
            store.update(|s| s.trust_captures = on)?;
            handover::owner_did(&store, "trust_captures", if on { "on" } else { "off" });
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

/// Stopping can take the server up to 30 seconds when the iPhone does not answer.
const STOPPING: Duration = Duration::from_secs(35);

fn take(store: &Store) -> Result<()> {
    let take = handover::take(store)?;
    println!("You have control. Agents can do nothing until `ohand give`.");
    match handover::wait(store, take, STOPPING) {
        LetGo::NoServer => println!("`ohand serve` is not running, so nothing had to stop."),
        LetGo::Released => {
            println!(
                "Everything that waited is cancelled, and nothing is held down. An input that was \
                 running may have arrived."
            );
        }
        LetGo::OnlyCommands => {
            return Err(Error::Invalid(
                "`ohand serve` is not running, but the background process of the command line is. \
                 It is not known whether something still runs or is held down. Run `ohand stop` \
                 and check the iPhone's screen"
                    .into(),
            ));
        }
        LetGo::NotConfirmed => {
            return Err(Error::Invalid(
                "agents are stopped, but the iPhone did not confirm that the last finger or \
                 key was lifted. Check its screen"
                    .into(),
            ));
        }
        LetGo::NoAnswer => {
            return Err(Error::Invalid(
                "the server did not say that everything stopped. Check the iPhone's screen, and \
                 stop `ohand serve` if needed"
                    .into(),
            ));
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
                if bundle_id.eq_ignore_ascii_case(shortcut::APP) && shortcut::is_on(store) {
                    return Err(Error::Invalid(
                        "agents could change the shortcut that takes control. Turn it off first: \
                         ohand shortcut off"
                            .into(),
                    ));
                }
                let before = s.protected.len();
                s.protected
                    .retain(|id| !id.eq_ignore_ascii_case(&bundle_id));
                Ok(before != s.protected.len())
            })??;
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
