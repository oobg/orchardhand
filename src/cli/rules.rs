//! The owner's rules: who has control, protected apps, and what to do when the iPhone
//! does not say which app is in front.
//!
//! They are in the file that `ohand serve` and its commands use, so one `ohand take`
//! stops both. This only reads it. When it cannot be read, nothing is allowed.

use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash, Hasher},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use super::{answer::Why, reason::Code};
use crate::{
    app_link::{self, Checked, Refused},
    serve::state::{Marks, State, Store, has, is_guided},
};

const VERSION: u32 = 1;

// A local check stops at the owner's rules. It never creates a guide lease.
const CHECK_TARGET: &str = "give a link or the bundle ID of Settings for a check";
const GUIDE_NEEDED: &str = "the owner must allow guidance first. Only the owner changes settings";
const GUIDE_UNCHECKED: &str = "only the owner changes settings. The iPhone and the rows available for guidance were not checked";
pub(crate) const LINK_UNCHECKED: &str =
    "the iPhone was not checked. Only the app can show whether it opens the link";

pub(crate) fn check_guide(app: &str, may_open: bool) -> Result<&'static str, Why> {
    if !app.eq_ignore_ascii_case(crate::serve::state::SETTINGS) {
        return Err(Why::new(Code::Invalid, CHECK_TARGET));
    }
    if !may_open {
        return Err(Why::new(Code::Protected, GUIDE_NEEDED));
    }
    Ok(GUIDE_UNCHECKED)
}

pub const NO_LINK: &str = "the owner protects this app, and it may only be opened without a link";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Policy {
    version: u32,
    pub paused: bool,
    /// How often the owner took control.
    #[serde(default)]
    pauses: u64,
    #[serde(default)]
    counted: BTreeSet<String>,
    protected: BTreeSet<String>,
    /// Those of them that may be opened.
    #[serde(default)]
    guided: BTreeSet<String>,
    /// Identifies one Settings guide grant. Legacy grants have no identifier.
    #[serde(default)]
    guide_epoch: Option<[u8; 16]>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            version: VERSION,
            paused: false,
            pauses: 0,
            counted: BTreeSet::new(),
            protected: State::default().protected,
            guided: BTreeSet::new(),
            guide_epoch: None,
        }
    }
}

#[derive(Clone, Copy, serde::Serialize, Deserialize)]
pub struct GuideLease {
    epoch: Option<[u8; 16]>,
    focus: Option<super::labs::FocusStamp>,
}

impl GuideLease {
    pub(super) fn check_focus(&self, rules: &Rules) -> Result<(), Why> {
        if self.focus.is_none() {
            return Err(Why::new(Code::Protected, "focus access required"));
        }
        self.check(rules)
    }

    pub fn check(&self, rules: &Rules) -> Result<(), Why> {
        let policy = rules.permit()?;
        let settings = crate::serve::state::SETTINGS;
        if self.epoch != policy.guide_epoch
            || !policy.protects(settings)
            || !policy.may_open(settings)
        {
            return Err(Why::new(Code::Protected, "Settings guide access ended"));
        }
        if self.focus.is_some() && self.focus != super::labs::focus_stamp(rules.folder()) {
            return Err(Why::new(Code::Protected, "focus access ended"));
        }
        Ok(())
    }
}

impl Policy {
    pub(super) fn wait_start(
        &self,
        dir: &Path,
        guide: bool,
        focus: bool,
    ) -> Result<(u64, GuideLease), Why> {
        let settings = crate::serve::state::SETTINGS;
        if guide && !(self.protects(settings) && self.may_open(settings)) {
            return Err(Why::new(
                Code::Protected,
                "Settings guide access is required",
            ));
        }
        let focus = if focus {
            Some(
                super::labs::focus_stamp(dir)
                    .ok_or_else(|| Why::new(Code::Invalid, "the focus experiment is off"))?,
            )
        } else {
            None
        };
        Ok((
            self.pauses,
            GuideLease {
                epoch: self.guide_epoch,
                focus,
            },
        ))
    }

    pub fn protected(&self) -> Vec<String> {
        self.protected.iter().cloned().collect()
    }

    /// The protected apps, but for those that may be opened.
    pub fn closed(&self) -> Vec<String> {
        let closed = self.protected.iter().filter(|id| !self.may_open(id));
        closed.cloned().collect()
    }

    /// Changes whenever the owner takes control or protects other apps. `None` while the
    /// owner has control. Only to compare within one process.
    pub fn stamp(&self) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        (self.pauses, &self.protected, &self.guided).hash(&mut hasher);
        (!self.paused).then(|| hasher.finish())
    }

    /// Whether apps are protected that were not `before`, or can no longer be opened.
    pub fn protects_more_than(&self, before: &Self) -> bool {
        let is_closed = |id: &String| before.may_open(id) && !self.may_open(id);
        !self.protected.is_subset(&before.protected) || self.protected.iter().any(is_closed)
    }

    pub fn protects(&self, bundle_id: &str) -> bool {
        has(&self.protected, bundle_id)
    }

    /// For a protected app that is all that is allowed, and only Settings can be one.
    pub fn may_open(&self, bundle_id: &str) -> bool {
        !self.protects(bundle_id) || is_guided(&self.guided, bundle_id)
    }

    /// What a link does in an app is more than opening it.
    pub fn may_follow_links(&self, bundle_id: &str) -> bool {
        !self.protects(bundle_id)
    }
}

