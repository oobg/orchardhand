//! Control through the developer services built into iOS 27. Nothing is
//! installed on the iPhone and nothing needs signing.

use std::{net::IpAddr, path::Path, time::Duration};

use idevice::{
    IdeviceError, IdeviceService, RemoteXpcClient, RsdService,
    core_device::{
        ImageFormat, ScreenCaptureServiceClient,
        hid::{ButtonState, IndigoHidClient, UniversalHidServiceClient},
    },
    core_device_proxy::CoreDeviceProxy,
    provider::IdeviceProvider,
    remote_pairing::{
        RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native,
    },
    rsd::RsdHandshake,
    tcp::{adapter::Adapter, handle::AdapterHandle},
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection},
};
use tokio::{net::TcpStream, time::timeout};

use crate::{
    media,
    phone::{Error, Node, Phone, Point, Result},
};

const LABEL: &str = "orchardhand";
/// Where iOS listens for computers that are already paired.
const REMOTE_PAIRING_PORT: u16 = 49152;
const TUNNEL_SERVICE: &str = "com.apple.internal.dt.coredevice.untrusted.tunnelservice";
const LEFT_SHIFT: u64 = 0xE1;

pub struct Native {
    adapter: AdapterHandle,
    rsd: RsdHandshake,
}

fn connect_error(e: IdeviceError) -> Error {
    Error::Connect(e.to_string())
}

fn device_error(e: IdeviceError) -> Error {
    Error::Device(e.to_string())
}

/// The only iPhone connected by cable.
pub async fn usb_provider() -> Result<Box<dyn IdeviceProvider>> {
    let mut mux = UsbmuxdConnection::default().await.map_err(|_| {
        Error::Connect(
            "usbmuxd is not running. Windows needs the Apple Devices app, Linux needs usbmuxd"
                .into(),
        )
    })?;
    let mut devices = mux.get_devices().await.map_err(connect_error)?;
    devices.retain(|d| d.connection_type == Connection::Usb);
    match devices.as_slice() {
        [device] => {
            let addr = UsbmuxdAddr::from_env_var()
                .map_err(|e| Error::Invalid(format!("USBMUXD_SOCKET_ADDRESS: {e}")))?;
            Ok(Box::new(device.to_provider(addr, LABEL)))
        }
        [] => Err(Error::Connect("no iPhone is connected by cable".into())),
        _ => Err(Error::Invalid("connect only one iPhone by cable".into())),
    }
}

impl Native {
    pub async fn over_usb() -> Result<Self> {
        let provider = usb_provider().await?;
        let proxy = CoreDeviceProxy::connect(&*provider)
            .await
            .map_err(connect_error)?;
        let port = proxy.tunnel_info().server_rsd_port;
        let adapter = proxy.create_software_tunnel().map_err(connect_error)?;
        Self::handshake(adapter, port).await
    }

    /// Connect without a cable, using a pairing file made by [`Native::pair`].
    pub async fn over_network(host: IpAddr, pairing_file: &Path) -> Result<Self> {
        let mut pairing = RpPairingFile::read_from_file(pairing_file)
            .await
            .map_err(|e| Error::Invalid(format!("cannot read the pairing file: {e}")))?;
        let mut pairing_client = RemotePairingClient::new(
            RpPairingSocket::new(dial(host, REMOTE_PAIRING_PORT).await?),
            LABEL,
        );
        // Only prove the existing pairing. Falling back to a new one would put
        // a surprise prompt on the phone.
        pairing_client
            .attempt_pair_verify()
            .await
            .map_err(connect_error)?;
        pairing_client
            .validate_pairing(&mut pairing)
            .await
            .map_err(connect_error)?;
        let port = pairing_client
            .create_tcp_listener()
            .await
            .map_err(connect_error)?;
        let tunnel =
            connect_tls_psk_tunnel_native(dial(host, port).await?, pairing_client.encryption_key())
                .await
                .map_err(connect_error)?;
        let bad = |_| Error::Connect("the iPhone sent a bad tunnel address".into());
        let ours: IpAddr = tunnel.info.client_address.parse().map_err(bad)?;
        let theirs: IpAddr = tunnel.info.server_address.parse().map_err(bad)?;
        let port = tunnel.info.server_rsd_port;
        let adapter = Adapter::new(Box::new(tunnel.into_inner()), ours, theirs);
        Self::handshake(adapter, port).await
    }

    async fn handshake(adapter: Adapter, port: u16) -> Result<Self> {
        let mut adapter = adapter.to_async_handle();
        let stream = adapter
            .connect(port)
            .await
            .map_err(|e| Error::Connect(e.to_string()))?;
        let rsd = RsdHandshake::new(stream).await.map_err(connect_error)?;
        Ok(Self { adapter, rsd })
    }

    /// Create the pairing that [`Native::over_network`] needs. Works over the
    /// cable, and the iPhone may ask its owner to allow it.
    pub async fn pair(&mut self, name: &str) -> Result<RpPairingFile> {
        let port = self
            .rsd
            .services
            .get(TUNNEL_SERVICE)
            .ok_or_else(|| Error::Device("the pairing service is missing".into()))?
            .port;
        let stream = self
            .adapter
            .connect(port)
            .await
            .map_err(|e| Error::Connect(e.to_string()))?;
        let mut xpc = RemoteXpcClient::new(stream).await.map_err(connect_error)?;
        xpc.do_handshake().await.map_err(connect_error)?;
        xpc.recv_root().await.map_err(connect_error)?;
        let mut pairing = RpPairingFile::generate(name);
        RemotePairingClient::new(xpc, name)
            .connect(&mut pairing, async || "000000".to_string())
            .await
            .map_err(device_error)?;
        Ok(pairing)
    }

