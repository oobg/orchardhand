//! Features to try before they are finished. All are off until the owner turns
//! one on with `ohand labs on`, and no tool for agents may offer that.
//!
//! **Nothing that skips a check can be a lab**: not the one for protected apps, for
//! `ohand take`, for the app switcher, for approvals or for `unknown`. They do not ask
//! here, and must not start to.

use std::{collections::BTreeSet, fs, io, path::Path};

use super::saved;
use crate::{
    phone::{Error, Result},
    plain,
};

const FILE: &str = "labs.json";

pub struct Lab {
    pub name: &'static str,
    /// One line: what it does.
    pub about: &'static str,
    /// One line: what is known not to work.
    pub problems: &'static str,
    /// The issue that says what it needs to leave the labs.
    pub issue: u32,
}

/// `ohand focus`.
pub const FOCUS: Lab = Lab {
    name: "focus",
    about: "`ohand focus --name` asks the iPhone to focus on an element without pressing it.",
    problems: "In Calculator, ohand reported `sent`, but four checks found no green border. The first was about 1.9 seconds \
               after the reply, so a brief border could have been missed. Settings, VoiceOver and finger input \
               remain untested on a real iPhone.",
    issue: 31,
};

pub const ALL: &[Lab] = &[FOCUS];

/// The one question that the code of a lab asks, in one place. When in doubt, it
/// is off.
pub fn is_on(dir: &Path, lab: &Lab) -> bool {
    load(dir).is_ok_and(|on| on.contains(lab.name))
}

/// The only current lab. The writer replaces the file or removes it on disable.
/// Keep the identity and timestamp together with the enabled bit from the same file.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FocusStamp {
    modified: std::time::SystemTime,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    device: u64,
}

pub(super) fn focus_stamp(dir: &Path) -> Option<FocusStamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let file = fs::File::open(dir.join(FILE)).ok()?;
    let meta = file.metadata().ok()?;
    let on: BTreeSet<String> = serde_json::from_reader(file).ok()?;
    on.contains(FOCUS.name).then_some(FocusStamp {
        modified: meta.modified().ok()?,
        #[cfg(unix)]
        inode: meta.ino(),
        #[cfg(unix)]
        device: meta.dev(),
    })
}

/// The labs that one command used, for its result, its event and the history. A lab asks here
/// and not [`is_on`] at the place where it does something else than without it, so that one
/// that is only turned on is not named.
#[derive(Debug, Default)]
pub struct Used(BTreeSet<&'static str>);

impl Used {
    pub fn tries(&mut self, dir: &Path, lab: &Lab) -> bool {
        let is_on = is_on(dir, lab);
        if is_on {
            self.0.insert(lab.name);
        }
        is_on
    }

    /// The names, and begins again.
    pub fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.0)
            .into_iter()
            .map(String::from)
            .collect()
    }
}

/// What the owner turned on, also when this version does not have it any more.
fn load(dir: &Path) -> Result<BTreeSet<String>> {
    match fs::read(dir.join(FILE)) {
        Ok(data) => serde_json::from_slice(&data).map_err(|_| {
            Error::Invalid(format!(
                "{FILE} is damaged, so every lab is off; delete it to start over"
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    }
}

/// Turning the last one off also removes the file.
pub fn switch(dir: &Path, all: &[Lab], name: &str, on: bool) -> Result<()> {
    let file = dir.join(FILE);
    let _lock = saved::lock(dir, FILE)?;
    saved::sweep(&file);
    let mut chosen = load(dir)?;
    let is_known = all.iter().any(|lab| lab.name == name);
    // One that is gone can still be turned off.
    if !is_known && (on || !chosen.contains(name)) {
        return Err(Error::Invalid(
            "there is no such lab; `ohand labs` lists them".into(),
        ));
    }
    if on && chosen.contains(name) {
        return Ok(());
    }
    if on {
        chosen.insert(name.into());
    } else {
        chosen.remove(name);
    }
    if chosen.is_empty() {
        return match fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(Error::Invalid(format!("cannot save {FILE}: {e}")))
            }
            _ => Ok(()),
        };
    }
    saved::replace(&file, &chosen)
}

/// For people.
pub fn describe(dir: &Path, all: &[Lab]) -> Result<String> {
    if all.is_empty() {
        return Ok("There is nothing to try in this version.".into());
    }
    let on = load(dir)?;
    let lines = all.iter().map(|lab| {
        let state = if on.contains(lab.name) { "on" } else { "off" };
        let gap = plain::gap();
        format!(
            "{}{gap}{state}{gap}{}{gap}Known problems: {}{gap}(issue #{})",
            lab.name, lab.about, lab.problems, lab.issue
        )
    });
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_reference_lists_the_labs() {
        let row = include_str!("../../docs/reference/commands.md")
            .lines()
            .find(|line| line.starts_with("| `labs "))
            .unwrap();
        for lab in ALL {
            assert!(row.contains(&format!("`{}`", lab.name)), "{row}");
        }
    }

    const TWO: &[Lab] = &[
        Lab {
            name: "one",
            about: "Does something.",
            problems: "It is slow.",
            issue: 1,
        },
        Lab {
            name: "two",
            about: "Does more.",
            problems: "None known.",
            issue: 2,
        },
    ];

    #[test]
    fn a_lab_is_off_until_it_is_turned_on_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("ohand-labs-{}", uuid::Uuid::new_v4()));
        let is = || TWO.iter().map(|lab| is_on(&dir, lab)).collect::<Vec<_>>();
        assert_eq!(is(), [false, false]);
        switch(&dir, TWO, "one", true).unwrap();
        assert_eq!(is(), [true, false]);
        let text = describe(&dir, TWO).unwrap();
        assert!(text.contains("one  on") && text.contains("two  off"));
        assert!(text.contains("It is slow."));
        assert!(switch(&dir, TWO, "three", true).is_err());

        // Only what was asked for and is on counts as used, and only once.
        let mut used = Used::default();
        for (lab, is_on) in [(&TWO[0], true), (&TWO[0], true), (&TWO[1], false)] {
            assert_eq!(used.tries(&dir, lab), is_on);
        }
        assert_eq!(used.take(), ["one"]);
        assert!(used.take().is_empty());

        // A version without it can turn it off, but not on.
        switch(&dir, &[], "one", false).unwrap();
        assert!(!dir.join(FILE).exists());
        assert!(switch(&dir, &[], "one", true).is_err());

        // Two at once do not lose each other's choice.
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let labs: Vec<Lab> = names.iter().map(|name| Lab { name, ..TWO[0] }).collect();
        std::thread::scope(|scope| {
            for name in names {
                scope.spawn(|| switch(&dir, &labs, name, true).unwrap());
            }
        });
        assert!(labs.iter().all(|lab| is_on(&dir, lab)));

        fs::write(dir.join(FILE), "damaged").unwrap();
        assert_eq!(is(), [false, false]);
        assert!(switch(&dir, TWO, "one", true).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
