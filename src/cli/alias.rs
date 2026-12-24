//! Short names for apps and commands.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};

use super::{saved, script};
use crate::phone::{Error, Result};

const FILE: &str = "aliases.json";
/// Commands of the program that are not in this module.
const OTHER_COMMANDS: [&str; 15] = [
    "help",
    "lock",
    "pair",
    "start",
    "status",
    "serve",
    "approve",
    "connections",
    "disconnect",
    "take",
    "give",
    "pause",
    "resume",
    "protected",
    "activity",
];

/// For Apple's own apps, whose IDs are the same everywhere.
const BUILT_IN: [(&str, &str); 12] = [
    ("calculator", "com.apple.calculator"),
    ("계산기", "com.apple.calculator"),
    ("clock", "com.apple.mobiletimer"),
    ("시계", "com.apple.mobiletimer"),
    ("maps", "com.apple.Maps"),
    ("지도", "com.apple.Maps"),
    ("safari", "com.apple.mobilesafari"),
    ("사파리", "com.apple.mobilesafari"),
    ("settings", "com.apple.Preferences"),
    ("설정", "com.apple.Preferences"),
    ("weather", "com.apple.weather"),
    ("날씨", "com.apple.weather"),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alias {
    /// A bundle ID, or the exact name of an app.
    App(String),
    /// A line for `ohand`, never for a shell.
    Command(String),
}

/// The owner's names come before the built-in ones.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Aliases(BTreeMap<String, Alias>);

/// Names also become file names, so they hold nothing special.
pub fn check_name(name: &str) -> Result<()> {
    let is_plain = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    if name.chars().count() > 40
        || !name.starts_with(char::is_alphanumeric)
        || !name.chars().all(is_plain)
    {
        return Err(Error::Invalid(
            "a name has up to 40 letters, digits, - and _, and begins with a letter or digit"
                .into(),
        ));
    }
    Ok(())
}

impl Aliases {
    pub fn load(dir: &Path) -> Result<Self> {
        match fs::read(dir.join(FILE)) {
            Ok(data) => serde_json::from_slice(&data)
                .map_err(|e| Error::Invalid(format!("{FILE} is damaged: {e}"))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        saved::replace(&dir.join(FILE), self)
    }

    pub fn add(&mut self, name: &str, alias: Alias) -> Result<()> {
        check_name(name)?;
        if let Alias::Command(line) = &alias {
            if OTHER_COMMANDS.contains(&name) || script::is_command(name) {
                return Err(Error::Invalid(format!("{name} is a command already")));
            }
            // Also keeps an alias from naming another one.
            script::command(line)?
                .ok_or_else(|| Error::Invalid("give a command, like \"swipe up\"".into()))?;
        }
        self.0.insert(name.into(), alias);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        self.0.remove(name).is_some()
    }

    /// The app that a name stands for, or the name itself.
    pub fn app(&self, name: &str) -> String {
        match self.0.get(name) {
            Some(Alias::App(app)) => app.clone(),
            _ => BUILT_IN
                .iter()
                .find(|(built_in, _)| *built_in == name)
                .map_or(name, |(_, app)| app)
                .into(),
        }
    }

    pub fn command(&self, name: &str) -> Option<&str> {
        match self.0.get(name) {
            Some(Alias::Command(line)) => Some(line),
            _ => None,
        }
    }

    /// Name, what it stands for, and whether it is built in.
    pub fn list(&self) -> Vec<(String, Alias, bool)> {
        let own = self.0.iter().map(|(n, a)| (n.clone(), a.clone(), false));
        let built_in = BUILT_IN
            .iter()
            .filter(|(name, _)| !matches!(self.0.get(*name), Some(Alias::App(_))))
            .map(|(name, app)| ((*name).into(), Alias::App((*app).into()), true));
        own.chain(built_in).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_names_win_and_only_ohand_commands_are_taken() {
        let mut aliases = Aliases::default();
        assert_eq!(aliases.app("계산기"), "com.apple.calculator");
        assert_eq!(aliases.app("Notes"), "Notes");
        let mine = Alias::App("com.example.mine".into());
        aliases.add("계산기", mine).unwrap();
        assert_eq!(aliases.app("계산기"), "com.example.mine");
        assert_eq!(aliases.list().iter().filter(|a| a.0 == "계산기").count(), 1);
        aliases
            .add("down", Alias::Command("swipe up".into()))
            .unwrap();
        assert_eq!(aliases.command("down"), Some("swipe up"));
        for line in ["down", "rm -r x", ""] {
            assert!(aliases.add("x", Alias::Command(line.into())).is_err());
        }
        for name in ["tap", "start", "serve", "resume"] {
            let line = Alias::Command("swipe up".into());
            assert!(aliases.add(name, line).is_err(), "{name}");
        }
        for name in ["", "../x", "a b", "-x", ".x"] {
            assert!(aliases.add(name, Alias::App("a.b".into())).is_err());
        }
    }
}
