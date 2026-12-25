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

            /// For the owner, who may not see the screen. One step, or up to three with
            /// numbers when there are several possible reasons. The easy ones come first.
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
        "1. Open the Tailscale app on the iPhone and read its address, which starts with 100. 2. Save it on this computer with `ohand use`."
        "저장된 주소를 쓰는 기기가 테일넷에 없습니다. 주소가 바뀌었을 수 있습니다."
        "1. 아이폰에서 Tailscale 앱을 열어 100으로 시작하는 주소를 확인하세요. 2. 이 컴퓨터에서 `ohand use` 명령으로 그 주소를 저장하세요.";
    Offline "iphone_offline"
        "Tailscale says that the iPhone is offline. It is one of these, and nobody can tell which from here: it is asleep, it is off, it has no network, or its Tailscale is off."
        "1. Press the side button of the iPhone briefly once and unlock it. 2. Open the Tailscale app on the iPhone and turn it on if it is off. 3. Connect the iPhone to Wi-Fi."
        "Tailscale에서는 아이폰이 오프라인이라고 합니다. 다음 중 하나인데, 여기서는 어느 것인지 알 수 없습니다. 잠자고 있거나, 꺼져 있거나, 네트워크가 없거나, 아이폰의 Tailscale이 꺼져 있습니다."
        "1. 아이폰의 옆 버튼을 짧게 한 번 눌러 깨우고 잠금을 푸세요. 2. 아이폰에서 Tailscale 앱을 열고, 꺼져 있으면 켜세요. 3. 아이폰을 와이파이에 연결하세요.";
    Refused "connection_refused"
        "The connection was refused. It is one of these, and nobody can tell which from here: the iPhone is on cellular data, it was restarted and not unlocked yet, or another device has the saved address now."
        "1. Unlock the iPhone. 2. Connect it to Wi-Fi. 3. Open the Tailscale app on the iPhone, read its address, and save it on this computer with `ohand use` if it changed."
        "연결이 거절됐습니다. 다음 중 하나인데, 여기서는 어느 것인지 알 수 없습니다. 아이폰이 셀룰러 데이터를 쓰고 있거나, 다시 시작한 뒤 아직 잠금을 풀지 않았거나, 저장된 주소를 이제 다른 기기가 쓰고 있습니다."
        "1. 아이폰의 잠금을 푸세요. 2. 아이폰을 와이파이에 연결하세요. 3. 아이폰에서 Tailscale 앱을 열어 주소를 확인하고, 바뀌었으면 이 컴퓨터에서 `ohand use` 명령으로 저장하세요.";
    NoAnswer "no_answer"
        "The iPhone did not answer in time. It is one of these, and nobody can tell which from here: it is asleep, off or without a network, its Tailscale is off, or its address changed."
        "1. Press the side button of the iPhone briefly once and unlock it. 2. Open the Tailscale app on the iPhone and turn it on if it is off. 3. Read the address of the iPhone there, and save it on this computer with `ohand use` if it changed."
        "아이폰이 제때 답하지 않았습니다. 다음 중 하나인데, 여기서는 어느 것인지 알 수 없습니다. 잠자고 있거나, 꺼져 있거나, 네트워크가 없거나, 아이폰의 Tailscale이 꺼져 있거나, 주소가 바뀌었습니다."
        "1. 아이폰의 옆 버튼을 짧게 한 번 눌러 깨우고 잠금을 푸세요. 2. 아이폰에서 Tailscale 앱을 열고, 꺼져 있으면 켜세요. 3. 거기서 아이폰의 주소를 확인하고, 바뀌었으면 이 컴퓨터에서 `ohand use` 명령으로 저장하세요.";
    NoNetwork "no_network"
        "This computer has no network."
        "Connect this computer to a network and try again."
        "이 컴퓨터가 네트워크에 연결돼 있지 않습니다."
        "이 컴퓨터를 네트워크에 연결하고 다시 해 보세요.";
    Lost "connection_lost"
        "There was a connection, and it broke."
        "Ask again in a few seconds, because ohand connects again by itself."
        "연결돼 있었는데 끊겼습니다."
        "몇 초 뒤에 다시 확인하세요. ohand가 스스로 다시 연결합니다.";
    Proxy "proxy_failed"
        "The proxy did not connect to the iPhone."
        "Check that the proxy runs and allows connections to the iPhone."
        "프록시가 아이폰에 연결하지 못했습니다."
        "프록시가 실행 중인지, 아이폰으로 가는 연결을 허용하는지 확인하세요.";
    Tunnel "tunnel_blocked"
        "The first connection worked, but not the second one, for the tunnel. A firewall or a proxy may be on the way, or the iPhone fell asleep in between."
        "1. Unlock the iPhone and try again. 2. If this stays so, run `ohand serve` on another computer in your tailnet."
        "첫 번째 연결은 됐지만, 터널에 쓰는 두 번째 연결이 되지 않았습니다. 중간에 방화벽이나 프록시가 있거나, 그사이에 아이폰이 잠들었을 수 있습니다."
        "1. 아이폰의 잠금을 풀고 다시 해 보세요. 2. 그래도 안 되면 테일넷의 다른 컴퓨터에서 `ohand serve` 명령을 실행하세요.";
    OtherDevice "other_device"
        "Whatever answered did not prove that it is your iPhone. Another device may have the saved address now."
        "1. Open the Tailscale app on the iPhone and read its address. 2. If it changed, save it on this computer with `ohand use`, and do not pair again because of this."
        "답한 기기가 내 아이폰이라는 것을 증명하지 못했습니다. 저장된 주소를 이제 다른 기기가 쓰고 있을 수 있습니다."
        "1. 아이폰에서 Tailscale 앱을 열어 주소를 확인하세요. 2. 바뀌었으면 이 컴퓨터에서 `ohand use` 명령으로 저장하고, 이 일 때문에 다시 페어링하지는 마세요.";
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
        "Unlock the iPhone, because ohand never does."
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
        "The iPhone answers, but not when it is asked to open an app."
        "Restart the iPhone and unlock it once, which helped the one time that this was seen."
        "아이폰이 답은 하지만, 앱을 열어 달라고 하면 답하지 않습니다."
        "아이폰을 다시 시작하고 잠금을 한 번 푸세요. 이런 일을 한 번 봤는데, 그때는 이렇게 해서 됐습니다.";
    DeveloperImage "developer_image"
        "The developer services of the iPhone did not start."
        "1. Keep the iPhone unlocked and try again. 2. If this stays so, restart the iPhone and unlock it."
        "아이폰의 개발자 서비스가 시작되지 않았습니다."
        "1. 아이폰의 잠금을 푼 채로 다시 해 보세요. 2. 그래도 안 되면 아이폰을 다시 시작하고 잠금을 푸세요.";
    NoInternet "no_developer_image"
        "This computer did not get the developer image, or Apple's signature for it, from the internet."
        "Check that this computer is on the internet and try again."
        "이 컴퓨터가 인터넷에서 개발자 이미지나 그것에 대한 Apple의 서명을 받지 못했습니다."
        "이 컴퓨터가 인터넷에 연결돼 있는지 확인하고 다시 해 보세요.";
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
        "Another request is running."
        "Wait until it is done, and ask again."
        "다른 요청이 실행 중입니다."
        "끝날 때까지 기다렸다가 다시 확인하세요.";
    OtherOhand "other_ohand"
        "Another ohand on this computer has the iPhone."
        "Stop the other one, for example `ohand serve`, and try again."
        "이 컴퓨터의 다른 ohand가 아이폰을 쓰고 있습니다."
        "`ohand serve` 같은 다른 ohand를 멈추고 다시 해 보세요.";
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
            ("another ohand", Cause::OtherOhand),
            ("in use right now", Cause::InUse),
            ("a connection to another iPhone", Cause::OtherOhand),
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
            // Both come from the internet to this computer.
            (
                "cannot download the developer disk image",
                Cause::NoInternet,
            ),
            ("while getting a signature", Cause::NoInternet),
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
            ("network unreachable", Cause::NoNetwork),
            ("network down", Cause::NoNetwork),
            ("connection refused", Cause::Refused),
            ("did not answer", Cause::NoAnswer),
            ("stopped answering", Cause::NoAnswer),
            ("timed out", Cause::NoAnswer),
            ("unreachable", Cause::NoAnswer),
        ];
        if matches!(message, "connecting" | "still connecting") {
            return Self::Connecting;
        }
        let known = WORDS.iter().find(|(words, _)| message.contains(words));
        known.map_or(Self::Unknown, |(_, cause)| *cause)
    }

    /// What it means and what to do, for whoever does not get the message: an agent far
    /// away, because a message can hold an address, and somebody who only listens.
    pub fn without_message(self) -> (&'static str, &'static str) {
        match self {
            Self::Unknown => (
                "Nobody can tell why.",
                "Run `ohand status` on this computer, which says what failed.",
            ),
            Self::PairingFile => (
                self.means(),
                "Run `ohand status` on this computer, which says what is wrong.",
            ),
            _ => (self.means(), self.next()),
        }
    }

    pub fn without_message_in_korean(self) -> (&'static str, &'static str) {
        let next = "이 컴퓨터에서 `ohand status` 명령을 실행하면 무엇이 잘못됐는지 나옵니다.";
        match self {
            Self::Unknown => ("이유를 알 수 없습니다.", next),
            Self::PairingFile => (self.in_korean().0, next),
            _ => self.in_korean(),
        }
    }

    /// The rest only means to wait, to end another program, or to answer iOS.
    pub fn is_failure(self) -> bool {
        !matches!(
            self,
            Self::Preparing
                | Self::Connecting
                | Self::InUse
                | Self::OtherOhand
                | Self::Asks
                | Self::AsksLocation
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

/// Each numbered step on a line of its own, so that a screen reader stops after it.
pub fn by_line(steps: &str) -> String {
    steps.replace(" 2. ", "\n2. ").replace(" 3. ", "\n3. ")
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
        let _ = saved::replace_record(&dir.join(FILE), &Self { code, at });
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
    fn every_cause_has_one_step_or_a_few_with_numbers() {
        for cause in Cause::ALL {
            let count = |next: &str| {
                let lines = by_line(next);
                let lines: Vec<_> = lines.lines().collect();
                assert!(lines.len() <= 3 && next.ends_with('.'), "{next}");
                for (n, line) in lines.iter().enumerate() {
                    let number = format!("{}. ", n + 1);
                    assert_eq!(line.starts_with(&number), lines.len() > 1, "{next}");
                }
                lines.len()
            };
            let (next, korean) = (cause.next(), cause.in_korean().1);
            assert_eq!(count(next), count(korean), "{next}");
            // Nobody has to choose between two steps without a number.
            assert!(count(next) > 1 || !next.contains(". "), "{next}");
            let json = serde_json::to_value(cause).unwrap();
            assert_eq!(json, cause.as_str());
        }
    }

    #[test]
    fn the_more_exact_words_count() {
        for (said, cause) in [
            ("connecting to port 1: connection refused", Cause::Refused),
            (
                "connecting to port 1: network unreachable",
                Cause::NoNetwork,
            ),
            ("connecting to port 1: host unreachable", Cause::NoAnswer),
            (
                "the proxy did not connect to port 1: network unreachable",
                Cause::Proxy,
            ),
            (
                "cannot reach the iPhone: cannot download the developer disk image: timed out",
                Cause::NoInternet,
            ),
            (
                "the iPhone refused the request: failed while getting a signature: x",
                Cause::NoInternet,
            ),
            (
                "the iPhone refused the request: failed while mounting the image: x",
                Cause::DeveloperImage,
            ),
            ("in use right now", Cause::InUse),
            ("another ohand uses the iPhone already", Cause::OtherOhand),
            ("still connecting", Cause::Connecting),
            (
                "cannot reach the iPhone: connecting to port 1: timed out",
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
            (Asks::Location.as_str(), Cause::AsksLocation),
            (Asks::Something.as_str(), Cause::Asks),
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
