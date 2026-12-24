//! Control through the developer services built into iOS 27. Nothing is
//! installed on the iPhone and nothing needs signing.

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use idevice::{
    IdeviceError, IdeviceService, ReadWrite, RemoteXpcClient, RsdService,
    core_device::{
        AppServiceClient, ImageFormat, PasteboardServiceClient, ScreenCaptureServiceClient,
        hid::{ButtonState, IndigoHidClient, UniversalHidServiceClient},
    },
    core_device_proxy::CoreDeviceProxy,
    mobile_image_mounter::ImageMounter,
    provider::IdeviceProvider,
    remote_pairing::{
        RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native,
    },
    rsd::RsdHandshake,
    tcp::{adapter::Adapter, handle::AdapterHandle},
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection},
};
use sha2::{Digest, Sha384};
use tokio::{net::TcpStream, time::timeout};

use crate::{
    developer_image::DeveloperImage,
    media,
    phone::{Error, Node, Phone, Point, Reach, Result},
};

const LABEL: &str = "orchardhand";
/// Where iOS usually listens for computers that are already paired.
pub const REMOTE_PAIRING_PORT: u16 = 49152;
const TUNNEL_SERVICE: &str = "com.apple.internal.dt.coredevice.untrusted.tunnelservice";
/// USB keyboard usages.
const LEFT_COMMAND: u64 = 0xE3;
const V: u64 = 0x19;
/// USB consumer page and its power button.
const POWER: (u64, u64) = (0x0C, 0x30);
const CLIPBOARD: &str = "general";

/// Where the iPhone is.
pub enum NativeAt {
    Cable,
    Network {
        host: IpAddr,
        port: u16,
        pairing_file: PathBuf,
    },
}

impl Reach for NativeAt {
    type Phone = Native;

    async fn reach(&self) -> Result<Native> {
        let mut phone = match self {
            Self::Cable => Native::over_usb().await?,
            Self::Network {
                host,
                port,
                pairing_file,
            } => Native::over_network(*host, *port, pairing_file).await?,
        };
        phone.prepare().await?;
        Ok(phone)
    }
}

pub struct Native {
    adapter: AdapterHandle,
    rsd: RsdHandshake,
    rsd_port: u16,
}

fn connect_error(e: IdeviceError) -> Error {
    Error::Connect(e.to_string())
}

fn device_error(e: IdeviceError) -> Error {
    Error::Device(e.to_string())
}

/// For failures after an action started. The iPhone does not acknowledge input.
fn uncertain(e: IdeviceError) -> Error {
    Error::Uncertain(e.to_string())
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
    pub async fn over_network(host: IpAddr, port: u16, pairing_file: &Path) -> Result<Self> {
        let mut pairing = RpPairingFile::read_from_file(pairing_file)
            .await
            .map_err(|e| Error::Invalid(format!("cannot read the pairing file: {e}")))?;
        let mut pairing_client =
            RemotePairingClient::new(RpPairingSocket::new(dial(host, port).await?), LABEL);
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
        let rsd = discover(&mut adapter, port).await?;
        Ok(Self {
            adapter,
            rsd,
            rsd_port: port,
        })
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

    /// Make sure the iPhone can be controlled. The developer services come from
    /// a disk image that is gone after every restart, so mount it again when
    /// they are missing.
    pub async fn prepare(&mut self) -> Result<()> {
        if self.is_ready() {
            return Ok(());
        }
        let mut mounter = self.mounter().await?;
        if !mounter
            .query_developer_mode_status()
            .await
            .map_err(mount_error)?
        {
            return Err(mount_error(IdeviceError::DeveloperModeNotEnabled));
        }
        eprintln!("Mounting Apple's developer disk image, needed after every restart...");
        self.mount(&DeveloperImage::load().await?).await?;
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            self.rsd = discover(&mut self.adapter, self.rsd_port).await?;
            if self.is_ready() {
                return Ok(());
            }
        }
        Err(Error::Device(
            "the developer disk image is mounted, but its services did not start".into(),
        ))
    }

    fn is_ready(&self) -> bool {
        [
            ScreenCaptureServiceClient::<Box<dyn ReadWrite>>::rsd_service_name(),
            UniversalHidServiceClient::<Box<dyn ReadWrite>>::rsd_service_name(),
        ]
        .iter()
        .all(|service| self.rsd.services.contains_key(&**service))
    }

    async fn mounter(&mut self) -> Result<ImageMounter> {
        ImageMounter::connect_rsd(&mut self.adapter, &mut self.rsd)
            .await
            .map_err(mount_error)
    }

    /// Apple signs the image for one iPhone. The iPhone may still have that
    /// signature; otherwise its chip ID is sent to Apple to get a new one.
    async fn mount(&mut self, files: &DeveloperImage) -> Result<()> {
        let digest = Sha384::digest(&files.image).to_vec();
        let known = self
            .mounter()
            .await?
            .query_personalization_manifest("DeveloperDiskImage", digest)
            .await;
        // The iPhone closes the connection when it has no signature.
        let mut mounter = self.mounter().await?;
        let signature = match known {
            Ok(signature) => signature,
            Err(_) => {
                let chip = self
                    .rsd
                    .properties
                    .get("UniqueChipID")
                    .and_then(plist::Value::as_unsigned_integer)
                    .ok_or_else(|| Error::Device("the iPhone did not report its chip ID".into()))?;
                let manifest: plist::Dictionary = plist::from_bytes(&files.manifest)
                    .map_err(|e| Error::Invalid(format!("bad build manifest: {e}")))?;
                eprintln!("Asking Apple to sign it for this iPhone...");
                mounter
                    .get_manifest_from_tss(&manifest, chip)
                    .await
                    .map_err(mount_error)?
            }
        };
        mounter
            .upload_image("Personalized", &files.image, signature.clone())
            .await
            .map_err(mount_error)?;
        mounter
            .mount_image(
                "Personalized",
                signature,
                Some(files.trust_cache.clone()),
                None,
            )
            .await
            .map_err(mount_error)
    }
}

