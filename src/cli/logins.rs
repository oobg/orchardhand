//! Which entry of a password vault the owner allows for which app, for `ohand login`.
//!
//! There is never a password in here, only where the vault keeps it.

use std::{
    fs, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

pub use super::own::Person;
use super::{answer::Why, reason::Code, saved};
use crate::{
    check::is_hidden,
    phone::{Error, Result},
    serve::state::is_bundle_id,
    vault::{self, Entry, Place, Vault},
};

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
    /// When its password was typed last, in seconds since 1970.
    #[serde(default)]
    tried: Option<u64>,
    /// The last time ended halfway, or nobody knows how.
    #[serde(default)]
    is_cut: bool,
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
        match self.tried {
            Some(tried) if now < tried.saturating_add(APART) => Err(Why::new(
                Code::TriedAlready,
                "the password of this entry was typed less than 10 minutes ago",
            )),
            _ => Ok(()),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    version: u32,
    allowed: Vec<Allowed>,
}

fn load(dir: &Path) -> Result<Saved> {
    let data = match fs::read(dir.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Saved {
                version: VERSION,
                allowed: Vec::new(),
            });
        }
        Err(e) => return Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    };
    let saved = serde_json::from_slice(&data).ok();
    saved
        .filter(|saved: &Saved| saved.version == VERSION)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "{FILE} is damaged or from another version, so no login is allowed; the owner can delete it to start over"
            ))
        })
}

fn change<T>(dir: &Path, change: impl FnOnce(&mut Saved) -> T) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    let file = dir.join(FILE);
    saved::sweep(&file);
    let mut saved = load(dir)?;
    let result = change(&mut saved);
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

/// What the owner allowed under this name, if its password may go out now.
pub fn find(dir: &Path, entry: &str) -> std::result::Result<Allowed, Why> {
    let saved = load(dir).map_err(|e| unreadable(&e))?;
    let found = saved.allowed.into_iter().find(|a| a.entry == entry);
    let found = found.ok_or_else(not_allowed)?;
    if let Some(why) = vault::refuses_app(&found.app) {
        return Err(Why::new(Code::NeverHere, why));
    }
    found.ready(now())?;
    Ok(found)
}

/// Right before its keys go out. From here on it counts as cut off, until [`ended`] says
/// otherwise. Fails when the owner took it back or changed it meanwhile.
pub fn begin(dir: &Path, asked: &Allowed) -> std::result::Result<(), Why> {
    let begun = change(dir, |saved| {
        let same = saved.allowed.iter_mut().find(|a| *a == asked);
        let same = same.ok_or_else(not_allowed)?;
        same.ready(now())?;
        same.tried = Some(now());
        same.is_cut = true;
        Ok(())
    });
    begun.map_err(|e| unreadable(&e))?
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
        let is_it = |a: &&mut Allowed| {
            (&a.entry, &a.app, &a.vault, &a.item)
                == (&asked.entry, &asked.app, &asked.vault, &asked.item)
        };
        if let Some(it) = saved.allowed.iter_mut().find(is_it) {
            it.is_cut = false;
            if went == Went::Nowhere {
                it.tried = asked.tried;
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
    let entries = vault.entries().await;
    let entries = entries.map_err(|e| Error::Invalid(e.to_string()))?;
    let entry = choose(&entries, wanted)?;
    if vault::is_for_apple(&entry.sites) {
        return Err(Error::Invalid(
            "`ohand login` never types the password of the Apple account".into(),
        ));
    }
    let question = format!(
        "From now on, everyone who can run ohand here may have the password of\n  {}, in the vault {}\ntyped into {app}, without another question. The password can show on the iPhone afterwards.\nTo allow it, type yes: ",
        plain(&entry.title),
        plain(&entry.vault),
    );
    let answer = person(question).await;
    if answer.as_deref().map(str::trim) != Some("yes") {
        return Err(Error::Invalid("nothing was allowed".into()));
    }
    let new = Allowed {
        entry: plain(wanted),
        app: app.to_owned(),
        vault: entry.place.vault.clone(),
        item: entry.place.item.clone(),
        tried: None,
        is_cut: false,
    };
    let name = new.entry.clone();
    let is_kept = change(dir, |saved| {
        saved.allowed.retain(|a| a.entry != new.entry);
        let has_room = saved.allowed.len() < MOST;
        if has_room {
            saved.allowed.push(new);
        }
        has_room
    })?;
    if !is_kept {
        return Err(Error::Invalid(format!("there are {MOST} entries already")));
    }
    Ok(format!(
        "Allowed. `ohand login` types {name} into {app}. Take it back with `ohand vault remove`."
    ))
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

/// For people. `None` when nothing is allowed.
pub fn describe(dir: &Path) -> Result<String> {
    let saved = load(dir)?;
    let line = |a: &Allowed| format!("{}  {}", plain(&a.entry), a.app);
    let lines: Vec<_> = saved.allowed.iter().map(line).collect();
    Ok(match lines.is_empty() {
        true => "No entry is allowed.".into(),
        false => lines.join("\n"),
    })
}

/// Taking one back needs no question.
pub fn remove(dir: &Path, entry: &str) -> Result<()> {
    let is_gone = change(dir, |saved| {
        let before = saved.allowed.len();
        saved.allowed.retain(|a| a.entry != entry);
        saved.allowed.len() < before
    })?;
    match is_gone {
        true => Ok(()),
        false => Err(Error::Invalid(
            "no entry with this name is allowed; `ohand vault list` lists them".into(),
        )),
    }
}
