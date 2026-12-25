//! What `iphone_status` tells an agent about the iPhone, so that it can tell its user why
//! something will not work. The same facts as `ohand status`, but never a message as it
//! came, because one can hold an address.

use rmcp::schemars::{self, JsonSchema};
use serde::Serialize;
use tokio::time::Duration;

use crate::cli::{
    cause::Cause,
    devices::Found,
    screen_state::Unknown,
    status::Status,
    way::{Kind, Way},
};

/// iOS itself warns at this many percent.
const LOW: u8 = 20;

/// What nobody could tell is `unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Told<T> {
    Known(T),
    Unknown(Unknown),
}

impl<T> From<Option<T>> for Told<T> {
    fn from(known: Option<T>) -> Self {
        known.map_or(Self::Unknown(Unknown::Unknown), Self::Known)
    }
}

/// What nobody could tell is `unknown`.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Health {
    pub connected: bool,
    /// How it is reached.
    pub way: Told<Kind>,
    /// What Tailscale on the computer says about it.
    pub online: Told<bool>,
    pub locked: Told<bool>,
    /// In percent.
    pub battery: Told<u8>,
    pub charging: Told<bool>,
    pub developer_mode: Told<bool>,
    /// Whether the developer image is there, which every input needs.
    pub developer_image: Told<bool>,
    /// How long ago it last answered this server anything.
    pub answered_ms_ago: Told<u64>,
    /// What would stop a task now, or during it. Tell the user before you start one.
    pub stops: Vec<Stop>,
    /// Why it cannot be controlled, if the reason is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<Why>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    Unreachable,
    /// Only the user can unlock it.
    Locked,
    /// Only the user can answer it.
    IosAsks,
    /// At most 20 percent, and not known to be charging.
    LowBattery,
    DeveloperModeOff,
    DeveloperImageMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Why {
    pub code: &'static str,
    pub message: String,
    /// What the user can do, in words for the user. Several steps have numbers.
    pub next: String,
}

impl From<Cause> for Why {
    fn from(cause: Cause) -> Self {
        // The user may be far away from it.
        let there = |words: &str| words.replace("this computer", "the computer that runs ohand");
        let (message, next) = cause.without_message();
        Self {
            code: cause.as_str(),
            message: there(message),
            next: there(next),
        }
    }
}

impl Health {
    pub fn new(found: Found, way: Way, answered: Option<Duration>) -> Self {
        let status = Status::of(found, way).with_stops();
        let code = status.reason.as_ref().map(|why| why.code.as_str());
        let cause = code.map(|code| {
            let known = Cause::ALL.iter().find(|cause| cause.as_str() == code);
            *known.unwrap_or(&Cause::Unknown)
        });
        let image = match cause {
            Some(Cause::Preparing | Cause::DeveloperImage | Cause::NoInternet) => Some(false),
            _ => status.developer_image,
        };
        let is_low = status.battery.is_some_and(|percent| percent <= LOW);
        let stops = [
            (!status.connected, Stop::Unreachable),
            (status.locked == Some(true), Stop::Locked),
            (
                matches!(cause, Some(Cause::Asks | Cause::AsksLocation)),
                Stop::IosAsks,
            ),
            (is_low && status.charging != Some(true), Stop::LowBattery),
            (status.developer_mode == Some(false), Stop::DeveloperModeOff),
            (image == Some(false), Stop::DeveloperImageMissing),
        ];
        let stops = stops.into_iter().filter(|(stops, _)| *stops);
        Self {
            connected: status.connected,
            way: status.way.into(),
            online: status.online.into(),
            locked: status.locked.into(),
            battery: status.battery.into(),
            charging: status.charging.into(),
            developer_mode: status.developer_mode.into(),
            developer_image: image.into(),
            answered_ms_ago: answered
                .map(|ago| u64::try_from(ago.as_millis()).unwrap_or(u64::MAX))
                .into(),
            stops: stops.map(|(_, stop)| stop).collect(),
            cause: cause.map(Into::into),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::control::Asks;

    fn found(connected: bool, error: Option<&str>) -> Found {
        Found {
            connected,
            error: error.map(Into::into),
            ..Found::new("saved", "tailscale")
        }
    }

    #[test]
    fn what_nobody_could_tell_is_unknown() {
        let health = Health::new(found(true, None), Way::default(), None);
        let said = json!(health);
        for field in [
            "way",
            "online",
            "locked",
            "battery",
            "charging",
            "answered_ms_ago",
        ] {
            assert_eq!(said[field], "unknown", "{field}");
        }
        assert_eq!((&said["stops"], &said["cause"]), (&json!([]), &json!(null)));
    }

    #[test]
    fn a_question_of_ios_stops_a_task() {
        for asks in Asks::ALL {
            let found = found(true, Some(asks.as_str()));
            let health = Health::new(found, Way::default(), None);
            assert_eq!(json!(health)["stops"], json!(["ios_asks"]));
            assert!(
                health
                    .cause
                    .unwrap()
                    .next
                    .starts_with("Answer it on the iPhone")
            );
        }
    }

    #[test]
    fn it_says_in_advance_what_would_stop_a_task() {
        let state = |battery, charging, locked| {
            let found = Found {
                battery: Some(battery),
                charging,
                locked: Some(locked),
                ..found(true, None)
            };
            Health::new(found, Way::default(), None).stops
        };
        assert_eq!(state(21, Some(false), false), []);
        assert_eq!(state(20, Some(true), false), []);
        assert_eq!(state(20, None, false), [Stop::LowBattery]);
        assert_eq!(
            state(5, Some(false), true),
            [Stop::Locked, Stop::LowBattery]
        );

        let preparing = found(true, Some("Mounting Apple's developer disk image"));
        let preparing = Health::new(preparing, Way::default(), None);
        assert_eq!(preparing.stops, [Stop::DeveloperImageMissing]);
        assert_eq!(preparing.cause.unwrap().code, "preparing");
    }

    #[test]
    fn it_never_repeats_an_address_or_a_name() {
        for error in [
            "cannot connect to 100.64.0.1:49152: connection refused",
            "something new at 100.64.0.1 of somebody@example.com",
            "the pairing file: /Users/somebody/iphone.plist is damaged",
        ] {
            let health = Health::new(found(false, Some(error)), Way::default(), None);
            assert_eq!(health.stops[0], Stop::Unreachable);
            let said = json!(health).to_string();
            for secret in ["100.64", "somebody", "example.com", "plist"] {
                assert!(!said.contains(secret), "{said}");
            }
            assert!(said.contains("next"), "{said}");
        }
    }
}
