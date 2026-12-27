//! Which entry of a password vault the owner allows for which app, for `ohand login`.
//!
//! There is never a password in here, only where the vault keeps it.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

pub use super::own::Person;
use super::{
    Answer, Ending, answer::Why, reason::Code, saved, setup::words::Language, terminal::letter,
};
use crate::{
    check::is_hidden,
    phone::{Error, Result},
    serve::state::{Connection, Rights, State, Store, is_bundle_id},
    vault::{self, Entry, Failure, Place, Vault},
};

mod heard;
pub mod screens;

const FILE: &str = "vault.json";
const VERSION: u32 = 1;
/// An app may lock an account after a few wrong passwords.
const APART: u64 = 10 * 60;
const MOST: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allowed {
    /// What the owner called it. No other one has the same.
    pub entry: String,
    /// A bundle ID.
    pub app: String,
    vault: String,
    item: String,
    /// The program that asks the vault, with its whole path.
    pub program: PathBuf,
    /// The only one that may use it. Without one, it is for the commands and for no agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<Agent>,
    /// The rest is the same for every name of an item, so that another name gives no other try.
    /// When its password was typed last, in seconds since 1970.
    #[serde(default)]
    tried: Option<u64>,
    /// The last time ended halfway, or nobody knows how.
    #[serde(default)]
    is_cut: bool,
    /// When the owner was asked for it, unless the password came.
    #[serde(default)]
    asked: Option<u64>,
    /// Which permission this is, see [`Saved::grants`]. Lists from before have none.
    #[serde(skip)]
    grant: Option<[u8; 16]>,
}

/// One connection of an agent, as long as it lasts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    /// When it was connected, in seconds since 1970, because an ID can come again.
    pub since: u64,
}

impl Agent {
    /// The one that is connected to this iPhone with this ID now.
    fn connected(state: &State, id: &str) -> Option<(Self, Connection)> {
        let connection = state.connections.get(id)?;
        let agent = Self {
            id: id.to_owned(),
            since: connection.created,
        };
        let is_live = connection.is_live(now());
        is_live.then(|| (agent, connection.clone()))
    }
}

impl Allowed {
    pub fn place(&self) -> Place {
        Place {
            vault: self.vault.clone(),
            item: self.item.clone(),
        }
    }

    /// Whether its password may go out now.
    fn ready(&self, now: u64) -> std::result::Result<(), Why> {
        if self.is_cut {
            return Err(Why::new(
                Code::TriedAlready,
                "the last try with this entry was cut off, and it is not repeated. The owner allows \
                 it again with `ohand vault allow`",
            ));
        }
        // A clock that went back does not make it younger.
        let is_recent = |at: Option<u64>| at.is_some_and(|at| now < at.saturating_add(APART));
        if is_recent(self.tried) {
            return Err(Why::new(
                Code::TriedAlready,
                "the password of this entry was typed less than 10 minutes ago",
            ));
        }
        if is_recent(self.asked) {
            return Err(Why::new(
                Code::TriedAlready,
                "the vault was asked for this entry less than 10 minutes ago, and gave no password \
                 to type. The owner is not asked again so soon",
            ));
        }
        Ok(())
    }

    /// The same permission, whatever happened with it since.
    fn is(&self, other: &Self) -> bool {
        (&self.entry, &self.app, &self.program) == (&other.entry, &other.app, &other.program)
            && self.agent == other.agent
            && self.grant == other.grant
            && self.has_item_of(other)
    }

    fn has_item_of(&self, other: &Self) -> bool {
        (&self.vault, &self.item) == (&other.vault, &other.item)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    version: u32,
    allowed: Vec<Allowed>,
    /// Every app that a password went into, in small letters, also after its entry is gone.
    /// Only for when the list in [`screens`] is missing.
    #[serde(default)]
    typed_into: BTreeSet<String>,
    /// By entry. The owner makes a new one each time, so that nothing that was asked for before
    /// goes on with it. It is not in [`Allowed`], where older versions refuse a new field.
    #[serde(default)]
    grants: BTreeMap<String, [u8; 16]>,
}

fn load(dir: &Path) -> Result<Saved> {
    let data = match fs::read(dir.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Saved {
                version: VERSION,
                allowed: Vec::new(),
                typed_into: BTreeSet::new(),
                grants: BTreeMap::new(),
            });
        }
        Err(e) => return Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    };
    let saved = serde_json::from_slice(&data).ok();
    let mut saved = saved
        .filter(|saved: &Saved| saved.version == VERSION)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "{FILE} is damaged or from another version, so no login is allowed; the owner can delete it to start over"
            ))
        })?;
    for a in &mut saved.allowed {
        a.grant = saved.grants.get(&a.entry).copied();
    }
    Ok(saved)
}