    /// Developer services appear only while a developer disk image is mounted.
    fn require(&self, service: &str) -> Result<()> {
        if self.rsd.services.contains_key(service) {
            return Ok(());
        }
        Err(Error::Device(
            "developer services are missing. Turn on Developer Mode and mount the \
             iOS 27 developer disk image"
                .into(),
        ))
    }
}

async fn dial(host: IpAddr, port: u16) -> Result<TcpStream> {
    match timeout(Duration::from_secs(10), TcpStream::connect((host, port))).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(e)) => Err(Error::Connect(e.kind().to_string())),
        Err(_) => Err(Error::Connect("timed out".into())),
    }
}

impl Phone for Native {
    async fn status(&mut self) -> Result<String> {
        self.require(&ScreenCaptureServiceClient::rsd_service_name())?;
        self.require(&UniversalHidServiceClient::rsd_service_name())?;
        Ok("ready (native)".into())
    }

    async fn read(&mut self) -> Result<Vec<Node>> {
        Err(Error::Unsupported("reading the screen as text", "native"))
    }

    async fn screenshot(&mut self) -> Result<Vec<u8>> {
        self.require(&ScreenCaptureServiceClient::rsd_service_name())?;
        ScreenCaptureServiceClient::connect_rsd(&mut self.adapter, &mut self.rsd)
            .await
            .map_err(device_error)?
            .take_screenshot(None, ImageFormat::Png)
            .await
            .map_err(device_error)
    }

    async fn tap(&mut self, at: Point) -> Result<()> {
        self.require(&UniversalHidServiceClient::rsd_service_name())?;
        let stream = media::start(&mut self.adapter, &mut self.rsd).await?;
        settle().await;
        let sent = async {
            UniversalHidServiceClient::connect_rsd(&mut self.adapter, &mut self.rsd)
                .await?
                .tap(to_hid(at.x()), to_hid(at.y()))
                .await
        }
        .await;
        stream.stop().await;
        sent.map_err(device_error)
    }

    async fn type_text(&mut self, text: &str) -> Result<()> {
        // Check everything first so a bad character never leaves half a sentence.
        let keys = text
            .chars()
            .map(|c| {
                key(c).ok_or(Error::Unsupported(
                    "typing characters outside US ASCII",
                    "native",
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        self.require(&IndigoHidClient::rsd_service_name())?;
        let stream = media::start(&mut self.adapter, &mut self.rsd).await?;
        settle().await;
        let sent = async {
            let mut hid = IndigoHidClient::connect_rsd(&mut self.adapter, &mut self.rsd).await?;
            for (usage, shift) in keys {
                if shift {
                    hid.send_keyboard(LEFT_SHIFT, ButtonState::Down).await?;
                }
                hid.send_keyboard(usage, ButtonState::Down).await?;
                hid.send_keyboard(usage, ButtonState::Up).await?;
                if shift {
                    hid.send_keyboard(LEFT_SHIFT, ButtonState::Up).await?;
                }
                tokio::time::sleep(Duration::from_millis(12)).await;
            }
            Ok(())
        }
        .await;
        stream.stop().await;
        sent.map_err(device_error)
    }
}

/// iOS needs a moment after the stream opens before it accepts input.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

fn to_hid(fraction: f64) -> u16 {
    (fraction * f64::from(u16::MAX)).round() as u16
}

/// USB keyboard usage on a US layout, and whether Shift is held.
fn key(c: char) -> Option<(u64, bool)> {
    const PLAIN: &str = "abcdefghijklmnopqrstuvwxyz1234567890\n\u{1b}\u{8}\t -=[]\\\u{0};'`,./";
    const SHIFT: &str =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ!@#$%^&*()\u{0}\u{0}\u{0}\u{0}\u{0}_+{}|\u{0}:\"~<>?";
    if c.is_control() && !matches!(c, '\n' | '\t') {
        return None;
    }
    let find = |row: &str| row.chars().position(|k| k == c).map(|i| i as u64 + 0x04);
    find(PLAIN)
        .map(|usage| (usage, false))
        .or_else(|| find(SHIFT).map(|usage| (usage, true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_the_usb_table() {
        for (c, want) in [
            ('a', (0x04, false)),
            ('Z', (0x1D, true)),
            ('1', (0x1E, false)),
            ('0', (0x27, false)),
            (')', (0x27, true)),
            ('\n', (0x28, false)),
            ('\t', (0x2B, false)),
            (' ', (0x2C, false)),
            ('_', (0x2D, true)),
            ('\\', (0x31, false)),
            (';', (0x33, false)),
            ('"', (0x34, true)),
            ('~', (0x35, true)),
            ('?', (0x38, true)),
        ] {
            assert_eq!(key(c), Some(want), "{c:?}");
        }
        for c in ['가', 'é', '\0', '\u{1b}'] {
            assert_eq!(key(c), None, "{c:?}");
        }
    }

    #[test]
    fn corners_map_to_the_full_range() {
        assert_eq!([to_hid(0.0), to_hid(0.5), to_hid(1.0)], [0, 32768, 65535]);
    }
}
