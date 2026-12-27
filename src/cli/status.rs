//! `ohand status`: whether the iPhone answers, how it is reached and, if
//! it cannot be, why. It never says an address or which app is in front.

mod checks;
pub use checks::Checks;

use std::{path::Path, time::Duration};

use serde::Serialize;
use tokio::time::timeout;

use super::{
    answer::Why,
    cause::{Cause, LastFailure, by_line},
    devices::Found,
    saved,
    setup::words::Language,
    way::{Kind, Peer, Way},
};
use crate::{
    control::{Asks, Device, Fault, Front, Power, Powering, Reason, iphone::IPhone},
    native::Native,
    phone::Error,
    serve::{
        shortcut::{self, Works},
        voice,
    },
};

/// How much longer the rest may take once the main answer is there. What comes
/// later stays unknown this time.
const GRACE: Duration = Duration::from_millis(150);

/// For the question what is in front, without any wait for other requests. An iPhone
/// that does not even answer this cannot be controlled. The usual answer takes one or
/// two seconds, and more through a relay.
const LOOK: Duration = Duration::from_secs(10);

/// `None` means that nobody could tell.
#[derive(Debug, Default, Serialize)]
pub struct Status {
    pub connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<Checks>,
    pub way: Option<Kind>,
    /// What Tailscale on this computer says about the iPhone.
    pub online: Option<bool>,
    pub locked: Option<bool>,
    /// In percent.
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    pub developer_mode: Option<bool>,
    pub developer_image: Option<bool>,
    /// The iPhone accepted the pairing.
    pub paired: Option<bool>,
    pub reason: Option<Why>,
    pub next: Option<&'static str>,
    pub last_failure: Option<LastFailure>,
    /// `None` when the owner did not turn the shortcut on.
    pub shortcut: Option<Works>,
    /// The same for asking by voice.
    pub ask: Option<Works>,
    /// A newer `ohand`, as far as this one has heard.
    pub new_version: Option<String>,
}

/// Waits for `main`, and only a moment longer for `side`.
pub async fn with_side<A, B>(
    main: impl Future<Output = A>,
    side: impl Future<Output = B>,
) -> (A, Option<B>) {
    let (mut main, mut side) = (Box::pin(main), Box::pin(side));
    tokio::select! {
        done = &mut main => (done, timeout(GRACE, side).await.ok()),
        known = &mut side => (main.await, Some(known)),
    }
}

/// What the iPhone says about itself.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Health {
    pub locked: Option<bool>,
    pub power: Power,
    pub developer_mode: Option<bool>,
    pub asks: Option<Asks>,
}

impl Health {
    pub async fn from(front: Option<Front>, power: Powering) -> Self {
        Self {
            asks: front.as_ref().and_then(Front::asks),
            locked: match &front {
                Some(Front::Locked) => Some(true),
                Some(Front::App(_) | Front::Home | Front::Hidden) => Some(false),
                _ => None,
            },
            developer_mode: match &front {
                // Only with Developer Mode does iOS list what is running.
                Some(Front::App(_) | Front::Home) => Some(true),
                Some(Front::Hidden) => Some(false),
                _ => None,
            },
            power: timeout(GRACE, power).await.unwrap_or_default(),
        }
    }
}

/// What came of the question what is in front. `Err` when the iPhone is silent or
/// gone, which a connection alone does not show.
pub fn answered<T>(front: Result<T, Reason>) -> Result<Option<T>, String> {
    match front {
        Ok(front) => Ok(Some(front)),
        Err(Reason::Phone(fault @ (Fault::Slow | Fault::Lost(_)))) => Err(fault.to_string()),
        Err(Reason::NotConnected(why)) => Err(why),
        // It answered, only not that.
        Err(_) => Ok(None),
    }
}

/// Over a connection that was made for this.
pub async fn look(native: Native) -> Result<Health, Error> {
    let mut iphone = IPhone::over(native);
    let power = iphone.ask_power();
    let asked = iphone.ask_front();
    let front = timeout(LOOK, asked).await.unwrap_or(Err(Fault::Slow));
    let front = answered(front.map_err(Reason::Phone)).map_err(Error::Connect);
    let health = match front {
        Ok(front) => Ok(Health::from(front, power).await),
        Err(e) => Err(e),
    };
    iphone.finish().await;
    health
}