impl Saved {
    /// Every name of the item of this one.
    fn names_of(&mut self, one: &Allowed) -> impl Iterator<Item = &mut Allowed> {
        self.allowed.iter_mut().filter(|a| a.has_item_of(one))
    }

    /// The same, unless the owner allowed this one anew. What became of an earlier login says
    /// nothing about the new permission.
    fn names_since(&mut self, one: &Allowed) -> impl Iterator<Item = &mut Allowed> {
        let is_new = |a: &Allowed| a.entry == one.entry && a.grant != one.grant;
        let is_old = !self.allowed.iter().any(is_new);
        self.names_of(one).filter(move |_| is_old)
    }

    /// What is saved for this one now, if its password may go out.
    fn ready(&self, asked: &Allowed) -> std::result::Result<(), Why> {
        let same = self.allowed.iter().find(|a| a.is(asked));
        same.ok_or_else(not_allowed)?.ready(now())
    }
}

/// The apps that a password went into, as far as this list knows.
fn typed_into(dir: &Path) -> Result<BTreeSet<String>> {
    let saved = load(dir)?;
    // Lists from before have only this.
    let tried = saved.allowed.iter().filter(|a| a.tried.is_some());
    let mut apps: BTreeSet<_> = tried.map(|a| a.app.to_ascii_lowercase()).collect();
    apps.extend(saved.typed_into);
    Ok(apps)
}

fn change<T>(dir: &Path, change: impl FnOnce(&mut Saved) -> T) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    let file = dir.join(FILE);
    saved::sweep(&file);
    let mut saved = load(dir)?;
    let result = change(&mut saved);
    let grants = saved.allowed.iter();
    let grants = grants.filter_map(|a| Some((a.entry.clone(), a.grant?)));
    saved.grants = grants.collect();
    saved::replace(&file, &saved)?;
    Ok(result)
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs()
}

fn unreadable(e: &Error) -> Why {
    Why::new(Code::RulesUnreadable, e.to_string())
}

fn not_allowed() -> Why {
    Why::new(
        Code::NotAllowed,
        "the owner did not allow an entry with this name",
    )
}

/// What the owner allowed under this name, if its password may go out now. `agent` is who
/// asks, and `None` for a command. Whose it is comes first, so that nobody hears anything
/// about an entry of somebody else.
pub fn find(dir: &Path, entry: &str, agent: Option<&Agent>) -> std::result::Result<Allowed, Why> {
    let saved = load(dir).map_err(|e| unreadable(&e))?;
    let is_theirs = |a: &Allowed| a.entry == entry && a.agent.as_ref() == agent;
    let found = saved.allowed.into_iter().find(is_theirs);
    let found = found.ok_or_else(not_allowed)?;
    if let Some(why) = vault::refuses_app(&found.app) {
        return Err(Why::new(Code::NeverHere, why));
    }
    found.ready(now())?;
    Ok(found)
}

/// What [`asking`] would say now. Nothing is noted.
pub fn may_ask(dir: &Path, asked: &Allowed) -> std::result::Result<(), Why> {
    load(dir).map_err(|e| unreadable(&e))?.ready(asked)
}

/// Whether the owner allowed this agent anything. `false` when nobody can tell.
pub fn has_any(dir: &Path, agent: &Agent) -> bool {
    load(dir).is_ok_and(|saved| {
        saved
            .allowed
            .iter()
            .any(|a| a.agent.as_ref() == Some(agent))
    })
}

