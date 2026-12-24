//! `ohand devices`: which iPhones can be used. It only asks and changes nothing,
//! so a missing developer image stays missing.

use std::time::Duration;

use idevice::{
    mobile_image_mounter::ImageMounter,
    usbmuxd::{Connection, UsbmuxdConnection},
};
use serde::Serialize;
use tokio::time::timeout;

use super::saved::Address;
use crate::{media, native::Native, phone::Phone};

const CONNECT: Duration = Duration::from_secs(30);
const ASK: Duration = Duration::from_secs(10);

/// `None` means that nobody could tell.
#[derive(Debug, PartialEq, Serialize)]
pub struct Found {
    /// `saved` for the one from `ohand use`, or the end of the identifier.
    pub iphone: String,
    pub over: &'static str,
    pub connected: bool,
    pub developer_mode: Option<bool>,
    pub developer_image: Option<bool>,
    pub error: Option<String>,
}

impl Found {
    fn new(iphone: String, over: &'static str) -> Self {
        Self {
            iphone,
            over,
            connected: false,
            developer_mode: None,
            developer_image: None,
            error: None,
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
            self.over.into(),
            if self.connected {
                "connected"
            } else {
                "not connected"
            }
            .into(),
        ];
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
        parts.join("  ")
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

pub async fn list(saved: Option<&Address>) -> Vec<Found> {
    let mut found = Vec::new();
    if let Some(address) = saved {
        found.push(over_tailscale(address).await);
    }
    found.extend(over_cable().await);
    found
}

async fn over_cable() -> Vec<Found> {
    let devices = timeout(ASK, async {
        let mut mux = UsbmuxdConnection::default().await.ok()?;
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
            ..Found::new(masked(&d.udid), "cable")
        })
        .collect()
}

async fn over_tailscale(address: &Address) -> Found {
    let mut found = Found::new("saved".into(), "tailscale");
    let connecting = Native::over_network(address.host, address.port, &address.pairing_file);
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
    fn what_nobody_could_tell_is_unknown() {
        let mut found = Found::new("saved".into(), "tailscale");
        assert_eq!(found.line(), "saved  tailscale  not connected");
        found.connected = true;
        found.developer_image = Some(false);
        let line = found.line();
        assert!(line.contains("Developer Mode: unknown"), "{line}");
        assert!(line.contains("developer image: missing"), "{line}");
    }
}
