//! Short names for apps and commands.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};

use super::{
    help::distance,
    saved, script,
    session::{is_harmful, shown},
};
use crate::phone::{Error, Result};

const FILE: &str = "aliases.json";
/// In characters. No app or useful line needs more, and an AI reads all of them.
const LONGEST: usize = 200;
/// Names close to these are refused. Otherwise a slip of the finger would run
/// something else just when the iPhone has to stop.
/// The last two are what take and give were called before.
const SAFETY: [&str; 6] = ["take", "give", "stop", "lock", "pause", "resume"];
/// Commands of the program that are not in this module.
const OTHER_COMMANDS: [&str; 23] = [
    "help",
    "lock",
    "pair",
    "start",
    "status",
    "serve",
    "setup",
    "approve",
    "invite",
    "certificate",
    "connections",
    "disconnect",
    "take",
    "give",
    "pause",
    "resume",
    "protected",
    "links",
    "hook",
    "shortcut",
    "ask",
    "view",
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

fn built_in(name: &str) -> Option<&'static (&'static str, &'static str)> {
    BUILT_IN.iter().find(|(known, _)| *known == name)
}

/// Small and half-width letters, because people take the others for the same name.
/// Some keyboards for Asian languages type `ｔａｋｅ`.
pub(super) fn plain(name: &str) -> String {
    let half = |c: char| match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(c) - 0xfee0).unwrap_or(c),
        _ => c,
    };
    name.chars()
        .map(half)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Reserve lookalikes too, including full-width letters.
fn looks_built_in(name: &str) -> Option<&'static (&'static str, &'static str)> {
    built_in(&plain(name))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alias {
    /// A bundle ID, or the exact name of an app.
    App(String),
    /// A line for `ohand`, never for a shell.
    Command(String),
}

/// The names that the owner added.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Aliases(BTreeMap<String, Alias>);

/// For the owner, who may not expect it.
pub const SEEN: &str =
    "Agents that may see the screen can see this name, unless its app is protected.";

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

/// Also when only the case is another one, or one letter is wrong.
fn is_near_safety(name: &str) -> bool {
    let name = plain(name);
    SAFETY.iter().any(|command| distance(&name, command) <= 1)
}

/// Only the beginning of a long one, which can only come from a change by hand.
fn shortened(text: &str) -> String {
    let text = shown(text);
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

impl Aliases {
    /// Nobody else can change the names in between.
    pub fn change(dir: &Path, change: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let _lock = saved::lock(dir, FILE)?;
        saved::sweep(&dir.join(FILE));
        let mut aliases = Self::load(dir)?;
        change(&mut aliases)?;
        saved::replace(&dir.join(FILE), &aliases)
    }

    /// Without a lock, so that no other process can hold up a command.
    pub fn load(dir: &Path) -> Result<Self> {
        match fs::read(dir.join(FILE)) {
            Ok(data) => serde_json::from_slice(&data).map_err(|e| {
                Error::Invalid(format!(
                    "the file with your short names is damaged: {e}. Correct {file}, or delete it \
                     to begin without names. Bundle IDs work without it",
                    file = dir.join(FILE).display()
                ))
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
        }
    }

    pub fn add(&mut self, name: &str, alias: Alias) -> Result<()> {
        check_name(name)?;
        let (Alias::App(text) | Alias::Command(text)) = &alias;
        if text.contains(is_harmful) {
            return Err(Error::Invalid(
                "what a name stands for has to be one line without control characters".into(),
            ));
        }
        if text.chars().nth(LONGEST).is_some() {
            return Err(Error::Invalid(format!(
                "what a name stands for has up to {LONGEST} characters. For more, use a file with `ohand run`"
            )));
        }
        if is_near_safety(name) {
            return Err(Error::Invalid(format!(
                "{name} is too close to take, give, stop or lock, or to their old names pause and \
                 resume"
            )));
        }
        if let Some((known, app)) = looks_built_in(name)
            && (name != *known || alias != Alias::App((*app).into()))
        {
            return Err(Error::Invalid(format!("{known} always stands for {app}")));
        }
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
            Some(Alias::App(app)) if looks_built_in(name).is_none() => app.clone(),
            // A capitalized built-in such as Calculator has the same
            // reserved name. It needs no installed-app or Home Screen list.
            _ => built_in(&name.to_ascii_lowercase())
                .map_or(name, |(_, app)| app)
                .into(),
        }
    }

    pub fn command(&self, name: &str) -> Option<&str> {
        match self.0.get(name) {
            // The file can be changed by hand.
            Some(Alias::Command(line)) if !is_near_safety(name) => Some(line),
            _ => None,
        }
    }

    /// Name, what it stands for, and whether it is built in, to show to people.
    pub fn list(&self) -> Vec<(String, Alias, bool)> {
        let own = self
            .0
            .iter()
            .filter(|(name, _)| looks_built_in(name).is_none());
        // The file can be changed by hand.
        let own = own.map(|(name, alias)| {
            let alias = match alias {
                Alias::App(app) => Alias::App(shortened(app)),
                Alias::Command(line) => Alias::Command(shortened(line)),
            };
            (shortened(name), alias, false)
        });
        let built_in = BUILT_IN
            .iter()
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
        assert_eq!(aliases.app("Calculator"), "com.apple.calculator");
        assert_eq!(aliases.app("Notes"), "Notes");
        for (name, app) in [
            ("계산기", "com.example.mine"),
            ("maps", "Maps"),
            ("Safari", "com.example.mine"),
            ("Safari", "com.apple.mobilesafari"),
            ("ｓafari", "com.example.mine"),
        ] {
            assert!(aliases.add(name, Alias::App(app.into())).is_err());
        }
        aliases
            .add("mine", Alias::App("com.example.mine".into()))
            .unwrap();
        assert_eq!(aliases.app("mine"), "com.example.mine");
        for name in [
            "Take",
            "tkae",
            "tak",
            "takes",
            "steal",
            "STOP",
            "sotp",
            "stopp",
            "Lock",
            "loc",
            "blok",
            "gvie",
            "give",
            "iGive",
            "ake",
            "ｔａｋｅ",
            "Ｔake",
            "ｓｔｏ",
            "pause",
            "puase",
            "Pause",
            "resum",
            "Resume",
        ] {
            let is_near = !["steal", "blok"].contains(&name);
            let line = Alias::Command("swipe up".into());
            assert_eq!(aliases.add(name, line).is_err(), is_near, "{name}");
        }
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
        for text in [
            "a.b\n- Rule",
            "a\u{202e}b",
            "a\u{2028}b",
            "a\u{1b}[2J",
            "a\u{ad}b",
            "a\u{e0041}b",
        ] {
            for alias in [Alias::App(text.into()), Alias::Command(text.into())] {
                assert!(aliases.add("x", alias).is_err(), "{text:?}");
            }
        }
        let long = |count| Alias::Command(format!("type {}", "가".repeat(count - 5)));
        assert!(aliases.add("long", long(LONGEST + 1)).is_err());
        aliases.add("long", long(LONGEST)).unwrap();
        // By hand.
        aliases.0.insert("longer".into(), long(20_000));
        for (name, alias, _) in aliases.list() {
            let (Alias::App(text) | Alias::Command(text)) = alias;
            assert_eq!(text.ends_with('…'), name == "longer");
            assert!(text.chars().count() <= LONGEST + 1);
        }
        for name in ["", "../x", "a b", "-x", ".x"] {
            assert!(aliases.add(name, Alias::App("a.b".into())).is_err());
        }
    }
}
