//! Which presets of the owner an agent may know of, through `ohand serve`. None at first,
//! because a name can be private. The owner chooses each one, and knowing it does not let an
//! agent run it.

use std::{collections::BTreeMap, fs, io, path::Path};

use super::{
    own::{self, Own, Person},
    preset, saved,
};
use crate::phone::{Error, Result};

const FILE: &str = "revealed-presets.json";

/// The names with the app that the owner heard. With another app it is another preset.
type Chosen = BTreeMap<String, String>;

fn load(dir: &Path) -> Result<Chosen> {
    match fs::read(dir.join(FILE)) {
        Ok(data) => serde_json::from_slice(&data).map_err(|_| {
            Error::Invalid(format!(
                "{FILE} is damaged, so agents see none of your presets; delete it to start over"
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Chosen::new()),
        Err(e) => Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    }
}

fn change(dir: &Path, change: impl FnOnce(&mut Chosen)) -> Result<()> {
    let _lock = saved::lock(dir, FILE)?;
    let before = load(dir)?;
    let mut chosen = before.clone();
    change(&mut chosen);
    match chosen == before {
        true => Ok(()),
        false => saved::replace(&dir.join(FILE), &chosen),
    }
}

/// When in doubt, it is hidden. So is one that was put away, until it is back.
pub fn is_revealed(dir: &Path, name: &str, own: &Own) -> bool {
    load(dir).is_ok_and(|chosen| chosen.get(name).is_some_and(|app| app == own.app()))
        && !own::is_away(dir, name, own)
}

/// What an agent may know: the name, the app and how many values it needs.
pub fn list(dir: &Path) -> Vec<(String, String, usize)> {
    let chosen = load(dir).unwrap_or_default().into_iter();
    let known = chosen.filter_map(|(name, app)| {
        let own = Own::load(dir, &name).ok()?;
        let is_same =
            own.app() == app && !preset::is_built_in(&name) && !own::is_away(dir, &name, &own);
        is_same.then(|| (name, app, own.blanks().len()))
    });
    known.collect()
}

/// Only the owner does this, at a terminal.
pub async fn reveal(dir: &Path, name: &str, person: Option<&Person>) -> Result<bool> {
    let own = Own::load(dir, name)?;
    let person = own::by_owner(person)?;
    let values = match own.blanks().len() {
        0 => "no values".to_owned(),
        1 => "one value".to_owned(),
        count => format!("{count} values"),
    };
    let question = format!(
        "Agents that use `ohand serve` will see the name {name}, the app {app}, and that it takes \
         {values}.\nEvery agent that you let in sees this, and so does the service behind it.\n\
         They do not see the steps, and they cannot run it.\nShow it to them? [y/N] ",
        app = own.app()
    );
    if !own::agrees(person, question).await {
        return Ok(false);
    }
    change(dir, |chosen| {
        chosen.insert(name.into(), own.app().into());
    })?;
    Ok(true)
}

/// Needs no question, because it only takes something back.
pub fn hide(dir: &Path, name: &str) -> Result<()> {
    if !dir.join(FILE).exists() {
        return Ok(());
    }
    change(dir, |chosen| {
        chosen.remove(name);
    })
}
