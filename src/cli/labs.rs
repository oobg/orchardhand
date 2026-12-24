//! Features to try before they are finished. All are off until the owner turns
//! one on with `ohand labs on`, and no tool for agents may offer that.
//!
//! **A lab never loosens a rule.** Protected apps, approvals, taking control and
//! `unknown` do not ask here, and must not start to.

use std::{collections::BTreeSet, fs, io, path::Path};

use super::saved;
use crate::phone::{Error, Result};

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

/// Empty until the first one is ready to try.
pub const ALL: &[Lab] = &[];

/// The one question that the code of a lab asks, in one place. When in doubt, it
/// is off.
pub fn is_on(dir: &Path, lab: &Lab) -> bool {
    load(dir).is_ok_and(|on| on.contains(lab.name))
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
    let mut chosen = load(dir)?;
    let is_known = all.iter().any(|lab| lab.name == name);
    // One that is gone can still be turned off.
    if !is_known && (on || !chosen.contains(name)) {
        return Err(Error::Invalid(
            "there is no such lab; `ohand labs` lists them".into(),
        ));
    }
    if on {
        chosen.insert(name.into());
    } else {
        chosen.remove(name);
    }
    let file = dir.join(FILE);
    let failed = |e: io::Error| Error::Invalid(format!("cannot save {FILE}: {e}"));
    if chosen.is_empty() {
        return match fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(e)),
            _ => Ok(()),
        };
    }
    let save = || {
        saved::secure(dir)?;
        let new = dir.join("labs.new");
        saved::write_private(&new, &serde_json::to_vec(&chosen)?)?;
        fs::rename(new, file)
    };
    save().map_err(failed)
}

/// For people.
pub fn describe(dir: &Path, all: &[Lab]) -> Result<String> {
    if all.is_empty() {
        return Ok("There is nothing to try in this version.".into());
    }
    let on = load(dir)?;
    let lines = all.iter().map(|lab| {
        let state = if on.contains(lab.name) { "on" } else { "off" };
        format!(
            "{}  {state}  {}  Known problems: {}  (issue #{})",
            lab.name, lab.about, lab.problems, lab.issue
        )
    });
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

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

        // A version without it can turn it off, but not on.
        switch(&dir, &[], "one", false).unwrap();
        assert!(!dir.join(FILE).exists());
        assert!(switch(&dir, &[], "one", true).is_err());

        fs::write(dir.join(FILE), "damaged").unwrap();
        assert_eq!(is(), [false, false]);
        assert!(switch(&dir, TWO, "one", true).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