async fn discover(adapter: &mut AdapterHandle, port: u16) -> Result<RsdHandshake> {
    let stream = adapter
        .connect(port)
        .await
        .map_err(|e| Error::Connect(e.to_string()))?;
    RsdHandshake::new(stream).await.map_err(connect_error)
}

fn mount_error(e: IdeviceError) -> Error {
    Error::Device(match e {
        IdeviceError::DeveloperModeNotEnabled => {
            "turn on Developer Mode in Settings > Privacy & Security".into()
        }
        IdeviceError::DeviceLocked => "unlock the iPhone once, then try again".into(),
        e => format!("cannot mount the developer disk image: {e}"),
    })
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
        if !self.is_ready() {
            return Err(Error::Device("developer services are missing".into()));
        }
        Ok("ready (native)".into())
    }

    async fn read(&mut self) -> Result<Vec<Node>> {
        Err(Error::Unsupported("reading the screen as text", "native"))
    }

    async fn screenshot(&mut self) -> Result<Vec<u8>> {
        ScreenCaptureServiceClient::connect_rsd(&mut self.adapter, &mut self.rsd)
            .await
            .map_err(device_error)?
            .take_screenshot(None, ImageFormat::Png)
            .await
            .map_err(device_error)
    }

    async fn tap(&mut self, at: Point) -> Result<()> {
        let mut stream = media::start(&mut self.adapter, &mut self.rsd).await?;
        stream.wait_until_live().await;
        let sent = async {
            UniversalHidServiceClient::connect_rsd(&mut self.adapter, &mut self.rsd)
                .await
                .map_err(device_error)?
                .tap(to_hid(at.x()), to_hid(at.y()))
                .await
                .map_err(uncertain)
        }
        .await;
        stream.stop().await;
        sent
    }

    async fn open(&mut self, bundle_id: &str) -> Result<()> {
        AppServiceClient::connect_rsd(&mut self.adapter, &mut self.rsd)
            .await
            .map_err(device_error)?
            .launch_application(bundle_id, &[], false, false, None, None, None)
            .await
            .map_err(uncertain)?;
        Ok(())
    }

    async fn lock(&mut self) -> Result<()> {
        self.press(&[Press::Button(POWER)], Duration::from_millis(200))
            .await
    }

    /// Key presses would go through the layout the iPhone has selected, so on a
    /// Korean keyboard "wifi" becomes "쟈랴". Pasting always gives the exact text.
    async fn type_text(&mut self, text: &str) -> Result<()> {
        PasteboardServiceClient::connect_rsd(&mut self.adapter, &mut self.rsd)
            .await
            .map_err(device_error)?
            .set_text(text, CLIPBOARD)
            .await
            .map_err(uncertain)?;
        self.press(
            &[Press::Key(LEFT_COMMAND), Press::Key(V)],
            Duration::from_millis(50),
        )
        .await
        // The clipboard already changed, so this is no longer "nothing happened".
        .map_err(|e| match e {
            Error::Uncertain(_) => e,
            e => Error::Uncertain(format!("only the clipboard changed: {e}")),
        })
    }
}

enum Press {
    Key(u64),
    Button((u64, u64)),
}

impl Native {
    /// Hold everything down together, then let go in reverse order.
    async fn press(&mut self, presses: &[Press], hold: Duration) -> Result<()> {
        let mut stream = media::start(&mut self.adapter, &mut self.rsd).await?;
        stream.wait_until_live().await;
        let sent = async {
            let mut hid = IndigoHidClient::connect_rsd(&mut self.adapter, &mut self.rsd)
                .await
                .map_err(device_error)?;
            let down = presses.iter().map(|p| (p, ButtonState::Down));
            let up = presses.iter().rev().map(|p| (p, ButtonState::Up));
            for (press, state) in down.chain(up) {
                match press {
                    Press::Key(usage) => hid.send_keyboard(*usage, state).await,
                    Press::Button((page, usage)) => hid.send_button(*page, *usage, state).await,
                }
                .map_err(uncertain)?;
                tokio::time::sleep(hold).await;
            }
            Ok(())
        }
        .await;
        stream.stop().await;
        sent
    }
}

fn to_hid(fraction: f64) -> u16 {
    (fraction * f64::from(u16::MAX)).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_map_to_the_full_range() {
        assert_eq!([to_hid(0.0), to_hid(0.5), to_hid(1.0)], [0, 32768, 65535]);
    }
}
