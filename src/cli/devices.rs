//! `ohand devices`: which iPhones can be used. It only asks and changes nothing,
//! so a missing developer image stays missing.

use std::{path::Path, time::Duration};

use idevice::{mobile_image_mounter::ImageMounter, usbmuxd::Connection};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use super::{keeper, saved::Address};
use crate::{
    media,
    native::{self, Native},
    phone::Phone,
    plain,
    proxy::LocalProxy,
};

const CONNECT: Duration = Duration::from_secs(30);
const ASK: Duration = Duration::from_secs(10);

/// `None` means that nobody could tell.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// `saved` for the one from `ohand use`, or the end of the identifier.
    pub iphone: String,
    pub over: String,
    /// The proxy explicitly chosen for this iPhone, if any.
    pub proxy: Option<String>,
    /// The proxy is on another computer, which the user said to trust.
    #[serde(default)]
    pub proxy_trusted: bool,
    pub connected: bool,
    pub developer_mode: Option<bool>,
    pub developer_image: Option<bool>,
    pub locked: Option<bool>,
    /// In percent.
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    pub error: Option<String>,
}

impl Found {
    pub fn new(iphone: &str, over: &str) -> Self {
        Self {
            iphone: iphone.into(),
            over: over.into(),
            proxy: None,
            proxy_trusted: false,
            connected: false,
            developer_mode: None,
            developer_image: None,
            locked: None,
            battery: None,
            charging: None,
            error: None,
        }
    }

    pub fn through(self, proxy: Option<LocalProxy>) -> Self {
        // Report only a proxy the owner chose for this iPhone.
        let proxy = proxy.filter(|p| !p.is_automatic());
        Self {
            proxy: proxy.map(|p| p.to_string()),
            proxy_trusted: proxy.is_some_and(LocalProxy::is_trusted),
            ..self
        }
    }

    /// The background process has it and is in the middle of something.
    pub fn busy() -> Self {
        Self {
            connected: true,
            error: Some("in use right now".into()),
            ..Self::new("saved", "tailscale")
        }
    }

    pub fn line(&self) -> String {
        let state = |name: &str, on: Option<bool>, yes: &str, no: &str| {
            let state = match on {
                Some(true) => yes,
                Some(false) => no,
                None => "unknown",
            };
            format!("{name}: {state}")
        };
        let mut parts = vec![
            self.iphone.clone(),
            self.over.clone(),
            if self.connected {
                "connected"
            } else {
                "not connected"
            }
            .into(),
        ];
        if let Some(proxy) = &self.proxy {
            let word = if self.proxy_trusted { " (trusted)" } else { "" };
            parts.push(format!("proxy: {proxy}{word}"));
        }
        if self.connected {
            parts.push(state("Developer Mode", self.developer_mode, "on", "off"));
            parts.push(state(
                "developer image",
                self.developer_image,
                "mounted",
                "missing",
            ));
        }
        parts.extend(self.error.clone());
        parts.join(plain::gap())
    }
}

/// Enough to tell two iPhones apart, and not enough to name one.
fn masked(identifier: &str) -> String {
    let count = identifier.chars().count();
    let end: String = identifier
        .chars()
        .skip(count.saturating_sub(4))
        .filter(|_| count > 8)
        .collect();
    format!("****{end}")
}

/// The background process answers for the saved iPhone if it runs, because a
/// second connection could disturb the first.
pub async fn list(dir: &Path, saved: Option<&Address>) -> Vec<Found> {
    let mut found = Vec::new();
    match (keeper::describe(dir).await, saved) {
        (Some(kept), _) => found.push(kept),
        (None, Some(address)) => found.push(match keeper::claim_to_look(dir) {
            Ok(Some(_claim)) => over_tailscale(address).await,
            _ => Found {
                error: Some("another ohand process uses it".into()),
                ..Found::new("saved", "tailscale").through(address.proxy)
            },
        }),
        (None, None) => {}
    }
    found.extend(over_cable().await);
    found
}

async fn over_cable() -> Vec<Found> {
    let devices = timeout(ASK, async {
        let mut mux = native::usbmuxd().ok()?.connect(0).await.ok()?;
        mux.get_devices().await.ok()
    });
    devices
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.connection_type == Connection::Usb)
        .map(|d| Found {
            connected: true,
            ..Found::new(&masked(&d.udid), "cable")
        })
        .collect()
}

async fn over_tailscale(address: &Address) -> Found {
    let mut found = Found::new("saved", "tailscale").through(address.proxy);
    let proxy = address.proxy;
    let connecting = Native::over_network(address.host, address.port, &address.pairing_file, proxy);
    let mut phone = match timeout(CONNECT, connecting).await {
        Ok(Ok(phone)) => phone,
        Ok(Err(e)) => {
            found.error = Some(e.to_string());
            return found;
        }
        Err(_) => {
            found.error = Some("the iPhone did not answer in time".into());
            return found;
        }
    };
    found.connected = true;
    // The developer services come from the image.
    found.developer_image = Some(phone.status().await.is_ok());
    let mode = async {
        let mut mounter: ImageMounter = media::open_service(&mut phone.adapter, &phone.rsd)
            .await
            .ok()?;
        mounter.query_developer_mode_status().await.ok()
    };
    found.developer_mode = timeout(ASK, mode).await.ok().flatten();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_never_shown_whole() {
        assert_eq!(masked("00000000-0000000000001A2B"), "****1A2B");
        assert_eq!(masked("short"), "****");
    }

    #[test]
    fn only_a_proxy_chosen_for_the_iphone_is_shown() {
        let automatic = serde_json::from_str(r#"{"automatic":"http://127.0.0.1:1055"}"#).unwrap();
        let found = Found::new("saved", "tailscale").through(Some(automatic));
        assert_eq!(found, Found::new("saved", "tailscale"));

        let address = "http://198.18.0.1:1055";
        let found = found.through(Some(LocalProxy::trusted(address).unwrap()));
        assert_eq!(found.proxy.as_deref(), Some(address));
        assert!(found.proxy_trusted);
    }

    #[test]
    fn what_nobody_could_tell_is_unknown() {
        let mut found = Found::new("saved", "tailscale");
        assert_eq!(found.line(), "saved  tailscale  not connected");
        found.connected = true;
        found.developer_image = Some(false);
        let line = found.line();
        assert!(line.contains("Developer Mode: unknown"), "{line}");
        assert!(line.contains("developer image: missing"), "{line}");
    }
}
