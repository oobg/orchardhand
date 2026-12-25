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
use crate::control::{APPS_SILENT, Asks};

macro_rules! causes {
    ($($name:ident $code:literal $means:literal $next:literal $korean:literal $then:literal;)*) => {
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

            /// The same two for an owner who reads Korean.
            pub fn in_korean(self) -> (&'static str, &'static str) {
                match self { $(Self::$name => ($korean, $then),)* }
            }
        }
    };
}

causes! {
    NoTailscale "no_tailscale"
        "Tailscale is not running on this computer."
        "Turn on Tailscale on this computer and try again."
        "이 컴퓨터에서 Tailscale이 실행되고 있지 않습니다."
        "이 컴퓨터에서 Tailscale을 켜고 다시 해 보세요.";
    NotInTailnet "not_in_tailnet"
        "No device in your tailnet has the saved address. It may have changed."
        "Read the address in the Tailscale app of the iPhone and save it with `ohand use`."
        "저장된 주소를 쓰는 기기가 테일넷에 없습니다. 주소가 바뀌었을 수 있습니다."
        "아이폰의 Tailscale 앱에서 주소를 확인하고 `ohand use` 명령으로 저장하세요.";
    Offline "iphone_offline"
        "Tailscale says that the iPhone is offline."
        "Wake the iPhone and check in its Tailscale app that it is connected."
        "Tailscale에서는 아이폰이 오프라인이라고 합니다."
        "아이폰을 깨우고, 아이폰의 Tailscale 앱에서 연결돼 있는지 확인하세요.";
    Refused "connection_refused"
        "The iPhone refuses new connections. It does so on cellular data, and maybe also after a restart until it was unlocked."
        "Connect the iPhone to Wi-Fi, unlock it once and try again."
        "아이폰이 새 연결을 거절합니다. 셀룰러 데이터를 쓸 때 그렇고, 다시 시작한 뒤 잠금을 풀기 전에도 그럴 수 있습니다."
        "아이폰을 와이파이에 연결하고 잠금을 한 번 푼 다음 다시 해 보세요.";
    NoAnswer "no_answer"
        "The iPhone did not answer in time. It may be asleep, off, or without a network."
        "Wake the iPhone, unlock it and try again."
        "아이폰이 제때 답하지 않았습니다. 잠자고 있거나, 꺼져 있거나, 네트워크가 없을 수 있습니다."
        "아이폰을 깨우고 잠금을 푼 다음 다시 해 보세요.";
    Lost "connection_lost"
        "There was a connection, and it broke."
        "Run any command to connect again."
        "연결돼 있었는데 끊겼습니다."
        "아무 명령이나 실행하면 다시 연결합니다.";
    Proxy "proxy_failed"
        "The proxy did not connect to the iPhone."
        "Check that the proxy runs and allows connections to the iPhone."
        "프록시가 아이폰에 연결하지 못했습니다."
        "프록시가 실행 중인지, 아이폰으로 가는 연결을 허용하는지 확인하세요.";
    Tunnel "tunnel_blocked"
        "The first connection worked, but not the second one, for the tunnel. Often a firewall or a proxy is on the way."
        "Allow it there, or run `ohand serve` on another computer in your tailnet."
        "첫 번째 연결은 됐지만, 터널에 쓰는 두 번째 연결이 되지 않았습니다. 중간에 방화벽이나 프록시가 있을 때가 많습니다."
        "거기서 연결을 허용하거나, 테일넷의 다른 컴퓨터에서 `ohand serve` 명령을 실행하세요.";
    OtherDevice "other_device"
        "Whatever answered did not prove that it is your iPhone."
        "Check the saved address, and do not pair again because of this."
        "답한 기기가 내 아이폰이라는 것을 증명하지 못했습니다."
        "저장된 주소를 확인하세요. 이 일 때문에 다시 페어링하지는 마세요.";
    PairingRefused "pairing_refused"
        "The iPhone refused this pairing."
        "Only if you removed the pairing on the iPhone, pair again with `ohand pair`."
        "아이폰이 이 페어링을 거절했습니다."
        "아이폰에서 페어링을 지웠을 때만 `ohand pair` 명령으로 다시 페어링하세요.";
    PairingFile "pairing_file"
        "The pairing file is missing, damaged, too old, or open to other users."
        "Do what the message says about the pairing file."
        "페어링 파일이 없거나, 손상됐거나, 너무 오래됐거나, 다른 사용자가 열 수 있습니다."
        "페어링 파일에 대한 메시지의 안내를 따르세요.";
    DeveloperMode "developer_mode_off"
        "Developer Mode is off on the iPhone."
        "Turn on Developer Mode in Settings > Privacy & Security on the iPhone."
        "아이폰의 개발자 모드가 꺼져 있습니다."
        "아이폰의 설정에서 개인정보 보호 및 보안으로 들어가 개발자 모드를 켜세요.";
    Locked "locked"
        "The iPhone is locked."
        "Ask the owner to unlock it, because ohand never does."
        "아이폰이 잠겨 있습니다."
        "아이폰의 잠금을 직접 푸세요. ohand는 잠금을 풀지 않습니다.";
    AsksLocation "ios_asks_location"
        "iOS asks something about the location."
        "Answer it on the iPhone, because ohand never does, and nothing can be shown or pressed until then."
        "iOS가 위치에 대해 묻고 있습니다."
        "아이폰에서 직접 답하세요. ohand는 대신 답하지 않고, 그때까지는 화면을 보거나 누를 수 없습니다.";
    Asks "ios_asks"
        "iOS asks something."
        "Answer it on the iPhone, because ohand never does, and nothing can be shown or pressed until then."
        "iOS가 무언가를 묻고 있습니다."
        "아이폰에서 직접 답하세요. ohand는 대신 답하지 않고, 그때까지는 화면을 보거나 누를 수 없습니다.";
    AppsSilent "apps_silent"
        "The iPhone answers, but not when it is asked for its apps or to open one."
        "Ask the owner to restart the iPhone and unlock it once, which helped the one time that this was seen."
        "아이폰이 답은 하지만, 앱 목록을 묻거나 앱을 열어 달라고 하면 답하지 않습니다."
        "아이폰을 다시 시작하고 잠금을 한 번 푸세요. 이런 일을 한 번 봤는데, 그때는 이렇게 해서 됐습니다.";
    DeveloperImage "developer_image"
        "The developer services of the iPhone did not start."
        "Keep the iPhone unlocked and try again, and restart it if that does not help."
        "아이폰의 개발자 서비스가 시작되지 않았습니다."
        "아이폰의 잠금을 푼 채로 다시 해 보세요. 그래도 안 되면 아이폰을 다시 시작하세요.";
    Preparing "preparing"
        "The developer services are being started, as after every restart."
        "Keep the iPhone unlocked and ask again in a minute."
        "개발자 서비스를 시작하고 있습니다. 아이폰을 다시 시작한 뒤에는 늘 이렇게 합니다."
        "아이폰의 잠금을 푼 채로 두고 1분 뒤에 다시 확인하세요.";
    Connecting "connecting"
        "The connection is being made."
        "Ask again in a few seconds."
        "연결하고 있습니다."
        "몇 초 뒤에 다시 확인하세요.";
    InUse "in_use"
        "Another request is running, or another ohand has the iPhone."
        "Wait until it is done, or stop it."
        "다른 요청이 실행 중이거나, 다른 ohand가 아이폰을 쓰고 있습니다."
        "끝날 때까지 기다리거나 그것을 멈추세요.";
    NoCable "no_cable"
        "No iPhone was saved, and there is not exactly one on the cable."
        "Connect one iPhone by cable, or save one with `ohand use`."
        "저장된 아이폰이 없고, 케이블로 연결된 아이폰이 한 대가 아닙니다."
        "아이폰 한 대를 케이블로 연결하거나, `ohand use` 명령으로 아이폰을 저장하세요.";
    Unknown "unknown"
        "Nobody can tell why. The message says which step failed."
        "Do what the message says, or run `ohand stop` and then `ohand status --verbose` to see the last step."
        "이유를 알 수 없습니다. 어느 단계에서 실패했는지는 메시지에 있습니다."
        "메시지의 안내를 따르세요. 안내가 없으면 `ohand stop` 명령을 실행한 다음 `ohand status --verbose` 명령으로 마지막 단계를 확인하세요.";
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
            (Asks::Location.as_str(), Cause::AsksLocation),
            (Asks::Something.as_str(), Cause::Asks),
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
        !matches!(
            self,
            Self::Preparing | Self::Connecting | Self::InUse | Self::Asks | Self::AsksLocation
        )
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