impl Status {
    /// What the background process said.
    pub fn of(found: Found, way: Way) -> Self {
        let status = Self {
            connected: found.connected,
            locked: found.locked,
            battery: found.battery,
            charging: found.charging,
            developer_mode: found.developer_mode,
            developer_image: found.developer_image,
            paired: found.connected.then_some(true),
            ..Self::default()
        };
        let mut status = match &found.error {
            Some(why) => status.because(why, &way),
            None if found.connected => status,
            None => status.because("not connected", &way),
        };
        let says_so = |why: &Why| why.message.starts_with("cannot reach the iPhone");
        let reason = status.reason.as_mut();
        if let Some(why) = reason.filter(|why| !found.connected && !says_so(why)) {
            why.message = Error::Connect(why.message.clone()).to_string();
        }
        status.reached(way)
    }

    pub fn connected(health: Health, paired: Option<bool>) -> Self {
        let status = Self {
            connected: true,
            locked: health.locked,
            battery: health.power.percent,
            charging: health.power.charging,
            developer_mode: health.developer_mode,
            // There is no connection before the image is mounted.
            developer_image: Some(true),
            paired,
            ..Self::default()
        };
        match health.asks {
            Some(asks) => status.because(asks.as_str(), &Way::default()),
            None => status,
        }
    }

    pub fn failed(message: &str, way: Way) -> Self {
        Self::default().because(message, &way).reached(way)
    }

    /// Runner errors can name the app or include the runner's address.
    pub fn runner_failed(error: &Error) -> Self {
        let message = error.to_string();
        let cause = Cause::of(&message);
        let safe = match error {
            Error::Device(why) if why == crate::runner::NOT_READY => message.as_str(),
            _ => cause.without_message().0,
        };
        Self::default().with_cause(cause, safe)
    }

    fn because(self, message: &str, way: &Way) -> Self {
        self.with_cause(Cause::of(message).with(way), message)
    }

    fn with_cause(mut self, cause: Cause, message: &str) -> Self {
        match cause {
            Cause::PairingRefused => self.paired = Some(false),
            Cause::DeveloperMode => self.developer_mode = Some(false),
            Cause::Locked => self.locked = Some(true),
            _ => {}
        }
        self.reason = Some(Why {
            code: cause.as_str().into(),
            message: message.into(),
        });
        self.next = Some(cause.next());
        self
    }

    pub fn reached(mut self, way: Way) -> Self {
        self.way = way.kind;
        self.online = match way.peer {
            Peer::Unknown => None,
            Peer::Missing | Peer::Offline => Some(false),
            Peer::Online => Some(true),
        };
        self
    }

    /// What came of [`look`].
    pub fn looked(health: Result<Health, Error>, paired: Option<bool>, way: Way) -> Self {
        match health {
            Ok(health) => Self::connected(health, paired).reached(way),
            Err(e) => Self {
                paired,
                ..Self::failed(&e.to_string(), way)
            },
        }
    }

    /// Remembers a failure, or tells of the last one when all is well now. Only for
    /// the saved iPhone, because the file does not say which one it was.
    pub fn with_last(mut self, dir: &Path, is_saved: bool) -> Self {
        match &self.reason {
            _ if !is_saved => {}
            Some(why) if !self.connected => {
                let known = Cause::ALL.iter().find(|cause| cause.as_str() == why.code);
                // Waiting is no failure.
                if let Some(cause) = known.filter(|cause| cause.is_failure()) {
                    LastFailure::note(dir, *cause);
                }
            }
            _ => self.last_failure = LastFailure::load(dir),
        }
        self.with_stops()
    }

    /// Also says why nothing can be done although there is a connection.
    pub fn with_stops(mut self) -> Self {
        // With a connection these keep every input out all the same.
        let stops = match (self.locked, self.developer_mode) {
            (Some(true), _) => Some(Cause::Locked),
            (_, Some(false)) => Some(Cause::DeveloperMode),
            _ => None,
        };
        if let Some(cause) = stops
            && self.reason.is_none()
        {
            self.reason = Some(Why {
                code: cause.as_str().into(),
                message: cause.means().into(),
            });
            self.next = Some(cause.next());
        }
        self
    }

    /// The first line, or what went wrong.
    pub fn headline(&self) -> Result<String, String> {
        let message = self.reason.as_ref().map(|why| why.message.as_str());
        match message {
            None if self.connected => Ok("Connected from this computer.".into()),
            Some(why) if self.connected => Ok(format!("connected, {why}")),
            why => Err(why.unwrap_or("not connected").into()),
        }
    }

