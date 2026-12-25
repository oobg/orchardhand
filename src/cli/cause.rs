//! Why the iPhone cannot be reached, in one list for the words of `ohand status`,
//! the last failure and the docs.
//!
//! The way to the iPhone passes several modules, and each one says in its own words
//! what went wrong. Those words are turned into a cause here. What fits nothing is
//! called unknown, never guessed.

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{
    saved,
    way::{Peer, Way},
};
use crate::control::APPS_SILENT;

macro_rules! causes {
    ($($name:ident $code:literal $means:literal $next:literal;)*) => {
        /// For programs. The words stay the same between versions.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Cause { $(#[serde(rename = $code)] $name,)* }

        impl Cause {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$name => $code,)* }
            }

            pub fn means(self) -> &'static str {
                match self { $(Self::$name => $means,)* }
            }

            /// One sentence.
            pub fn next(self) -> &'static str {
                match self { $(Self::$name => $next,)* }
            }
        }
    };
}

causes! {
    NoTailscale "no_tailscale"
        "Tailscale is not running on this computer."
        "Turn on Tailscale on this computer and try again.";
    NotInTailnet "not_in_tailnet"
        "No device in your tailnet has the saved address. It may have changed."
        "Read the address in the Tailscale app of the iPhone and save it with `ohand use`.";
    Offline "iphone_offline"
        "Tailscale says that the iPhone is offline."
        "Wake the iPhone and check in its Tailscale app that it is connected.";
    Refused "connection_refused"
        "The iPhone refuses new connections. It does so on cellular data, and maybe also after a restart until it was unlocked."
        "Connect the iPhone to Wi-Fi, unlock it once and try again.";
    NoAnswer "no_answer"
        "The iPhone did not answer in time. It may be asleep, off, or without a network."
        "Wake the iPhone, unlock it and try again.";
    Lost "connection_lost"
        "There was a connection, and it broke."
        "Run any command to connect again.";
    Proxy "proxy_failed"
        "The proxy did not connect to the iPhone."
        "Check that the proxy runs and allows connections to the iPhone.";
    Tunnel "tunnel_blocked"
        "The first connection worked, but not the second one, for the tunnel. Often a firewall or a proxy is on the way."
        "Allow it there, or run `ohand serve` on another computer in your tailnet.";
    OtherDevice "other_device"
        "Whatever answered did not prove that it is your iPhone."
        "Check the saved address, and do not pair again because of this.";
    PairingRefused "pairing_refused"
        "The iPhone refused this pairing."
        "Only if you removed the pairing on the iPhone, pair again with `ohand pair`.";
    PairingFile "pairing_file"
        "The pairing file is missing, damaged, too old, or open to other users."
        "Do what the message says about the pairing file.";
    DeveloperMode "developer_mode_off"
        "Developer Mode is off on the iPhone."
        "Turn on Developer Mode in Settings > Privacy & Security on the iPhone.";
    Locked "locked"
        "The iPhone is locked."
        "Ask the owner to unlock it, because ohand never does.";
    AppsSilent "apps_silent"
        "The iPhone answers, but not when it is asked for its apps or to open one."
        "Ask the owner to restart the iPhone and unlock it once, which helped the one time that this was seen.";
    DeveloperImage "developer_image"
        "The developer services of the iPhone did not start."
        "Keep the iPhone unlocked and try again, and restart it if that does not help.";
    Preparing "preparing"
        "The developer services are being started, as after every restart."
        "Keep the iPhone unlocked and ask again in a minute.";
    Connecting "connecting"
        "The connection is being made."
        "Ask again in a few seconds.";
    InUse "in_use"
        "Another request is running, or another ohand has the iPhone."
        "Wait until it is done, or stop it.";
    NoCable "no_cable"
        "No iPhone was saved, and there is not exactly one on the cable."
        "Connect one iPhone by cable, or save one with `ohand use`.";
    Unknown "unknown"
        "Nobody can tell why. The message says which step failed."
        "Do what the message says, or run `ohand stop` and then `ohand status --verbose` to see the last step.";
}

