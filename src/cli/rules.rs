//! The owner's rules: pausing, protected apps, and what to do when the iPhone
//! does not say which app is in front.
//!
//! They are in the file that `ohand serve` and its commands use, so one `pause`
//! stops both. This only reads it. When it cannot be read, nothing is allowed.

use std::{collections::BTreeSet, io::ErrorKind, path::PathBuf};

use serde::Deserialize;

use super::answer::Why;

const VERSION: u32 = 1;

/// Protected while there is no file. The server branch has the same list in
/// `serve::state`, which replaces this one when both are merged.
const RECOMMENDED: &[&str] = &[
    // Passwords and settings
    "com.apple.Passwords",
    "com.apple.Preferences",
    "com.1password.1password",
    "com.8bit.bitwarden",
    "com.dashlane.dashlanephonefinal",
    "com.keepassium.ios",
    "com.keepassium.ios.pro",
    "com.lastpass.ilastpass",
    "me.proton.pass.ios",
    // Sign-in codes and identity
    "com.authy",
    "com.bitwarden.authenticator",
    "com.duosecurity.DuoMobile",
    "com.google.Authenticator",
    "com.kt.ktauth",
    "com.lastpass.authenticator",
    "com.microsoft.azureauthenticator",
    "com.sktelecom.tauth",
    "kr.go.mobileid",
    "me.proton.authenticator",
    // Money
    "com.apple.Passbook",
    "com.bankofamerica.BofA",
    "com.chase",
    "com.hanabank.oqf",
    "com.ibk.ios.ionebank",
    "com.kakaobank.channel",
    "com.kakaopay.payapp.store",
    "com.kbankwith.smartbank",
    "com.kbstar.kbbank",
    "com.naverfin.payapp",
    "com.nonghyup.newsmartbanking",
    "com.revolut.revolut",
    "com.shinhan.sbank",
    "com.squareup.cash",
    "com.vilcsak.bitcoin2",
    "com.vivarepublica.cash",
    "com.wf.mobilebanking",
    "com.wooribank.smart.npib",
    "com.yourcompany.PPClient",
    "net.kortina.labs.Venmo",
];

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Policy {
    version: u32,
    pub paused: bool,
    #[serde(default)]
    pub trust_captures: bool,
    protected: BTreeSet<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            version: VERSION,
            paused: false,
            trust_captures: false,
            protected: RECOMMENDED.iter().map(|id| (*id).to_owned()).collect(),
        }
    }
}

impl Policy {
    pub fn protected(&self) -> Vec<String> {
        self.protected.iter().cloned().collect()
    }

    pub fn protects(&self, bundle_id: &str) -> bool {
        self.protected
            .iter()
            .any(|id| id.eq_ignore_ascii_case(bundle_id))
    }
}

/// Reads the rules anew each time, so that a change counts at once.
#[derive(Debug, Clone)]
pub struct Rules {
    file: PathBuf,
}

impl Rules {
    pub fn in_folder(dir: PathBuf) -> Self {
        Self {
            file: dir.join("state.json"),
        }
    }

    pub fn read(&self) -> Result<Policy, Why> {
        let data = match std::fs::read(&self.file) {
            Ok(data) => data,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Policy::default()),
            Err(e) => return Err(broken(&e.to_string())),
        };
        let policy: Policy = serde_json::from_slice(&data).map_err(|_| broken("it is damaged"))?;
        if policy.version != VERSION {
            return Err(broken("it is from another version of ohand"));
        }
        Ok(policy)
    }

    /// The rules, unless the owner paused control.
    pub fn permit(&self) -> Result<Policy, Why> {
        let policy = self.read()?;
        if policy.paused {
            return Err(Why::new("paused", "the owner paused control"));
        }
        Ok(policy)
    }
}

fn broken(why: &str) -> Why {
    Why::new(
        "rules_unreadable",
        format!(
            "nothing is allowed, because the file with the owner's rules cannot be read: {why}"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_file_means_the_defaults() {
        let dir = std::env::temp_dir().join(format!("ohand-rules-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let rules = Rules::in_folder(dir.clone());
        let policy = rules.permit().unwrap();
        assert!(policy.protects("com.apple.passbook"));
        assert!(!policy.protects("com.apple.calculator"));

        let write = |text: &str| std::fs::write(dir.join("state.json"), text).unwrap();
        // What the server writes, with parts that do not matter here.
        write(r#"{"version":1,"paused":false,"protected":["com.example.bank"],"clients":{}}"#);
        let policy = rules.permit().unwrap();
        assert!(policy.protects("com.example.bank") && !policy.protects("com.apple.Passbook"));
        write(r#"{"version":1,"paused":true,"protected":[]}"#);
        assert_eq!(rules.permit().unwrap_err().code, "paused");
        for bad in ["", "{}", r#"{"version":2,"paused":false,"protected":[]}"#] {
            write(bad);
            assert_eq!(rules.permit().unwrap_err().code, "rules_unreadable");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
