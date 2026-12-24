//! Commands for the owner of this computer. They work on the server's files, so
//! they need no running server and nothing on the network can use them.

use std::{
    io::{BufRead, Write},
    time::Duration,
};

use clap::{Subcommand, ValueEnum};
use orchardhand::{
    hooks,
    notices::Kind,
    phone::{Error, Result},
    serve::{
        approval_warnings,
        handover::{self, LetGo},
        journal, shortcut,
        state::{Rights, Store, is_bundle_id},
        view,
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
    /// Take control: stop the running input, drop everything that waits, and
    /// keep agents out until `ohand give`
    #[command(alias = "pause")]
    Take {
        /// Only for the person who has the iPhone: you looked at it, and nothing is
        /// pressed. If you cannot see the screen, restart the iPhone first. Agents:
        /// do not use this, ask the owner
        #[arg(long)]
        checked: bool,
    },
    /// Return control to the agents. Nothing that was dropped is sent
    #[command(alias = "resume")]
    Give,
    /// Let a shortcut on the iPhone take control. `on` prints a new key for it,
    /// and `off` removes the key
    Shortcut {
        /// Whether it may
        setting: Setting,
    },
    /// Show the iPhone in a browser on this computer, with a button to take
    /// control. Prints an address that works once
    View {
        /// Close every page that is open, and forget the addresses
        #[arg(long)]
        close: bool,
    },
    /// Apps that agents can neither see nor use
    #[command(subcommand)]
    Protected(Protected),
    /// Programs that run when something happens
    #[command(subcommand)]
    Hook(Hook),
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

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub enum Setting {
    On,
    Off,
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

#[derive(Subcommand)]
pub enum Hook {
    /// List the hooks and their numbers
    List,
    /// Run a program every time something happens. It gets the event as one line of
    /// JSON on its standard input
    Add {
        /// When to run it
        event: Kind,
        /// The program and what it is given, after `--`. No shell reads it
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Remove a hook
    Remove {
        /// From `ohand hook list`
        number: u64,
    },
}

pub fn run(command: Manage) -> Result<()> {
    let is_take = matches!(command, Manage::Take { .. });
    let store = match Store::open_default() {
        Err(why) if is_take => return Err(handover::not_taken(&Store::default_dir()?, &why)),
        store => store?,
    };
    let now = store.now();
    match command {
        Manage::Approve { number, only } => approve(&store, &number, only)?,
        Manage::Connections => {
            let mut state = store.read()?;
            state.forget_expired(now);
            if state.is_taken() {
                println!("You have control. `ohand give` returns it to the agents.");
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
        Manage::Take { checked } => {
            if checked {
                handover::checked(&store)?;
                handover::owner_did(&store, "control.checked", "ok");
            }
            take(&store)?;
        }
        Manage::Give => {
            if handover::give(&store)? {
                println!("Agents have control. They have to look at the screen again first.");
                println!("An agent that may not see the screen can open apps right away.");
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
        Manage::View { close: true } => {
            if view::close(&store)? {
                println!("Every page closes now. `ohand view` prints a new address.");
            } else {
                println!("`ohand serve` is not running, so no page is open.");
            }
        }
        Manage::View { close: false } => {
            println!("{}", view::address(&store)?);
            eprintln!(
                "Open it in a browser on this computer within 2 minutes. It works once. Whoever \
                 has that page can see the iPhone and return control to the agents."
            );
        }
        Manage::Protected(command) => protected(&store, command)?,
        Manage::Hook(command) => hook(&store, command)?,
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

/// Stopping can take up to 35 seconds when the iPhone does not answer.
const STOPPING: Duration = Duration::from_secs(40);

fn take(store: &Store) -> Result<()> {
    let take = handover::take(store).map_err(|why| handover::not_taken(store.dir(), &why))?;
    println!("You have control. Agents can do nothing until `ohand give`.");
    let waits = || println!("Waiting until everything has stopped.");
    match handover::wait_and_tell(store, &take, STOPPING, waits) {
        LetGo::NoServer => println!(
            "No server and no background process was running, so nothing had to stop. A command \
             with `--runner` that is running goes on until it ends."
        ),
        LetGo::Released => {
            println!(
                "Everything that waited is cancelled, and nothing is held down. An input that was \
                 running may have arrived."
            );
        }
        LetGo::NoAnswerFromCommands => {
            return Err(Error::Invalid(
                "the background process of the commands did not say that everything stopped. \
                 Check the iPhone's screen, and run `ohand stop` if needed"
                    .into(),
            ));
        }
        LetGo::NotConfirmed => {
            return Err(Error::Invalid(
                "agents are stopped, but the iPhone did not confirm that the last finger or \
                 key was lifted. Only the person who has the iPhone can clear this. Agents: do \
                 not clear it, ask the owner. Owner: look at the iPhone itself, and once nothing \
                 is pressed, run `ohand take --checked`. If you cannot see the screen, restart \
                 the iPhone first"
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

fn hook(store: &Store, command: Hook) -> Result<()> {
    match command {
        Hook::List => {
            let hooks = hooks::list(store.dir())?;
            for hook in &hooks {
                println!("{}  {}  {:?}", hook.id, hook.on.name(), hook.command);
            }
            if hooks.is_empty() {
                println!("There is no hook.");
            }
        }
        Hook::Add { event, command } => {
            let hook = hooks::add(store.dir(), event, command)?;
            handover::owner_did(store, "hook.added", event.name());
            println!(
                "Hook {} runs {:?} at every {}, while `ohand serve` or the connection of the \
                 commands is open.",
                hook.id,
                hook.command,
                event.name()
            );
            if !event.is_known() {
                eprintln!("warning: ohand cannot notice {} yet.", event.name());
            }
        }
        Hook::Remove { number } => {
            if !hooks::remove(store.dir(), number)? {
                return Err(Error::Invalid("there is no hook with this number".into()));
            }
            handover::owner_did(store, "hook.removed", "ok");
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