impl Cause {
    /// From what the way to the iPhone said. The first match counts, so what is
    /// more exact comes first.
    pub fn of(message: &str) -> Self {
        const WORDS: &[(&str, Cause)] = &[
            ("another ohand", Cause::InUse),
            ("in use right now", Cause::InUse),
            ("a connection to another iPhone", Cause::InUse),
            (APPS_SILENT, Cause::AppsSilent),
            ("Tailscale is not running here", Cause::NoTailscale),
            ("is not the iPhone that was paired", Cause::OtherDevice),
            ("before it proved that it is your", Cause::OtherDevice),
            ("this pairing was refused", Cause::PairingRefused),
            ("refused the pairing", Cause::PairingRefused),
            ("the pairing file:", Cause::PairingFile),
            ("the pairing file.", Cause::PairingFile),
            ("this pairing file", Cause::PairingFile),
            ("the pairing file is not a file", Cause::PairingFile),
            ("the first connection worked", Cause::Tunnel),
            ("the tunnel", Cause::Tunnel),
            ("turn on Developer Mode", Cause::DeveloperMode),
            ("Developer Mode is off", Cause::DeveloperMode),
            ("The iPhone is locked", Cause::Locked),
            ("the iPhone is locked", Cause::Locked),
            ("stayed locked", Cause::Locked),
            ("Mounting Apple's", Cause::Preparing),
            ("Asking Apple", Cause::Preparing),
            ("developer disk image", Cause::DeveloperImage),
            ("developer services", Cause::DeveloperImage),
            ("failed while", Cause::DeveloperImage),
            ("did not answer while", Cause::DeveloperImage),
            ("by cable", Cause::NoCable),
            ("usbmuxd is not running", Cause::NoCable),
            // The proxy's own words about the iPhone.
            ("the iPhone refused the connection", Cause::Refused),
            ("the iPhone is unreachable", Cause::NoAnswer),
            ("the iPhone did not answer", Cause::NoAnswer),
            ("the proxy did not connect", Cause::Proxy),
            ("the connection was lost", Cause::Lost),
            ("connection refused", Cause::Refused),
            ("did not answer", Cause::NoAnswer),
            ("stopped answering", Cause::NoAnswer),
            ("timed out", Cause::NoAnswer),
            ("unreachable", Cause::NoAnswer),
        ];
        if message == "connecting" {
            return Self::Connecting;
        }
        let known = WORDS.iter().find(|(words, _)| message.contains(words));
        known.map_or(Self::Unknown, |(_, cause)| *cause)
    }

    /// The rest only means to wait.
    pub fn is_failure(self) -> bool {
        !matches!(self, Self::Preparing | Self::Connecting | Self::InUse)
    }

    /// When nobody answered, Tailscale can know more about the iPhone.
    pub fn with(self, way: &Way) -> Self {
        match (self, way.peer) {
            (Self::Refused | Self::NoAnswer | Self::Lost, Peer::Missing) => Self::NotInTailnet,
            (Self::NoAnswer | Self::Lost, Peer::Offline) => Self::Offline,
            _ => self,
        }
    }
}

const FILE: &str = "last-failure.json";

/// The last time that the iPhone could not be reached, or was lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastFailure {
    pub code: Cause,
    /// In seconds since 1970.
    pub at: u64,
}

impl LastFailure {
    pub fn load(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(dir.join(FILE)).ok()?).ok()
    }

    /// Only the kind and the time, never the message. Without it, `ohand status`
    /// only knows less.
    pub fn note(dir: &Path, code: Cause) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let at = now.unwrap_or_default().as_secs();
        let _ = saved::replace(&dir.join(FILE), &Self { code, at });
    }

    /// For another iPhone it would be wrong.
    pub fn forget(dir: &Path) {
        let _ = fs::remove_file(dir.join(FILE));
    }

    pub fn age(self) -> Duration {
        // Anything can be in the file.
        let then = UNIX_EPOCH.checked_add(Duration::from_secs(self.at));
        then.and_then(|then| SystemTime::now().duration_since(then).ok())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cause_has_one_next_step() {
        for cause in Cause::ALL {
            let next = cause.next();
            assert!(next.ends_with('.') && !next.contains(". "), "{next}");
            let json = serde_json::to_value(cause).unwrap();
            assert_eq!(json, cause.as_str());
        }
    }

    #[test]
    fn the_more_exact_words_count() {
        for (said, cause) in [
            ("connecting to port 1: connection refused", Cause::Refused),
            (
                "connecting to port 1: timed out. After a restart, unlock the iPhone once. On \
                 cellular data iOS refuses new connections, so it may need Wi-Fi",
                Cause::NoAnswer,
            ),
            (
                "the proxy did not connect to port 1: Connection refused (os error 61)",
                Cause::Proxy,
            ),
            (
                "the proxy did not connect to port 1: the iPhone refused the connection",
                Cause::Refused,
            ),
            (
                "the first connection worked, but not the second one, for the tunnel: the proxy \
                 did not connect to port 2: timed out",
                Cause::Tunnel,
            ),
            (
                "encrypting the tunnel on port 2: it did not answer in time",
                Cause::Tunnel,
            ),
            ("the connection was lost: timed out", Cause::Lost),
            ("connecting", Cause::Connecting),
            (APPS_SILENT, Cause::AppsSilent),
            ("something new", Cause::Unknown),
        ] {
            assert_eq!(Cause::of(said), cause, "{said}");
        }
    }

    #[test]
    fn a_time_that_cannot_be_does_no_harm() {
        let code = Cause::Lost;
        for at in [u64::MAX, i64::MAX as u64, 0] {
            LastFailure { code, at }.age();
        }
        assert_eq!(LastFailure { code, at: u64::MAX }.age(), Duration::ZERO);
    }

    #[test]
    fn tailscale_only_explains_silence() {
        let missing = Way {
            peer: Peer::Missing,
            ..Way::default()
        };
        assert_eq!(Cause::NoAnswer.with(&missing), Cause::NotInTailnet);
        assert_eq!(Cause::Locked.with(&missing), Cause::Locked);
        assert_eq!(Cause::NoAnswer.with(&Way::default()), Cause::NoAnswer);
    }
}
