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
    cli::saved,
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
    /// By bundle ID in small letters, the agent that logged in last. `None` was a command.
    apps: BTreeMap<String, Option<Agent>>,
}

/// What was so before a login.
pub struct Before {
    app: String,
    by: Option<Agent>,
    /// `None` when nobody had logged in.
    last: Option<Option<Agent>>,
}

fn load(dir: &Path) -> Result<Saved> {
    let data = match fs::read(dir.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Saved {
                version: VERSION,
                apps: BTreeMap::new(),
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
                 deletes it, every agent sees every app again"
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
    let (app, by) = (app.to_ascii_lowercase(), by.cloned());
    let last = change(dir, |saved| saved.apps.insert(app.clone(), by.clone()))?;
    Ok(Before { app, by, last })
}

/// Not even the first key went out. What the owner did meanwhile stays.
pub fn undo(dir: &Path, before: Before) -> Result<()> {
    let Before { app, by, last } = before;
    change(dir, |saved| {
        if saved.apps.get(&app) == Some(&by) {
            match last {
                Some(last) => saved.apps.insert(app, last),
                None => saved.apps.remove(&app),
            };
        }
    })
}

/// Every agent may see it again. `false` when that was so already.
pub fn share(dir: &Path, app: &str) -> Result<bool> {
    let app = app.to_ascii_lowercase();
    change(dir, |saved| saved.apps.remove(&app).is_some())
}

/// Every app that not all agents may see, with the one that may.
pub fn all(dir: &Path) -> Result<Vec<(String, Option<Agent>)>> {
    Ok(load(dir)?.apps.into_iter().collect())
}

/// The apps that this agent may not see. `None` is one that nobody knows.
pub fn closed_to(dir: &Path, agent: Option<&Agent>) -> Result<Vec<String>> {
    let is_theirs = |by: &Option<Agent>| by.is_some() && by.as_ref() == agent;
    let all = load(dir)?.apps.into_iter();
    Ok(all
        .filter(|(_, by)| !is_theirs(by))
        .map(|(app, _)| app)
        .collect())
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
        assert!(share(&dir, "com.example.shop").unwrap());
        undo(&dir, before).unwrap();
        assert!(sees(Some(&one)) && sees(Some(&two)));
        assert!(!share(&dir, SHOP).unwrap());

        // By a command.
        close(&dir, SHOP, None).unwrap();
        assert!(!sees(Some(&one)) && !sees(None));

        fs::write(dir.join(FILE), "{}").unwrap();
        assert!(closed_to(&dir, Some(&one)).is_err() && close(&dir, SHOP, None).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
