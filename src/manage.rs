//! Commands for the owner of this computer. They work on the server's files, so
//! they need no running server and nothing on the network can use them.

use std::{
    collections::BTreeMap,
    fs,
    io::{IsTerminal, Write},
    path::PathBuf,
    time::Duration,
};

use clap::{Subcommand, ValueEnum};
use orchardhand::{
    app_link::{self, Allowed},
    cli::{
        own, saved,
        setup::words::{Language, Line, Words},
        terminal::Terminal,
        way::{self, Device},
        why,
    },
    hooks,
    notices::Kind,
    phone::{Error, Result},
    plain,
    serve::{
        approval_warnings, certificate,
        handover::{self, LetGo},
        invite::{self, Trust},
        journal, numbers, shortcut,
        state::{Asking, Connection, Rights, SETTINGS, Store, is_bundle_id},
        view, voice, welcome,
    },
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

mod heard;

#[derive(Subcommand)]
pub enum Manage {
    /// At a terminal, allow or refuse the AI agent whose page shows this number
    Approve {
        /// The 6 digits on the page
        number: String,
        /// Give only one of the permissions that it asks for
        #[arg(long, value_name = "PERMISSION")]
        only: Option<Only>,
    },
    /// Let one agent in. Opens a page on the iPhone that makes the text to give to it,
    /// or copies that text here. Without a terminal, it prints the text
    Invite {
        /// What to call the agent in `ohand connections` and the activity log
        #[arg(long, default_value = "Invited agent")]
        name: String,
        /// Give only one of the permissions
        #[arg(long, value_name = "PERMISSION")]
        only: Option<Only>,
        /// Only print the text: the address, the certificate and an invitation that
        /// works once, within 10 minutes. Agents go on meanwhile
        #[arg(long)]
        text: bool,
    },
    /// Show the address and the certificate that `ohand serve` made
    Certificate {
        #[command(subcommand)]
        command: Option<Certificate>,
    },
    /// List the agents that are connected
    Connections,
    /// Disconnect one agent, or all of them
    #[command(group = clap::ArgGroup::new("which").required(true))]
    Disconnect {
        /// Its number or ID from `ohand connections`
        #[arg(group = "which", value_name = "NUMBER")]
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
    /// Confirm at a terminal to return control to the agents. Nothing that was dropped is sent
    #[command(alias = "resume")]
    Give,
    /// Let a shortcut on the iPhone take control. `on` prints a new key for it,
    /// and `off` removes the key
    Shortcut {
        /// Whether it may
        setting: Setting,
    },
    /// Ask from the iPhone by voice, with a shortcut
    #[command(subcommand)]
    Ask(Ask),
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
    /// Links that agents may have an app open, such as notes-example://open
    #[command(subcommand)]
    Links(Links),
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
pub enum Ask {
    /// Make an address for the shortcut. It has a new key in it, and any address from
    /// before no longer works
    On {
        /// Put the address on the clipboard instead of showing it
        #[arg(long)]
        copy: bool,
        /// After `ohand take`, open a page in Safari to copy the address on the iPhone
        #[arg(long, conflicts_with = "copy")]
        iphone: bool,
    },
    /// Remove the key, so that the shortcut no longer works
    Off,
    /// Let this agent get what you ask for, when no preset has that name
    Allow {
        /// Its number or ID from `ohand connections`
        #[arg(value_name = "NUMBER")]
        id: String,
    },
    /// Take that back
    Deny {
        /// Its number or ID from `ohand connections`
        #[arg(value_name = "NUMBER")]
        id: String,
    },
}

#[derive(Subcommand)]
pub enum Certificate {
    /// Save it to a new file, for an agent that you do not invite. It is not a secret
    Save {
        /// Where to save it. The file must not exist yet
        file: PathBuf,
    },
    /// Make a new one with a new key and disconnect every agent. Do this when
    /// someone may have copied the key
    Replace {
        /// Make it good for this name too, as `ohand serve --allow-host` needs it.
        /// Names that end in ts.net need nothing. Without this, the names stay
        #[arg(long, value_name = "NAME")]
        allow_host: Vec<String>,
    },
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
    /// Confirm at a terminal to let agents open Settings and read part of it. Before changing anything there yourself, run `ohand take`
    Guide {
        /// Only com.apple.Preferences
        bundle_id: String,
    },
    /// Confirm at a terminal to let agents use an app again
    Remove {
        /// From `ohand protected list`
        bundle_id: String,
    },
}

#[derive(Subcommand)]
pub enum Links {
    /// List the links that you allow, by app and scheme
    List,
    /// Let agents open links of one kind in one app
    Allow {
        /// The app's bundle ID, from `ohand apps`
        bundle_id: String,
        /// What is before the colon in the link
        scheme: String,
    },
    /// No longer allow them
    Remove {
        /// From `ohand links list`
        bundle_id: String,
        /// From `ohand links list`
        scheme: String,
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

pub async fn run(command: Manage) -> Result<()> {
    if let Manage::Take { checked } = command {
        return take(checked);
    }
    if let Manage::Give = command {
        return give().await;
    }
    let store = Store::open_default()?;
    let now = store.now();
    match command {
        Manage::Approve { number, only } => approve(&store, &number, only).await?,
        Manage::Invite { name, only, text } => {
            let name = plain(&name)?;
            if text || !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
                return invite(&store, name, only);
            }
            let invite = welcome::Invite {
                name: name.into(),
                rights: chosen(only),
                starts: false,
            };
            if !welcome::let_in_until_stopped(&store, invite).await? {
                return Err(why::NOT_LET_IN.error(&[]));
            }
        }
        Manage::Certificate { command } => certificate(&store, command)?,
        Manage::Connections => {
            let mut state = store.read()?;
            state.forget_expired(now);
            let terminal = Terminal::of_a_command();
            if state.is_taken() {
                terminal.say(&Line::KeptOut.into());
            }
            let elsewhere = state.elsewhere.values().flatten();
            let all = state.connections.iter().map(|c| (c, false));
            let mut all: Vec<_> = all.chain(elsewhere.map(|c| (c, true))).collect();
            let numbers = numbers::all(&store).unwrap_or_else(|e| {
                eprintln!("warning: {e}");
                BTreeMap::new()
            });
            all.sort_by_key(|((id, _), _)| numbers.get(*id));
            let from: Vec<_> = all.iter().filter_map(|((_, c), _)| c.device).collect();
            let mut from = way::devices(&from).await.into_iter();
            let asked = voice::allowed(&store);
            for ((id, connection), is_elsewhere) in &all {
                let device = connection.device.and_then(|_| from.next());
                if std::io::stdout().is_terminal() {
                    let about = About {
                        id,
                        number: numbers.get(*id).copied(),
                        connection,
                        device: device.as_ref(),
                        is_elsewhere: *is_elsewhere,
                        is_asked: asked.contains(id),
                        age: Duration::from_secs(now.saturating_sub(connection.created)),
                    };
                    let words = Words::of(Line::OneAgent, |language| about.told_in(language));
                    terminal.say(&words);
                    continue;
                }
                let gap = plain::gap();
                let from = device.map_or(String::new(), |device| format!("{gap}from {device}"));
                let invited = connection
                    .invitation
                    .as_ref()
                    .map_or(String::new(), |_| format!("{gap}invited"));
                let hears = asked.contains(id).then(|| format!("{gap}asked by voice"));
                let hears = hears.unwrap_or_default();
                let of = is_elsewhere.then(|| format!("{gap}other iPhone"));
                let of = of.unwrap_or_default();
                let number = numbers.get(*id);
                let number = number.map_or(String::new(), |number| format!("{gap}number {number}"));
                println!(
                    "{id}{gap}{}{gap}{}{gap}since {}{from}{invited}{hears}{of}{number}",
                    rights(connection.rights),
                    connection.name,
                    date(connection.created)
                );
            }
            if state.connections.is_empty() {
                terminal.say(&Line::NoAgent.into());
            }
            if !all.is_empty() && std::io::stdout().is_terminal() {
                terminal.say(&Line::ToDisconnect.into());
            }
        }
        Manage::Disconnect { id, .. } => {
            let terminal = Terminal::of_a_command();
            let gone = match id {
                Some(which) => usize::from(disconnect(&store, &which, &terminal)?),
                None => store.update(|s| s.disconnect_all())?,
            };
            if std::io::stdout().is_terminal() {
                terminal.say(&Words::with(Line::AgentsGone, gone.to_string()));
            } else {
                println!("Disconnected: {gone}");
            }
        }
        Manage::Take { checked } => take(checked)?,
        Manage::Give => give().await?,
        Manage::Shortcut { setting } => {
            if setting == Setting::On {
                let key = shortcut::turn_on(&store)?;
                handover::owner_did(&store, "shortcut", "on");
                eprintln!("{}", heard::shortcut_key(language()));
                println!("{key}");
                let place = match invite::look(&store).map(|serving| serving.shortcut) {
                    Ok(Ok(address)) => Ok(address),
                    Ok(Err(why)) => Err(heard::Why::Closed(shortcut::closed(&why))),
                    Err(why) => Err(heard::Why::NoServer(why)),
                };
                let place = place.as_ref().map(|address| &**address);
                eprintln!("{}", heard::shortcut(place, language()));
            } else if shortcut::turn_off(&store)? {
                handover::owner_did(&store, "shortcut", "off");
                println!("{}", heard::shortcut_off(true, language()));
            } else {
                println!("{}", heard::shortcut_off(false, language()));
            }
        }
        Manage::Ask(command) => ask(&store, command).await?,
        Manage::View { close: true } => {
            let had_server = view::close(&store)?;
            println!("{}", heard::view_closed(had_server, language()));
        }
        Manage::View { close: false } => {
            let address = view::address(&store)?;
            eprintln!("{}", heard::view(language()));
            println!("{address}");
        }
        Manage::Protected(command) => protected(&store, command).await?,
        Manage::Links(command) => links(store.dir(), command).await?,
        Manage::Hook(command) => hook(&store, command)?,
        Manage::Activity { limit } => {
            let entries = journal::read(&store, limit)
                .map_err(|e| why::NO_ACTIVITY.error(&[&e.to_string()]))?;
            let gap = plain::gap();
            for e in entries {
                let times = match e.times {
                    1 => String::new(),
                    times => format!("{gap}{times} times"),
                };
                println!(
                    "{}{gap}{}{gap}{}{gap}{}{gap}{}{times}",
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

fn owner() -> Result<own::Person> {
    own::person().ok_or_else(|| why::OWNER_AT_TERMINAL.error(&[]))
}

async fn confirm(question: impl FnOnce(Language) -> String) -> Result<()> {
    let person = owner()?;
    if !own::agrees(&person, question(person.language())).await {
        return Err(why::NOT_AGREED.error(&[]));
    }
    Ok(())
}

async fn give() -> Result<()> {
    let (store, returns) = handover::returning(&Store::default_dir()?)?;
    confirm(heard::give).await?;
    let terminal = Terminal::of_a_command();
    if returns.give(&store)? {
        terminal.say(&Line::GaveIt.into());
    } else {
        terminal.say(&Line::GaveBefore.into());
    }
    Ok(())
}

/// Stopping can take up to 35 seconds when the iPhone does not answer.
const STOPPING: Duration = Duration::from_secs(40);

fn take(checked: bool) -> Result<()> {
    let dir = Store::default_dir()?;
    if checked {
        handover::checked(&dir)?;
    }
    let (store, take) = handover::take_in(&dir)?;
    let store = &store;
    let terminal = Terminal::of_a_command();
    terminal.say(&Line::TookIt.into());
    if let Some(why) = &take.trouble {
        eprintln!("{}", terminal.text(&Words::because(Line::GiveNeeds, why)));
    }
    if checked {
        handover::owner_did(store, "control.checked", "ok");
    }
    let waits = || terminal.say(&Line::WaitsForStop.into());
    let trouble = match handover::wait_and_tell(store, &take, STOPPING, waits) {
        LetGo::NoServer => {
            terminal.say(&Line::NothingRan.into());
            terminal.say(&Line::ToGiveBack.into());
            return Ok(());
        }
        LetGo::Released => {
            terminal.say(&Line::AllStopped.into());
            terminal.say(&Line::ToGiveBack.into());
            return Ok(());
        }
        LetGo::NoAnswerFromCommands => Line::CommandsSilent,
        LetGo::NotConfirmed => Line::NotLifted,
        LetGo::Unknown => Line::StopUnknown,
        LetGo::NoAnswer => Line::ServerSilent,
    };
    // What is wrong comes last, so that nobody misses it.
    terminal.say(&Line::ToGiveBack.into());
    Err(Error::Invalid(terminal.text(&trouble.into())))
}

/// Of the owner, or English for an agent or a script.
fn language() -> Language {
    Terminal::of_a_command().language()
}

fn chosen(only: Option<Only>) -> Rights {
    Rights {
        read: !matches!(only, Some(Only::Control)),
        control: !matches!(only, Some(Only::See)),
    }
}

fn plain(name: &str) -> Result<&str> {
    let is_plain = !name.trim().is_empty()
        && name.chars().count() <= 60
        && !name.chars().any(|c| c.is_control());
    if !is_plain {
        return Err(why::BAD_NAME.error(&[]));
    }
    Ok(name.trim())
}

/// The text goes to standard output, and what the owner should know next to it.
fn invite(store: &Store, name: &str, only: Option<Only>) -> Result<()> {
    let rights = chosen(only);
    let message = invite::invite(store, name, rights)?;
    eprintln!("{}", heard::invited(rights, language()));
    print!("{}", message.text);
    eprintln!("{}", heard::after_the_invitation(name, language()));
    if message.trust == Trust::Nothing {
        eprintln!("{}", heard::plain_http(language()));
    }
    Ok(())
}

fn certificate(store: &Store, command: Option<Certificate>) -> Result<()> {
    if let Some(Certificate::Replace { allow_host }) = command {
        let gone = certificate::replace(store, allow_host)?;
        handover::owner_did(store, "certificate", "replaced");
        println!("{}", heard::certificate_replaced(gone, language()));
        return Ok(());
    }
    let public = certificate::public(store)?;
    if let Some(Certificate::Save { file }) = command {
        fs::File::create_new(&file)
            .and_then(|mut new| new.write_all(public.pem.as_bytes()))
            .map_err(|e| why::CANNOT_SAVE.error(&[&file.display().to_string(), &e.to_string()]))?;
        let file = file.display().to_string();
        println!("{}", heard::certificate_saved(&file, language()));
        return Ok(());
    }
    match invite::look(store) {
        Ok(serving) => {
            for address in serving.addresses {
                println!("{}{address}", plain::left("Address: ", 14));
            }
            match serving.trust {
                Trust::Own => {}
                Trust::Public => println!("The server uses another certificate, from --tls-cert."),
                Trust::Nothing => println!("The server uses plain HTTP and no certificate."),
            }
        }
        Err(why) => println!("{why}."),
    }
    println!("{}{}", plain::left("SHA-256: ", 14), public.fingerprint);
    println!("{}{}", plain::left("Valid until: ", 14), date(public.until));
    Ok(())
}

async fn approve(store: &Store, number: &str, only: Option<Only>) -> Result<()> {
    let gone = || why::NO_PAGE_WAITS.error(&[]);
    let state = store.read()?;
    let asking = state.asking(store.now(), number).ok_or_else(gone)?;
    if asking.given.is_some() {
        return Err(why::ANSWERED.error(&[]));
    }
    let rights = chosen(only).and(asking.rights);
    if rights == Rights::default() {
        return Err(why::NOT_ASKED_FOR.error(&[]));
    }
    let person = owner()?;
    let language = person.language();
    let device = &way::devices(&[asking.device]).await[0];
    let yes = own::agrees(&person, about_app(asking, rights, device, language)).await;
    let given = if yes { rights } else { Rights::default() };
    if !store.update(|s| s.answer(store.now(), number, asking, given))? {
        return Err(gone());
    }
    println!(
        "{}",
        match (yes, language) {
            (true, Language::English) => "Allowed.",
            (false, Language::English) => "Refused.",
            (true, Language::Korean) => "허용했습니다.",
            (false, Language::Korean) => "거절했습니다.",
        }
    );
    Ok(())
}

/// Everything before the answer, with the question last.
fn about_app(asking: &Asking, rights: Rights, device: &Device, language: Language) -> String {
    let (name, id, returns_to) = (&asking.name, &asking.client_id, &asking.returns_to);
    let warnings = approval_warnings(asking, language);
    let device = device.told_in(language);
    match language {
        Language::English => {
            let warnings: String = warnings.iter().map(|w| format!("! {w}\n")).collect();
            format!(
                "App:         {name}\nApp ID:      {id}\nReturns to:  {returns_to}\n\
                 Opened on:   {device}\nIt may:      {rights}\n\n{warnings}\
                 ! Allow it only if you opened this page yourself, on the device above.\n\n\
                 Allow this app to use your iPhone? [y/N] "
            )
        }
        Language::Korean => {
            let warnings: String = warnings.iter().map(|w| format!("주의: {w}\n")).collect();
            format!(
                "앱의 이름은 {name}입니다.\n앱 ID는 {id}입니다.\n\
                 접근 권한을 받는 주소는 {returns_to}입니다.\n이 페이지를 연 기기는 {device}입니다.\n\
                 허용하면 이 앱은 {}.\n\n{warnings}\
                 주의: 위에 나온 기기에서 이 페이지를 직접 열었을 때만 허용하세요.\n\n\
                 이 앱이 아이폰을 쓰게 할까요? 허용하려면 y를, 거절하려면 n을 입력하고 Return을 누르세요. ",
                rights.in_korean()
            )
        }
    }
}

async fn protected(store: &Store, command: Protected) -> Result<()> {
    let terminal = Terminal::of_a_command();
    let settings = match &command {
        Protected::List => None,
        Protected::Add { bundle_id }
        | Protected::Guide { bundle_id }
        | Protected::Remove { bundle_id } => Some(bundle_id),
    };
    let settings = settings.is_some_and(|id| id.eq_ignore_ascii_case(SETTINGS));
    // Even the marker for Settings must wait for the owner's answer.
    match &command {
        Protected::Guide { .. } if !settings => return Err(why::ONLY_SETTINGS.error(&[SETTINGS])),
        Protected::Guide { .. } => confirm(heard::guide).await?,
        Protected::Remove { bundle_id } => {
            if !is_bundle_id(bundle_id) {
                return Err(why::NEEDS_BUNDLE_ID.error(&[]));
            }
            confirm(|language| heard::remove(bundle_id, language)).await?;
        }
        Protected::List | Protected::Add { .. } => {}
    }
    // The rules change also when this fails.
    let decided = settings.then(|| store.settings_decided()).transpose();
    match command {
        Protected::List => {
            let state = store.read()?;
            for id in &state.protected {
                let note = match state.may_open(id) {
                    true => format!("{}{}", plain::gap(), heard::may_open(terminal.language())),
                    false => String::new(),
                };
                println!("{id}{note}");
            }
            if state.protected.is_empty() {
                terminal.say(&Line::NothingProtected.into());
            }
        }
        Protected::Add { bundle_id } => {
            if !is_bundle_id(&bundle_id) {
                return Err(why::NEEDS_BUNDLE_ID.error(&[]));
            }
            store.update(|s| s.protect(bundle_id.clone()))?;
            terminal.say(&Words::with(Line::ProtectedNow, bundle_id));
        }
        Protected::Guide { .. } => {
            store.update(|s| s.guide(SETTINGS))?;
            terminal.say(&Line::SettingsGuided.into());
        }
        Protected::Remove { bundle_id } => {
            let removed = store.update(|s| {
                if bundle_id.eq_ignore_ascii_case(shortcut::APP) {
                    if shortcut::is_on(store) {
                        return Err(why::SHORTCUT_ON.error(&[]));
                    }
                    if voice::is_on(store) {
                        return Err(why::ASKING_ON.error(&[]));
                    }
                }
                Ok(s.unprotect(&bundle_id))
            })??;
            if !removed {
                return Err(why::NOT_PROTECTED.error(&[]));
            }
            terminal.say(&Words::with(Line::NotProtectedNow, bundle_id));
        }
    }
    decided?;
    Ok(())
}

async fn ask(store: &Store, command: Ask) -> Result<()> {
    match command {
        Ask::On { iphone: true, .. } => {
            welcome::open_on_iphone(store).await?;
            eprintln!("{}", heard::asking_on_iphone(language()));
        }
        Ask::On { copy, .. } => {
            // Without an address there is nothing to put the key in.
            if store.read()?.is_protected(shortcut::APP) {
                let serving = invite::look(store).map_err(Error::Invalid)?;
                let take = serving
                    .shortcut
                    .map_err(|why| why::ASKING_CLOSED.error(&[&why]))?;
                let address = voice::address(&take, &voice::turn_on(store)?);
                handover::owner_did(store, "ask", "on");
                let is_copied = copy && welcome::copy(&address);
                if !is_copied {
                    println!("{address}");
                }
                eprintln!("{}", heard::asking(is_copied, language()));
                if !store.read()?.is_taken() {
                    eprintln!("{}", heard::asking_untaken(language()));
                }
            } else {
                // Says what to do first.
                voice::turn_on(store)?;
            }
        }
        Ask::Off => {
            let had_key = voice::turn_off(store)?;
            if had_key {
                handover::owner_did(store, "ask", "off");
            }
            println!("{}", heard::asking_off(had_key, language()));
        }
        Ask::Allow { id } => {
            let id = numbers::find(store, &id)?.unwrap_or(id);
            let question = |name: &str| heard::asking_allow(name, language());
            let person = own::person();
            let name = voice::allow(store, &id, person.as_ref(), question).await?;
            let name = name.ok_or_else(|| why::NOT_AGREED.error(&[]))?;
            handover::owner_did(store, "ask", "allow");
            println!("{}", heard::asking_allowed(&name, language()));
        }
        Ask::Deny { id } => {
            let id = numbers::find(store, &id)?.unwrap_or(id);
            if !voice::deny(store, &id)? {
                return Err(why::GETS_NO_REQUESTS.error(&[]));
            }
            handover::owner_did(store, "ask", "deny");
            println!("{}", heard::asking_denied(language()));
        }
    }
    Ok(())
}

async fn links(dir: &std::path::Path, command: Links) -> Result<()> {
    let terminal = Terminal::of_a_command();
    let named = |app: &str, scheme: &str| {
        Allowed::new(app, scheme).map_err(|refused| match refused {
            app_link::Refused::App => why::NEEDS_BUNDLE_ID.error(&[]),
            app_link::Refused::Never(scheme) => why::LINK_NEVER.error(&[&scheme]),
            app_link::Refused::Web => why::LINK_WEB.error(&[]),
            _ => why::LINK_SCHEME.error(&[]),
        })
    };
    match command {
        Links::List => {
            let allowed = app_link::saved::list(dir)?;
            for one in &allowed {
                println!("{}  {}", one.app, one.scheme);
            }
            if allowed.is_empty() {
                terminal.say(&Line::NoLinks.into());
            }
        }
        Links::Allow { bundle_id, scheme } => {
            let one = named(&bundle_id, &scheme)?;
            app_link::saved::allow(dir, one, own::person().as_ref()).await?;
            println!("{}", heard::link_allowed(terminal.language()));
        }
        Links::Remove { bundle_id, scheme } => {
            let one = named(&bundle_id, &scheme)?;
            if !app_link::saved::remove(dir, &one)? {
                return Err(why::LINK_NOT_ALLOWED.error(&[]));
            }
            terminal.say(&Words::with(Line::LinkTakenBack, one.app));
        }
    }
    Ok(())
}

fn hook(store: &Store, command: Hook) -> Result<()> {
    match command {
        Hook::List => {
            let hooks = hooks::list(store.dir())?;
            for hook in &hooks {
                let gap = plain::gap();
                println!("{}{gap}{}{gap}{:?}", hook.id, hook.on.name(), hook.command);
            }
            if hooks.is_empty() {
                println!("{}", heard::no_hook(language()));
            }
        }
        Hook::Add { event, command } => {
            let hook = hooks::add(store.dir(), event, command)?;
            handover::owner_did(store, "hook.added", event.name());
            let command = format!("{:?}", hook.command);
            let added = heard::hook_added(hook.id, &command, event.name(), language());
            println!("{added}");
            if event.can_be_missed() {
                println!("{}", heard::hook_can_miss(event.name(), language()));
            }
            if event == Kind::OrientationChanged {
                println!("{}", heard::hook_needs_a_reading(event.name(), language()));
            }
        }
        Hook::Remove { number } => {
            if !hooks::remove(store.dir(), number)? {
                return Err(why::NO_HOOK.error(&[]));
            }
            handover::owner_did(store, "hook.removed", "ok");
        }
    }
    Ok(())
}

/// Says who it is first, because a number is quickly mistaken.
fn disconnect(store: &Store, which: &str, terminal: &Terminal) -> Result<bool> {
    let state = store.read()?;
    let found = numbers::find(store, which)?;
    let mut all = state.all_connections();
    let Some((id, agent)) = found.and_then(|found| all.find(|(id, _)| **id == found)) else {
        return Err(why::NO_CONNECTION.error(&[]));
    };
    let number = numbers::known(store)
        .ok()
        .and_then(|all| all.get(id).copied());
    let words = Words::of(Line::Disconnecting, |language| {
        called(number, &agent.name, language)
    });
    if std::io::stdout().is_terminal() {
        terminal.say(&words);
    } else {
        eprintln!("{}", terminal.text(&words));
    }
    if !store.update(|s| s.disconnect(id))? {
        return Err(why::NO_CONNECTION.error(&[]));
    }
    Ok(true)
}

fn called(number: Option<u64>, name: &str, language: Language) -> String {
    match (language, number) {
        (Language::English, Some(number)) => format!("agent {number}, called {name}"),
        (Language::English, None) => format!("the agent called {name}"),
        (Language::Korean, Some(number)) => format!("{number}번 에이전트 {name}"),
        (Language::Korean, None) => format!("에이전트 {name}"),
    }
}

/// One agent, for whoever hears the list.
struct About<'a> {
    id: &'a str,
    /// `None` when the numbers cannot be read.
    number: Option<u64>,
    connection: &'a Connection,
    device: Option<&'a Device>,
    is_elsewhere: bool,
    /// It gets what the owner asks for by voice.
    is_asked: bool,
    age: Duration,
}

impl About<'_> {
    /// Goes on after "This is" or "에이전트", and ends with the ID.
    fn told_in(&self, language: Language) -> String {
        let (name, id) = (&self.connection.name, self.id);
        let who = match (language, self.number) {
            (Language::English, number) => called(number, name, language),
            (Language::Korean, Some(number)) => format!("{number}번의 이름은 {name}"),
            (Language::Korean, None) => format!("하나의 이름은 {name}"),
        };
        let Rights { read, control } = self.connection.rights;
        let when = saved::ago_in(self.age, language);
        let device = self.device.map(|device| device.told_in(language));
        match language {
            Language::English => {
                let may = match (read, control) {
                    (true, true) => "see and control",
                    (true, false) => "only see",
                    _ => "control, but not see,",
                };
                let which = if self.is_elsewhere { "another" } else { "this" };
                let from = device.map_or(String::new(), |device| format!(", from {device}"));
                let how = match self.connection.invitation {
                    Some(_) => "invited",
                    None => "approved",
                };
                let hears = match self.is_asked {
                    true => " It gets what you ask for by voice.",
                    false => "",
                };
                format!(
                    "{who}. It may {may} {which} iPhone. It was {how} {when}{from}.{hears} Its ID \
                     is {id}"
                )
            }
            Language::Korean => {
                let may = match (read, control) {
                    (true, true) => "보고 조작할 수 있습니다",
                    (true, false) => "볼 수만 있습니다",
                    _ => "조작할 수 있지만 볼 수는 없습니다",
                };
                let which = if self.is_elsewhere {
                    "다른 아이폰"
                } else {
                    "이 아이폰"
                };
                let from = device.map_or(String::new(), |device| format!("{device}에서 "));
                let how = match self.connection.invitation {
                    Some(_) => "초대로 연결했습니다",
                    None => "허락을 받아 연결했습니다",
                };
                let hears = match self.is_asked {
                    true => " 말로 한 부탁을 받습니다.",
                    false => "",
                };
                format!("{who}입니다. {which}을 {may}. {when} {from}{how}.{hears} ID는 {id}")
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use orchardhand::serve::state::State;

    use super::*;

    #[test]
    fn an_agent_is_told_in_whole_sentences() {
        let mut state = State::default();
        let name = "Helper".to_owned();
        let (id, _) = state.connect(100, name, "client".into(), Rights::ALL, "here".into());
        let device = Device::Own("laptop".into());
        let mut connection = state.connections[&id].clone();
        let told = |connection: &Connection, number, is_elsewhere, language| {
            let about = About {
                id: "ab12",
                number,
                connection,
                device: Some(&device),
                is_elsewhere,
                is_asked: is_elsewhere,
                age: Duration::from_secs(7200),
            };
            let words = Words::of(Line::OneAgent, |language| about.told_in(language));
            words.told_in(language, "ohand")
        };
        assert_eq!(
            told(&connection, Some(3), false, Language::English),
            "This is agent 3, called Helper. It may see and control this iPhone. It was approved 2 \
             hours ago, from laptop. Its ID is ab12."
        );
        connection.invitation = Some("text".into());
        connection.rights.control = false;
        assert_eq!(
            told(&connection, Some(3), true, Language::Korean),
            "에이전트 3번의 이름은 Helper입니다. 다른 아이폰을 볼 수만 있습니다. 2시간 전에 \
             laptop에서 초대로 연결했습니다. 말로 한 부탁을 받습니다. ID는 ab12입니다."
        );
        // The file with the numbers is damaged.
        for (language, begin) in [
            (Language::English, "This is the agent called Helper. "),
            (Language::Korean, "에이전트 하나의 이름은 Helper입니다. "),
        ] {
            let said = told(&connection, None, false, language);
            assert!(said.starts_with(begin), "{said}");
        }
    }

    #[test]
    fn an_app_that_asks_is_told_whole_in_both_languages() {
        let asking = Asking {
            name: "Helper".into(),
            client_id: "https://app.example/client.json".into(),
            returns_to: "https://other.example/back".into(),
            page: String::new(),
            rights: Rights::ALL,
            device: [100, 64, 0, 2].into(),
            until: 0,
            given: None,
        };
        let device = Device::Own("laptop".into());
        let told = |language| about_app(&asking, Rights::ALL, &device, language);
        for language in [Language::English, Language::Korean] {
            let text = told(language);
            for part in [
                "Helper",
                "app.example/client.json",
                "other.example/back",
                "laptop",
            ] {
                assert!(text.contains(part), "{part}: {text}");
            }
            // The app has another site, nobody checked its name, and who opened the page.
            let warnings = text.lines().filter(|l| l.starts_with(['!', '주'])).count();
            assert_eq!(warnings, 3, "{text}");
        }
        let korean = told(Language::Korean);
        assert!(
            korean.contains("허용하면 이 앱은 화면을 보고 조작할 수 있습니다."),
            "{korean}"
        );
    }
}