/// What an agent hears instead. It holds for an entry that does not exist, for one of
/// somebody else, and when the list cannot be read. And it does not tell how somebody else
/// fared with the same item, or anything about the password.
pub fn for_agent(why: Why) -> Why {
    let is = |code: Code| why.code == code.as_str();
    if is(Code::NotAllowed) || is(Code::RulesUnreadable) {
        Why::new(
            Code::NotAllowed,
            "the user did not allow you an entry with this name",
        )
    } else if is(Code::TriedAlready) {
        Why::new(
            Code::TriedAlready,
            "this entry cannot be used now. Ask the user",
        )
    } else if is(Code::VaultFailed) {
        Why::new(
            Code::VaultFailed,
            "the vault gave no password that can be typed. Ask the user",
        )
    } else {
        why
    }
}

/// Right before the vault asks the owner. Until [`came`], the owner is not asked again soon,
/// also when nobody waits for the answer any more.
pub fn asking(dir: &Path, asked: &Allowed) -> std::result::Result<(), Why> {
    let noted = change(dir, |saved| {
        saved.ready(asked)?;
        saved.names_of(asked).for_each(|a| a.asked = Some(now()));
        Ok(())
    });
    noted.map_err(|e| unreadable(&e))?
}

/// The password came, or the owner was not asked at all.
pub fn came(dir: &Path, asked: &Allowed) -> std::result::Result<(), Why> {
    let noted = change(dir, |saved| {
        saved.names_since(asked).for_each(|a| a.asked = None);
    });
    noted.map_err(|e| unreadable(&e))
}

/// Right before its keys go out. From here on it counts as cut off, until [`ended`] says
/// otherwise. Fails when the owner took it back or changed it meanwhile.
pub fn begin(dir: &Path, asked: &Allowed) -> std::result::Result<(), Why> {
    let begun = change(dir, |saved| {
        saved.ready(asked)?;
        for a in saved.names_of(asked) {
            a.tried = Some(now());
            a.is_cut = true;
        }
        saved.typed_into.insert(asked.app.to_ascii_lowercase());
        Ok(())
    });
    begun.map_err(|e| unreadable(&e))?
}

/// Whether the owner still allows it, while its keys go out. Not when they allowed it anew.
pub fn still_allowed(dir: &Path, asked: &Allowed) -> Result<()> {
    require_grant(&load(dir)?, asked)
}

/// Keep a damaged list distinct from a grant the owner took back.
pub(super) fn check_grant(dir: &Path, asked: &Allowed) -> std::result::Result<(), Why> {
    let saved = load(dir).map_err(|e| unreadable(&e))?;
    require_grant(&saved, asked).map_err(|e| Why::new(Code::NotAllowed, e.to_string()))
}

fn require_grant(saved: &Saved, asked: &Allowed) -> Result<()> {
    match saved.allowed.iter().any(|a| a.is(asked)) {
        true => Ok(()),
        false => Err(Error::Invalid(
            "the owner does not allow this entry any more".into(),
        )),
    }
}

/// How that went.
#[derive(Clone, Copy, PartialEq)]
pub enum Went {
    Out,
    /// Not even the first key did.
    Nowhere,
}

/// Without this, the next try is refused.
pub fn ended(dir: &Path, asked: &Allowed, went: Went) -> Result<()> {
    change(dir, |saved| {
        for a in saved.names_since(asked) {
            a.is_cut = false;
            if went == Went::Nowhere {
                a.tried = asked.tried;
            }
        }
    })
}

// --- For the owner ---

