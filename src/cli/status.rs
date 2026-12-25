//! `ohand status`: whether the iPhone can be controlled, how it is reached and, if
//! it cannot be, why. It never says an address or which app is in front.

use std::{path::Path, time::Duration};

use serde::Serialize;
use tokio::time::timeout;

use super::{
    answer::Why,
    cause::{Cause, LastFailure},
    devices::Found,
    saved,
    way::{Kind, Peer, Way},
};
use crate::{
    control::{Device, Fault, Front, Power, Powering, Reason, iphone::IPhone},
    native::Native,
    phone::Error,
    serve::shortcut::{self, Works},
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
}

impl Health {
    pub async fn from(front: Option<Front>, power: Powering) -> Self {
        Self {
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
        if let Some(why) = status.reason.as_mut().filter(|_| !found.connected) {
            why.message = Error::Connect(why.message.clone()).to_string();
        }
        status.reached(way)
    }

    pub fn connected(health: Health, paired: Option<bool>) -> Self {
        Self {
            connected: true,
            locked: health.locked,
            battery: health.power.percent,
            charging: health.power.charging,
            developer_mode: health.developer_mode,
            // There is no connection before the image is mounted.
            developer_image: Some(true),
            paired,
            ..Self::default()
        }
    }

    pub fn failed(message: &str, way: Way) -> Self {
        Self::default().because(message, &way).reached(way)
    }

    fn because(mut self, message: &str, way: &Way) -> Self {
        let cause = Cause::of(message).with(way);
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
            None if self.connected => Ok("ready (native)".into()),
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
        lines.extend(self.next.map(|next| format!("Next: {next}")));
        if let Some(shortcut) = &self.shortcut {
            lines.push(match &shortcut.why_not {
                None => "Shortcut on the iPhone: can take control".into(),
                Some(why) => format!("Warning: {}", shortcut::closed(why)),
            });
        }
        if let Some(version) = &self.new_version {
            lines.push(format!("New version: {version}. See `ohand update`"));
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
        let now = ask().await;
        assert!(now.connected);
        assert_eq!(now.reason.as_ref().unwrap().code, "apps_silent");
        assert_eq!(now.next, Some(Cause::AppsSilent.next()));
        assert!(now.headline().unwrap().starts_with("connected, "));
        // That comes first.
        phone.show(Front::Locked);
        assert!(ask().await.reason.is_none());
        phone.show(Front::Home);

        phone.trouble(Trouble::None);
        let opened = control.open(crate::control::Launch {
            app: "com.example.orchard".into(),
            ..Default::default()
        });
        opened.await;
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
}