    /// One fact per line, so that it also reads well aloud.
    pub fn lines(&self) -> Vec<String> {
        let say = |on: Option<bool>, yes: &str, no: &str| match on {
            Some(true) => yes.to_owned(),
            Some(false) => no.to_owned(),
            None => "unknown".to_owned(),
        };
        let mut lines = Vec::new();
        if self.connected || self.checks.is_some() {
            lines.extend(
                self.checks
                    .as_ref()
                    .unwrap_or(&Checks::default())
                    .lines(Language::English),
            );
        }
        if self.connected {
            let way = match self.way {
                Some(Kind::Direct) => "over Tailscale, direct",
                Some(Kind::Relay) => "over Tailscale, through a relay, so it can be slow",
                Some(Kind::Proxy) => "through your proxy, and not known from there on",
                Some(Kind::Cable) => "over the cable",
                Some(Kind::Runner) => "through a runner",
                None => "over Tailscale, unknown if direct or through a relay",
            };
            lines.push(format!("Way: {way}"));
            lines.push(format!("Locked: {}", say(self.locked, "yes", "no")));
            let charging = say(self.charging, "charging", "not charging");
            lines.push(match (self.battery, self.charging) {
                (None, None) => "Battery: unknown".into(),
                (Some(percent), None) => format!("Battery: {percent}%, unknown if charging"),
                (Some(percent), _) => format!("Battery: {percent}%, {charging}"),
                (None, _) => format!("Battery: unknown, {charging}"),
            });
            lines.push(format!(
                "Developer Mode: {}",
                say(self.developer_mode, "on", "off")
            ));
            lines.push(format!(
                "Developer image: {}",
                say(self.developer_image, "mounted", "missing")
            ));
        } else if let Some(why) = &self.reason {
            let known = Cause::ALL.iter().find(|cause| cause.as_str() == why.code);
            lines.extend(known.map(|cause| format!("Cause: {}", cause.means())));
            // Only when it was asked and does not say it in the cause.
            if self.online == Some(true) {
                lines.push("Tailscale: the iPhone is online".into());
            }
        }
        if let Some(last) = self.last_failure {
            let (when, means) = (saved::ago(last.age()), last.code.means());
            lines.push(format!("Last failure: {when}. {means}"));
        }
        lines.extend(self.next.map(|next| by_line(&format!("Next: {next}"))));
        if let Some(shortcut) = &self.shortcut {
            lines.push(match &shortcut.why_not {
                None => "Shortcut on the iPhone: can take control".into(),
                Some(why) => format!("Warning: {}", shortcut::closed(why)),
            });
        }
        if let Some(ask) = &self.ask {
            lines.push(match &ask.why_not {
                None => "Asking by voice: works while this computer is on".into(),
                Some(why) => format!("Warning: {}", voice::closed(why)),
            });
        }
        if let Some(version) = &self.new_version {
            lines.push(format!("New version: {version}. See `ohand update`"));
        }
        lines
    }