/// Lets this entry be typed into this app from now on. Only a person at a terminal can.
pub async fn allow(
    dir: &Path,
    vault: &dyn Vault,
    person: Option<&Person>,
    wanted: &str,
    app: &str,
    agent: Option<&str>,
    language: Language,
) -> Result<String> {
    let person = person.ok_or_else(|| {
        Error::Invalid(
            "only the owner allows an entry, at a terminal, because this asks a question".into(),
        )
    })?;
    if !is_bundle_id(app) {
        return Err(Error::Invalid(
            "--app needs a bundle ID like com.example.shop; `ohand apps` lists them".into(),
        ));
    }
    if let Some(why) = vault::refuses_app(app) {
        return Err(Error::Invalid(why.into()));
    }
    let store = agent.map(|_| Store::open(dir)).transpose()?;
    let connected = || -> Result<Option<(Agent, Connection)>> {
        let (Some(store), Some(id)) = (&store, agent) else {
            return Ok(None);
        };
        let state = store.read().map_err(|e| Error::Invalid(e.to_string()))?;
        let found = Agent::connected(&state, id).ok_or_else(|| {
            Error::Invalid(
                "no agent is connected to this iPhone with this ID. --agent needs the ID, and not \
                 the name or the number; `ohand connections` lists them"
                    .into(),
            )
        })?;
        if found.1.rights != Rights::ALL {
            return Err(Error::Invalid(
                "this agent may not both see and control the iPhone, and a login needs both".into(),
            ));
        }
        Ok(Some(found))
    };
    let holder = connected()?;
    let name = plain(wanted);
    let saved = load(dir)?.allowed;
    let before = saved.iter().find(|a| a.entry == name);
    let failed = |e: Failure| Error::Invalid(e.to_string());
    let program = vault.program().map_err(failed)?;
    let entries = vault.entries(&program).await.map_err(failed)?;
    let entry = choose(&entries, wanted)?;
    if vault::is_for_apple(&entry.sites) {
        return Err(Error::Invalid(
            "`ohand login` never types the password of the Apple account".into(),
        ));
    }
    let others = |only_waiting| others(&saved, &name, &entry.place, only_waiting);
    let (unlocks, shares) = (others(true), others(false));
    let state = Store::open(dir).ok().and_then(|store| store.read().ok());
    let whose = |agent: &Agent| whose(state.as_ref(), agent);
    let sites: Vec<_> = vault::hosts(&entry.sites)
        .iter()
        .map(|s| plain(s))
        .collect();
    let question = heard::Asked {
        title: &plain(&entry.title),
        vault: &plain(&entry.vault),
        sites: &sites,
        app,
        program: &plain(&program.to_string_lossy()),
        name: &name,
        agent: holder.as_ref().map(|(agent, _)| whose(agent)),
        before: before.map(|before| (&*before.app, before.agent.as_ref().map(whose))),
        unlocks: &unlocks,
        shares: &shares,
    };
    let question = question.question(language);
    let answer = person.ask(question).await;
    if answer.as_deref().map(letter).as_deref() != Some("yes") {
        return Err(Error::Invalid(heard::declined(language).into()));
    }
    let new = Allowed {
        entry: name.clone(),
        app: app.to_owned(),
        vault: entry.place.vault.clone(),
        item: entry.place.item.clone(),
        program,
        agent: holder.map(|(agent, _)| agent),
        tried: None,
        is_cut: false,
        asked: None,
        grant: Some(*uuid::Uuid::new_v4().as_bytes()),
    };
    let is_kept = change(dir, |saved| {
        // The one in the question may be gone meanwhile.
        if connected()?.map(|(agent, _)| agent) != new.agent {
            return Err(Error::Invalid(heard::changed(language).into()));
        }
        saved.allowed.retain(|a| a.entry != new.entry);
        let has_room = saved.allowed.len() < MOST;
        if has_room {
            // The owner has just agreed to another try.
            for a in saved.names_of(&new) {
                (a.tried, a.is_cut, a.asked) = (None, false, None);
            }
            saved.allowed.push(new);
        }
        Ok(has_room)
    })??;
    if !is_kept {
        return Err(Error::Invalid(format!("there are {MOST} entries already")));
    }
    Ok(match agent {
        None => heard::allowed(&name, app, language),
        Some(_) => heard::allowed_for_agent(&name, app, language),
    })
}

/// The other names of this item, or only those that wait until it may be typed again.
fn others(saved: &[Allowed], name: &str, place: &Place, only_waiting: bool) -> Vec<String> {
    let is_other = |a: &&Allowed| a.entry != name && a.place() == *place;
    let waits = |a: &&Allowed| !only_waiting || a.ready(now()).is_err();
    let names = saved.iter().filter(is_other).filter(waits);
    names.map(|a| plain(&a.entry)).collect()
}

