//! Who may see an app after somebody logged in to it with the vault.
//!
//! From the first key of a login on, only the agent that asked for it sees that app. For all
//! other agents of the server it is like a protected one, until the owner shares it again.
//! After a login by a command, that counts for every agent. It is in a file, so that it also
//! holds after the server starts anew. The owner's page and commands are not asked.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};

use super::Agent;
use crate::{
    cli::{rules::Rules, saved},
    phone::{Error, Result},
};

const FILE: &str = "logged_in.json";
const VERSION: u32 = 1;

/// For an agent that may not see it.
pub const CLOSED: &str = "blocked: somebody logged in to this app with a password vault, and only the agent that did may \
use it now. Ask the user to go to another app, or to let every agent see this one with `ohand vault share`";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    /// By bundle ID in small letters, the last login.
    apps: BTreeMap<String, Login>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    /// The agent that logged in. `None` was a command.
    pub by: Option<Agent>,
    /// No other login has the same. Empty when this file is gone and only the list of the
    /// allowed entries still knows of it.
    id: String,
}

/// What was so before a login.
pub struct Before {
    app: String,
    login: Login,
    /// `None` when nobody had logged in.
    last: Option<Login>,
}

fn load(dir: &Path) -> Result<Saved> {
    let data = match fs::read(dir.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Nobody knows who it was, or whether the owner shared the app since.
            let closed = |app| {
                let (by, id) = (None, String::new());
                (app, Login { by, id })
            };
            return Ok(Saved {
                version: VERSION,
                apps: super::typed_into(dir)?.into_iter().map(closed).collect(),
            });
        }
        Err(e) => return Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    };
    let saved = serde_json::from_slice(&data).ok();
    saved
        .filter(|saved: &Saved| saved.version == VERSION)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "{FILE} is damaged or from another version, so agents see nothing; if the owner \
                 deletes it, no agent sees the apps that had a login until `ohand vault share`"
            ))
        })
}

fn change<T>(dir: &Path, change: impl FnOnce(&mut Saved) -> T) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    let file = dir.join(FILE);
    saved::sweep(&file);
    let before = load(dir)?;
    let mut now = before.clone();
    let result = change(&mut now);
    if now != before {
        saved::replace(&file, &now)?;
    }
    Ok(result)
}

/// Right before the first key.
pub fn close(dir: &Path, app: &str, by: Option<&Agent>) -> Result<Before> {
    let app = app.to_ascii_lowercase();
    let login = Login {
        by: by.cloned(),
        id: uuid::Uuid::new_v4().to_string(),
    };
    let last = change(dir, |saved| saved.apps.insert(app.clone(), login.clone()))?;
    Ok(Before { app, login, last })
}

/// Not even the first key went out. What the owner did meanwhile stays.
pub fn undo(dir: &Path, before: Before) -> Result<()> {
    let Before { app, login, last } = before;
    change(dir, |saved| {
        if saved.apps.get(&app) == Some(&login) {
            match last {
                Some(last) => saved.apps.insert(app, last),
                None => saved.apps.remove(&app),
            };
        }
    })
}

/// Every agent may see it again. `false` when this is not its last login any more, and then
/// nothing changes.
pub fn share(dir: &Path, app: &str, login: &Login) -> Result<bool> {
    let app = app.to_ascii_lowercase();
    change(dir, |saved| {
        let is_same = saved.apps.get(&app) == Some(login);
        is_same && saved.apps.remove(&app).is_some()
    })
}

/// Every app that not all agents may see, with its last login.
pub fn all(dir: &Path) -> Result<Vec<(String, Login)>> {
    Ok(load(dir)?.apps.into_iter().collect())
}

/// The apps that this agent may not see. `None` is one that nobody knows.
pub fn closed_to(dir: &Path, agent: Option<&Agent>) -> Result<Vec<String>> {
    let is_theirs = |login: &Login| login.by.is_some() && login.by.as_ref() == agent;
    let all = load(dir)?.apps.into_iter();
    Ok(all
        .filter(|(_, login)| !is_theirs(login))
        .map(|(app, _)| app)
        .collect())
}

/// Whether notices for the programs of this computer may not name it now: the owner protects
/// it, or somebody logged in to it. Also when nobody can read that.
pub(crate) fn is_unnamed(rules: &Rules, app: &str) -> bool {
    if rules.read().map_or(true, |policy| policy.protects(app)) {
        return true;
    }
    let closed = closed_to(rules.folder(), None);
    closed.map_or(true, |apps| {
        apps.iter().any(|a| a.eq_ignore_ascii_case(app))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = "com.example.Shop";

    fn agent(id: &str, since: u64) -> Agent {
        Agent {
            id: id.into(),
            since,
        }
    }

    #[test]
    fn only_who_logged_in_last_sees_the_app_until_it_is_shared() {
        let dir = std::env::temp_dir().join(format!("ohand-screens-{}", uuid::Uuid::new_v4()));
        let (one, two) = (agent("one", 1), agent("two", 1));
        let share = || {
            let all = all(&dir).unwrap();
            let one = all.iter().find(|(app, _)| app == "com.example.shop");
            one.is_some_and(|(app, login)| share(&dir, app, login).unwrap())
        };
        let sees = |who: Option<&Agent>| closed_to(&dir, who).unwrap().is_empty();
        assert!(sees(Some(&one)) && sees(None));

        close(&dir, SHOP, Some(&one)).unwrap();
        assert!(sees(Some(&one)) && !sees(Some(&two)) && !sees(None));
        assert!(!sees(Some(&agent("one", 2))), "it is another connection");

        // Nothing was typed, so it stays as it was.
        let before = close(&dir, SHOP, Some(&two)).unwrap();
        undo(&dir, before).unwrap();
        assert!(sees(Some(&one)) && !sees(Some(&two)));
        // The owner shared it meanwhile, which stays too.
        let before = close(&dir, SHOP, Some(&two)).unwrap();
        assert!(share());
        undo(&dir, before).unwrap();
        assert!(sees(Some(&one)) && sees(Some(&two)));
        assert!(!share());

        // By a command.
        close(&dir, SHOP, None).unwrap();
        assert!(!sees(Some(&one)) && !sees(None));

        fs::write(dir.join(FILE), "{}").unwrap();
        assert!(closed_to(&dir, Some(&one)).is_err() && close(&dir, SHOP, None).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