/// Reads the rules anew each time, so that a change counts at once.
#[derive(Debug, Clone)]
pub struct Rules {
    file: PathBuf,
    /// What [`Rules::arrive`] said when the current request came.
    asked: Option<u64>,
}

impl Rules {
    pub fn in_folder(dir: PathBuf) -> Self {
        Self {
            file: dir.join("state.json"),
            asked: None,
        }
    }

    /// How often the owner took control, and whether the owner has it now.
    pub fn takes(&self) -> Result<(u64, bool), Why> {
        self.read().map(|policy| (policy.pauses, policy.paused))
    }

    /// Whether a request may come in now, and how often the owner took control before
    /// it did.
    pub fn arrive(&self) -> Result<u64, Why> {
        let policy = Self {
            asked: None,
            ..self.clone()
        };
        policy.permit().map(|policy| policy.pauses)
    }

    /// From now on, refuses when the owner took control after that, even if control goes
    /// on again.
    pub fn asked_at(&mut self, pauses: u64) {
        self.asked = Some(pauses);
    }

    /// Checks a link from an agent. `app` has to be the bundle ID.
    pub fn check_link(&self, app: &str, link: &str) -> Result<Checked, Why> {
        if !self.permit()?.may_follow_links(app) {
            return Err(Why::new(Code::Protected, NO_LINK));
        }
        let allowed = app_link::saved::read(self.folder());
        allowed
            .and_then(|allowed| app_link::check(app, link, &allowed))
            .map_err(|refused| {
                let code = match refused {
                    Refused::App | Refused::Link | Refused::Scheme => Code::Invalid,
                    _ => Code::LinkNotAllowed,
                };
                Why::new(code, refused.to_string())
            })
    }

    /// The folder that the rules are in.
    pub fn folder(&self) -> &Path {
        self.file.parent().unwrap_or(Path::new(""))
    }

    pub fn read(&self) -> Result<Policy, Why> {
        // Before the file, see there.
        let marks = Marks::read(self.folder()).map_err(|e| broken(&e.to_string()))?;
        let mut policy = self.read_file()?;
        policy.paused |= marks.are_there();
        policy.pauses = marks.add_to(policy.pauses, &policy.counted);
        Ok(policy)
    }

    fn read_file(&self) -> Result<Policy, Why> {
        let read = std::fs::read(&self.file).or_else(|e| Store::check_missing(self.folder(), e));
        let data = match read {
            Ok(data) => data,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Policy::default()),
            Err(e) => return Err(broken(&e.to_string())),
        };
        let policy: Policy = serde_json::from_slice(&data).map_err(|_| broken("it is damaged"))?;
        if policy.version != VERSION {
            return Err(broken("it is from another version of ohand"));
        }
        // What stops the server has to stop the commands too, also when the
        // damage is in a part that only the server needs.
        serde_json::from_slice::<State>(&data).map_err(|_| broken("it is damaged"))?;
        Ok(policy)
    }

    /// The rules, unless the owner has control.
    pub fn permit(&self) -> Result<Policy, Why> {
        let policy = self.read()?;
        if policy.paused {
            return Err(Why::new(
                Code::TakenOver,
                "the owner has control. Only the owner returns it, with `ohand give`",
            ));
        }
        if self.asked.is_some_and(|asked| asked != policy.pauses) {
            return Err(Why::new(
                Code::TakenOver,
                "the owner took control after this was asked for. Look again before you go on",
            ));
        }
        Ok(policy)
    }
}

fn broken(why: &str) -> Why {
    Why::new(
        Code::RulesUnreadable,
        format!(
            "nothing is allowed, because the file with the owner's rules cannot be read: {why}"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::state::SETTINGS;

    #[test]
    fn only_a_missing_file_means_the_defaults() {
        let dir = std::env::temp_dir().join(format!("ohand-rules-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let rules = Rules::in_folder(dir.clone());
        let policy = rules.permit().unwrap();
        assert!(policy.protects("com.apple.passbook"));
        assert!(!policy.protects("com.apple.calculator"));

        let write = |text: &str| std::fs::write(dir.join("state.json"), text).unwrap();
        let mut state = State::default();
        state.protected = ["com.example.bank".into(), SETTINGS.into()].into();
        let good = serde_json::to_string(&state).unwrap();
        write(&good);
        let policy = rules.permit().unwrap();
        assert!(policy.protects("com.example.bank") && !policy.protects("com.apple.Passbook"));
        let mut guided = state.clone();
        guided.guide("com.example.bank");
        guided.guide(SETTINGS);
        write(&serde_json::to_string(&guided).unwrap());
        let open = rules.permit().unwrap();
        assert!(open.protects(SETTINGS) && open.may_open("com.apple.preferences"));
        assert!(!open.may_follow_links(SETTINGS));
        // No other app, whatever the file says.
        assert!(open.protects("com.example.bank") && !open.may_open("com.example.bank"));
        assert!(open.may_follow_links("com.apple.calculator"));
        // Whoever began while it could be opened has to stop.
        assert!(policy.protects_more_than(&open) && !open.protects_more_than(&policy));
        assert_ne!(policy.stamp(), open.stamp());
        state.take();
        write(&serde_json::to_string(&state).unwrap());
        assert_eq!(rules.permit().unwrap_err().code, "taken_over");
        for bad in [
            "",
            "{}",
            // Without the parts for the server.
            r#"{"version":1,"paused":false,"protected":[]}"#,
            &good.replace("\"version\":1", "\"version\":2"),
        ] {
            write(bad);
            assert_eq!(rules.permit().unwrap_err().code, "rules_unreadable");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