fn choose<'a>(entries: &'a [Entry], wanted: &str) -> Result<&'a Entry> {
    let mut same = entries
        .iter()
        .filter(|e| e.title == wanted || e.place.item == wanted);
    match (same.next(), same.next()) {
        (Some(entry), None) => Ok(entry),
        (None, _) => Err(Error::Invalid(
            "1Password has no login with exactly this name".into(),
        )),
        _ => Err(Error::Invalid(
            "several logins have this name; give its ID, which `op item list` shows".into(),
        )),
    }
}

/// Nothing in a title may write lines of its own.
fn plain(text: &str) -> String {
    let is_safe = |c: &char| !c.is_control() && !is_hidden(*c);
    text.chars().filter(is_safe).collect()
}

fn whose(state: Option<&State>, agent: &Agent) -> heard::Whose {
    let found = state.and_then(|state| Agent::connected(state, &agent.id));
    let same = found.filter(|(now, _)| now == agent);
    heard::Whose {
        id: plain(&agent.id),
        name: same.map(|(_, connection)| plain(&connection.name)),
    }
}

/// For people.
pub fn describe(dir: &Path, language: Language) -> Result<String> {
    let saved = load(dir)?;
    let state = Store::open(dir).ok().and_then(|store| store.read().ok());
    let line = |a: &Allowed| {
        let whose = a.agent.as_ref().map(|agent| whose(state.as_ref(), agent));
        heard::listed(&plain(&a.entry), &a.app, whose.as_ref(), language)
    };
    let mut lines: Vec<_> = saved.allowed.iter().map(line).collect();
    if lines.is_empty() {
        lines.push(heard::none_listed(language).into());
    }
    lines.extend(screens::all(dir)?.iter().map(|(app, login)| {
        let whose = login.by.as_ref().map(|agent| whose(state.as_ref(), agent));
        heard::closed(&plain(app), whose.as_ref(), language)
    }));
    Ok(lines.join("\n"))
}

/// What a command says after its login, if agents cannot use the app now. `answer` is that of
/// the login. When it was lost, the app can be closed all the same.
pub fn after(
    dir: &Path,
    entry: &str,
    answer: &Result<Answer>,
    language: Language,
) -> Option<String> {
    if matches!(answer, Ok(answer) if answer.outcome == Ending::NotSent) {
        return None;
    }
    let allowed = load(dir).ok()?.allowed;
    let app = allowed
        .into_iter()
        .find(|a| a.entry == entry && a.agent.is_none())?
        .app;
    let is_closed = screens::all(dir)
        .ok()?
        .iter()
        .any(|(closed, login)| login.by.is_none() && closed.eq_ignore_ascii_case(&app));
    is_closed.then(|| heard::after(&plain(&app), language))
}

/// Lets every agent see an app again after a login. Only a person at a terminal can.
pub async fn share(
    dir: &Path,
    person: Option<&Person>,
    app: &str,
    language: Language,
) -> Result<&'static str> {
    let person = person.ok_or_else(|| {
        Error::Invalid(
            "only the owner lets every agent see an app again, at a terminal, because this asks a \
             question"
                .into(),
        )
    })?;
    let all = screens::all(dir)?;
    let Some((app, login)) = all.iter().find(|(id, _)| id.eq_ignore_ascii_case(app)) else {
        return Err(Error::Invalid(heard::not_closed(language).into()));
    };
    let state = Store::open(dir).ok().and_then(|store| store.read().ok());
    let by = login.by.as_ref().map(|agent| whose(state.as_ref(), agent));
    let answer = person
        .ask(heard::share(&plain(app), by.as_ref(), language))
        .await;
    if answer.as_deref().map(letter).as_deref() != Some("yes") {
        return Err(Error::Invalid(heard::not_shared(language).into()));
    }
    // Only the login in the question.
    match screens::share(dir, app, login)? {
        true => Ok(heard::shared(language)),
        false => Err(Error::Invalid(heard::share_changed(language).into())),
    }
}

/// Taking one back needs no question.
pub fn remove(dir: &Path, entry: &str, language: Language) -> Result<&'static str> {
    let is_gone = change(dir, |saved| {
        let before = saved.allowed.len();
        saved.allowed.retain(|a| a.entry != entry);
        saved.allowed.len() < before
    })?;
    match is_gone {
        true => Ok(heard::removed(language)),
        false => Err(Error::Invalid(heard::not_there(language).into())),
    }
}