    /// The same for an owner who reads Korean, in whole sentences.
    pub fn in_korean(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let known = self.reason.as_ref().map(|why| {
            let cause = Cause::ALL.iter().find(|cause| cause.as_str() == why.code);
            (*cause.unwrap_or(&Cause::Unknown), &why.message)
        });
        let detail = |why: &str| format!("자세한 이유는 영어로 이렇습니다. {why}");
        match known {
            None if self.connected => lines.push("이 컴퓨터에서 아이폰에 연결했습니다.".into()),
            None => lines.push("아이폰에 연결돼 있지 않습니다.".into()),
            Some((cause, message)) => {
                lines.push(match self.connected {
                    true => "아이폰에 연결돼 있지만 지금은 조작할 수 없습니다.".into(),
                    false => "아이폰에 연결할 수 없습니다.".into(),
                });
                lines.push(cause.in_korean().0.into());
                if message != cause.means() {
                    lines.push(detail(message));
                }
            }
        }
        if self.connected || self.checks.is_some() {
            lines.extend(
                self.checks
                    .as_ref()
                    .unwrap_or(&Checks::default())
                    .lines(Language::Korean),
            );
        }
        if self.connected {
            let way = match self.way {
                Some(Kind::Direct) => "Tailscale로 직접 연결돼 있습니다.",
                Some(Kind::Relay) => "Tailscale의 중계 서버를 거쳐 연결돼 있어서 느릴 수 있습니다.",
                Some(Kind::Proxy) => {
                    "프록시를 거쳐 연결돼 있습니다. 프록시부터 아이폰까지 어떻게 가는지는 알 수 없습니다."
                }
                Some(Kind::Cable) => "케이블로 연결돼 있습니다.",
                Some(Kind::Runner) => "러너로 연결돼 있습니다.",
                None => {
                    "Tailscale로 연결돼 있습니다. 직접 연결인지 중계 서버를 거치는지는 알 수 없습니다."
                }
            };
            lines.push(way.into());
            // What is said above is not said again.
            let is_cause = |cause: Cause| known.is_some_and(|(found, _)| found == cause);
            if !is_cause(Cause::Locked) {
                lines.push(
                    match self.locked {
                        Some(true) => "아이폰이 잠겨 있습니다.",
                        Some(false) => "아이폰의 잠금이 풀려 있습니다.",
                        None => "아이폰이 잠겨 있는지는 알 수 없습니다.",
                    }
                    .into(),
                );
            }
            let charging = match self.charging {
                Some(true) => "충전 중입니다.",
                Some(false) => "충전 중이 아닙니다.",
                None => "충전 중인지는 알 수 없습니다.",
            };
            lines.push(match self.battery {
                Some(percent) => format!("배터리는 {percent}퍼센트이고, {charging}"),
                None => format!("배터리가 얼마나 남았는지는 알 수 없고, {charging}"),
            });
            if !is_cause(Cause::DeveloperMode) {
                lines.push(
                    match self.developer_mode {
                        Some(true) => "개발자 모드가 켜져 있습니다.",
                        Some(false) => "개발자 모드가 꺼져 있습니다.",
                        None => "개발자 모드가 켜져 있는지는 알 수 없습니다.",
                    }
                    .into(),
                );
            }
            lines.push(
                match self.developer_image {
                    Some(true) => "조작에 필요한 개발자 이미지가 준비돼 있습니다.",
                    Some(false) => "조작에 필요한 개발자 이미지가 없습니다.",
                    None => "조작에 필요한 개발자 이미지가 준비됐는지는 알 수 없습니다.",
                }
                .into(),
            );
        } else if self.online == Some(true) {
            lines.push("Tailscale에서는 아이폰이 온라인이라고 합니다.".into());
        }
        if let Some(last) = self.last_failure {
            let when = saved::ago_in(last.age(), Language::Korean);
            let means = last.code.in_korean().0;
            lines.push(format!("마지막 실패는 {when} 있었습니다. {means}"));
        }
        lines
            .extend(known.map(|(cause, _)| {
                by_line(&format!("이제 이렇게 하세요. {}", cause.in_korean().1))
            }));
        if let Some(ask) = &self.ask {
            lines.push(match &ask.why_not {
                None => "아이폰의 단축어에 말로 부탁할 수 있습니다.".into(),
                Some(why) => format!(
                    "주의하세요. 지금은 단축어에 말로 부탁할 수 없습니다. 멈추라는 말도 듣지 못하니 \
                     단축어가 뭐라고 해도 믿지 마세요. {}",
                    detail(why)
                ),
            });
        }
        if let Some(shortcut) = &self.shortcut {
            lines.push(match &shortcut.why_not {
                None => "아이폰의 단축어로 에이전트를 멈출 수 있습니다.".into(),
                Some(why) => format!(
                    "주의하세요. 지금은 아이폰의 단축어로 에이전트를 멈출 수 없습니다. 단축어가 다르게 말해도 \
                     믿지 마세요. {}",
                    detail(why)
                ),
            });
        }
        if let Some(version) = &self.new_version {
            lines.push(format!(
                "새 버전 {version}이 나왔습니다. 어떻게 받는지 보려면 `ohand update` 명령을 실행하세요."
            ));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_unknown_instead_of_guessing() {
        let text = Status::connected(Health::default(), None)
            .lines()
            .join("\n");
        for line in [
            "Way: over Tailscale, unknown if direct or through a relay",
            "Locked: unknown",
            "Battery: unknown",
            "Developer Mode: unknown",
        ] {
            assert!(text.contains(line), "{text}");
        }
        let odd = Status::failed("something new", Way::default());
        assert_eq!(odd.reason.unwrap().code, "unknown");
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_battery_does_not_hold_up_the_rest() {
        let began = tokio::time::Instant::now();
        let never: Powering = Box::pin(std::future::pending());
        let health = Health::from(Some(Front::Home), never).await;
        assert_eq!(
            (health.locked, health.power),
            (Some(false), Power::default())
        );
        let silent = std::future::pending::<()>();
        assert_eq!(with_side(async { 1 }, silent).await, (1, None));
        assert!(began.elapsed() <= GRACE * 2 + Duration::from_millis(5));
    }

    #[tokio::test(start_paused = true)]
    async fn says_that_only_apps_get_no_answer() {
        use crate::{
            cli::session,
            control::{Control, Limits},
            fake::{Fake, Trouble},
        };
        let phone = Fake::with(Trouble::Apps);
        let control = Control::start(phone.clone(), Limits::default());
        let ask = async || Status::of(session::describe(&control).await, Way::default());
        assert!(control.front().await.is_ok());
        assert!(ask().await.reason.is_none(), "nobody asked for apps yet");

        assert!(control.apps().await.is_err());
        assert!(ask().await.reason.is_none(), "apps may still open");
        let open = || {
            control.open(crate::control::Launch {
                app: "com.example.orchard".into(),
                ..Default::default()
            })
        };
        open().await;
        let now = ask().await;
        assert!(now.connected);
        assert_eq!(now.reason.as_ref().unwrap().code, "apps_silent");
        assert_eq!(now.next, Some(Cause::AppsSilent.next()));
        assert!(now.headline().unwrap().starts_with("connected, "));
        // That comes first.
        phone.show(Front::Locked);
        assert!(ask().await.reason.is_none());
        phone.show(Front::asked(Asks::Location));
        let asks = ask().await;
        assert_eq!(asks.reason.as_ref().unwrap().code, "ios_asks_location");
        let korean = asks.in_korean().join(" ");
        assert!(
            korean.contains("iOS가 위치에 대해 묻고 있습니다."),
            "{korean}"
        );
        assert!(!korean.contains("영어로"), "{korean}");
        phone.show(Front::Home);

        phone.trouble(Trouble::None);
        open().await;
        assert!(ask().await.reason.is_none());
    }

    #[test]
    fn says_how_long_ago_in_whole_words() {
        for (seconds, words) in [
            (59, "less than a minute ago"),
            (60, "1 minute ago"),
            (7200, "2 hours ago"),
            (90000, "1 day ago"),
        ] {
            assert_eq!(saved::ago(Duration::from_secs(seconds)), words);
        }
    }

    #[test]
    fn says_all_of_it_in_korean_sentences() {
        let ready = Status {
            connected: true,
            way: Some(Kind::Direct),
            locked: Some(false),
            battery: Some(80),
            charging: Some(false),
            developer_mode: Some(true),
            developer_image: Some(true),
            ..Status::default()
        };
        assert_eq!(
            ready.in_korean(),
            [
                "이 컴퓨터에서 아이폰에 연결했습니다.",
                "화면 읽기는 확인하지 않았습니다.",
                "실제 조작은 확인하지 않았습니다.",
                "Tailscale로 직접 연결돼 있습니다.",
                "아이폰의 잠금이 풀려 있습니다.",
                "배터리는 80퍼센트이고, 충전 중이 아닙니다.",
                "개발자 모드가 켜져 있습니다.",
                "조작에 필요한 개발자 이미지가 준비돼 있습니다.",
            ]
        );
        for cause in Cause::ALL {
            let status = Status {
                reason: Some(Why {
                    code: cause.as_str().into(),
                    message: "it said so".into(),
                }),
                next: Some(cause.next()),
                last_failure: Some(LastFailure {
                    code: *cause,
                    at: 0,
                }),
                ..Status::default()
            };
            let said = status.in_korean();
            let (means, next) = cause.in_korean();
            assert_eq!(said[..2], ["아이폰에 연결할 수 없습니다.", means]);
            assert_eq!(said[2], "자세한 이유는 영어로 이렇습니다. it said so");
            assert!(said.last().unwrap().ends_with(&by_line(next)));
            for text in [means, next] {
                let ends = ["다.", "요."];
                assert!(ends.iter().any(|end| text.ends_with(end)), "{text}");
                // Both languages name the same commands.
                let commands = |text: &str| text.matches('`').count();
                let english = if text == means {
                    cause.means()
                } else {
                    cause.next()
                };
                assert_eq!(commands(text), commands(english), "{text}");
            }
        }
    }
}
