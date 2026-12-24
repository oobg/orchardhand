//! Control through the developer services built into iOS 27. Nothing is
//! installed on the iPhone and nothing needs signing.

use std::{
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, UdpSocket},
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
    provider::IdeviceProvider,
    remote_pairing::{
        RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native,
        errors::RemotePairingError,
    },
    rsd::RsdHandshake,
    tcp::{adapter::Adapter, handle::AdapterHandle},
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection},
};
use tokio::{net::TcpStream, time::timeout};

use crate::{
    image_restore::{self, Say},
    media,
    phone::{Error, Node, Phone, Point, Reach, Result},
    proxy::LocalProxy,
    steps::Steps,
};

const LABEL: &str = "orchardhand";
/// Where iOS usually listens for computers that are already paired.
pub const REMOTE_PAIRING_PORT: u16 = 49152;
const TUNNEL_SERVICE: &str = "com.apple.internal.dt.coredevice.untrusted.tunnelservice";
/// For the whole way to the iPhone. A proxy can accept a connection and then
/// stay silent.
const CONNECT: Duration = Duration::from_secs(30);
/// What to do when a proxy does not carry the tunnel. That is up to whoever runs
/// the proxy, so there is nothing here to get around it.
const ASK_PROXY: &str = "Ask whoever runs the proxy to allow it, or run `ohand serve` on another \
    computer in your tailnet and connect to that";
const FIREWALL: &str = "A firewall or a proxy on the way may block it";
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
        proxy: Option<LocalProxy>,
    },
}

impl Reach for NativeAt {
    type Phone = Native;

    async fn reach(&self) -> Result<Native> {
        self.reach_in_steps(&Steps::new(&|_| {})).await
    }
}

impl NativeAt {
    /// Like [`Reach::reach`], and says how far it got.
    pub async fn reach_in_steps(&self, steps: &Steps<'_>) -> Result<Native> {
        let mut phone = match self {
            Self::Cable => {
                steps
                    .take("connecting over the cable", Native::over_usb())
                    .await?
            }
            Self::Network {
                host,
                port,
                pairing_file,
                proxy,
            } => {
                let work = Native::open(*host, *port, pairing_file, *proxy, steps);
                steps.within(CONNECT, work).await?
            }
        };
        steps
            .take("checking the developer services", phone.prepare())
            .await?;
        Ok(phone)
    }
}

pub struct Native {
    pub(crate) adapter: AdapterHandle,
    pub(crate) rsd: RsdHandshake,
    rsd_port: u16,
}

fn is_closed(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
    )
}

fn connect_error(e: IdeviceError) -> Error {
    Error::Connect(explain(e))
}

/// Only words of this program and of `idevice`. Many errors carry text from the
/// other side, which may not even be an iPhone.
fn explain(e: IdeviceError) -> String {
    match e {
        IdeviceError::Socket(e) if e.kind() == ErrorKind::UnexpectedEof => {
            "the other side closed the connection".into()
        }
        IdeviceError::Socket(e) => e.kind().to_string(),
        IdeviceError::RemotePairing(
            RemotePairingError::PairingRejected(_) | RemotePairingError::PairVerifyFailed,
        ) => "it refused the pairing".into(),
        IdeviceError::Timeout => "it did not answer in time".into(),
        IdeviceError::DeviceLocked => "the iPhone is locked".into(),
        IdeviceError::DeveloperModeNotEnabled => "Developer Mode is off".into(),
        IdeviceError::ServiceNotFound => "the iPhone does not offer this service".into(),
        IdeviceError::Rustls(_) => "the encryption could not start".into(),
        _ => "the answer was not what an iPhone sends".into(),
    }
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
    /// With a proxy, every connection goes through it.
    pub async fn over_network(
        host: IpAddr,
        port: u16,
        pairing_file: &Path,
        proxy: Option<LocalProxy>,
    ) -> Result<Self> {
        let steps = Steps::new(&|_| {});
        let work = Self::open(host, port, pairing_file, proxy, &steps);
        steps.within(CONNECT, work).await
    }

    async fn open(
        host: IpAddr,
        port: u16,
        pairing_file: &Path,
        proxy: Option<LocalProxy>,
        steps: &Steps<'_>,
    ) -> Result<Self> {
        let through = if proxy.is_some() {
            " through the proxy"
        } else {
            ""
        };
        let mut pairing = steps
            .take("reading the pairing file", async {
                RpPairingFile::read_from_file(pairing_file)
                    .await
                    .map_err(|e| Error::Invalid(format!("cannot read the pairing file: {e}")))
            })
            .await?;
        let name = format!("connecting to port {port}{through}");
        let stream = steps.take(name, dial(host, port, proxy)).await?;
        let mut client = RemotePairingClient::new(RpPairingSocket::new(stream), LABEL);
        // Only prove the existing pairing. Falling back to a new one would put
        // a surprise prompt on the phone.
        steps
            .take("greeting the iPhone", async {
                client.attempt_pair_verify().await.map_err(connect_error)
            })
            .await?;
        steps
            .take("proving the pairing", async {
                client
                    .validate_pairing(&mut pairing)
                    .await
                    .map_err(connect_error)
            })
            .await?;
        let port = steps
            .take("asking for a tunnel", async {
                client.create_tcp_listener().await.map_err(connect_error)
            })
            .await?;
        // A proxy may allow the first port and not this one, or look at the
        // first bytes and close the connection when they are encrypted.
        let name = format!("connecting to port {port} for the tunnel{through}");
        let connecting = async {
            dial(host, port, proxy).await.map_err(|e| match e {
                Error::Connect(why) if proxy.is_some() => Error::Invalid(format!(
                    "the first connection worked, but not the second one, for the tunnel: {why}. \
                     {ASK_PROXY}"
                )),
                Error::Connect(why) => Error::Invalid(format!(
                    "the first connection worked, but not the second one, for the tunnel, to port \
                     {port}: {why}. {FIREWALL}"
                )),
                e => e,
            })
        };
        let stream = steps.take(name, connecting).await?;
        let name = format!("encrypting the tunnel on port {port}");
        let encrypting = async {
            connect_tls_psk_tunnel_native(stream, client.encryption_key())
                .await
                .map_err(|e| match e {
                    IdeviceError::Socket(e) if proxy.is_some() && is_closed(&e) => {
                        Error::Invalid(format!(
                            "the proxy closed the tunnel connection to port {port} when the \
                             encryption started. {ASK_PROXY}"
                        ))
                    }
                    IdeviceError::Socket(e) if is_closed(&e) => Error::Invalid(format!(
                        "the first connection worked, but the second one, for the tunnel, to port \
                         {port} was closed when the encryption started. {FIREWALL}"
                    )),
                    e => connect_error(e),
                })
        };
        let tunnel = steps.take(name, encrypting).await?;
        let bad = |_| Error::Connect("the iPhone sent a bad tunnel address".into());
        let ours: IpAddr = tunnel.info.client_address.parse().map_err(bad)?;
        let theirs: IpAddr = tunnel.info.server_address.parse().map_err(bad)?;
        let port = tunnel.info.server_rsd_port;
        let adapter = Adapter::new(Box::new(tunnel.into_inner()), ours, theirs);
        steps
            .take(
                "listing the services in the tunnel",
                Self::handshake(adapter, port),
            )
            .await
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
            .map_err(|e| Error::Device(explain(e)))?;
        Ok(pairing)
    }

    /// Make sure the iPhone can be controlled. The developer services come from
    /// a disk image that is gone after every restart, so mount it again when
    /// they are missing.
    pub async fn prepare(&mut self) -> Result<()> {
        self.prepare_and_say(&|message| eprintln!("{message}"))
            .await
    }

    pub(crate) async fn prepare_and_say(&mut self, say: Say<'_>) -> Result<()> {
        if self.is_ready() {
            return Ok(());
        }
        image_restore::restore(&mut self.adapter, &self.rsd, say).await?;
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let found = timeout(
                Duration::from_secs(10),
                discover(&mut self.adapter, self.rsd_port),
            );
            self.rsd = found
                .await
                .map_err(|_| Error::Connect("the iPhone stopped answering".into()))??;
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
}

async fn discover(adapter: &mut AdapterHandle, port: u16) -> Result<RsdHandshake> {
    let stream = adapter
        .connect(port)
        .await
        .map_err(|e| Error::Connect(e.to_string()))?;
    RsdHandshake::new(stream).await.map_err(connect_error)
}

/// Every connection to an iPhone over a network begins here, so nothing can go
/// around Tailscale.
async fn dial(host: IpAddr, port: u16, proxy: Option<LocalProxy>) -> Result<TcpStream> {
    if let Some(proxy) = proxy {
        return proxy.connect(host, port).await;
    }
    only_tailscale(host, port)?;
    match timeout(Duration::from_secs(10), TcpStream::connect((host, port))).await {
        Ok(Ok(stream)) => {
            // Everything goes through this one connection in small pieces, and
            // each would otherwise wait until the one before it has arrived.
            let _ = stream.set_nodelay(true);
            Ok(stream)
        }
        Ok(Err(e)) => Err(Error::Connect(e.kind().to_string())),
        Err(_) => Err(Error::Connect("timed out".into())),
    }
}

/// Carriers use the addresses of Tailscale too, so this computer has to have one of
/// its own on the way there. Asking for the way sends nothing.
fn only_tailscale(host: IpAddr, port: u16) -> Result<()> {
    let is_v4 = |ip: IpAddr| ip.is_ipv4() && crate::serve::tailnet::in_range(ip);
    if !is_v4(host) {
        return Err(Error::Invalid(
            "give the iPhone's Tailscale IPv4 address, which starts with 100".into(),
        ));
    }
    let ours = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|socket| {
        socket.connect((host, port))?;
        socket.local_addr()
    });
    match ours {
        Ok(ours) if is_v4(ours.ip()) => Ok(()),
        _ => Err(Error::Connect("Tailscale is not running here".into())),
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
        let mut stream = media::start(&mut self.adapter, &self.rsd).await?;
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
        let mut stream = media::start(&mut self.adapter, &self.rsd).await?;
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
    use std::net::SocketAddr;

    use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    const TUNNEL: u16 = 50_123;

    /// What the proxy does with the second connection.
    #[derive(Clone, Copy)]
    enum Second {
        Refuse,
        /// Closes it when the first byte is the start of TLS.
        CloseOnTls,
        AcceptAndStaySilent,
    }

    /// Reads one byte at a time, because the next bytes are for the iPhone.
    async fn asked_port(stream: &mut TcpStream) -> u16 {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(stream.read_u8().await.unwrap());
        }
        let request = String::from_utf8(request).unwrap();
        let target = request.split(' ').nth(1).unwrap();
        target.strip_prefix("100.64.0.1:").unwrap().parse().unwrap()
    }

    /// An HTTP proxy whose answers arrive in odd pieces, and behind it an iPhone
    /// that offers a tunnel.
    async fn proxy_with_iphone(listener: TcpListener, second: Second) {
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(asked_port(&mut stream).await, 49152);
        stream.set_nodelay(true).unwrap();
        for piece in ["HTT", "P/1.1 200 OK\r\nVia: x\r", "\n\r", "\n"] {
            stream.write_all(piece.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (iphone, there) = tokio::io::duplex(64 * 1024);
        let iphone = offer_tunnel(iphone);
        let (mut from_iphone, mut to_iphone) = tokio::io::split(there);
        let (mut from_us, mut to_us) = stream.into_split();
        let carry = async {
            let to = async {
                let _ = tokio::io::copy(&mut from_us, &mut to_iphone).await;
                let _ = to_iphone.shutdown().await;
            };
            tokio::join!(to, async {
                // Never a whole message at once.
                let mut piece = [0; 7];
                while let Ok(n @ 1..) = from_iphone.read(&mut piece).await {
                    if to_us.write_all(&piece[..n]).await.is_err() {
                        break;
                    }
                }
            })
        };
        let next = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(asked_port(&mut stream).await, TUNNEL);
            match second {
                Second::Refuse => {
                    let no = b"HTTP/1.1 403 SECRET\r\n\r\n";
                    stream.write_all(no).await.unwrap();
                }
                _ => {
                    let yes = b"HTTP/1.1 200 OK\r\n\r\n";
                    stream.write_all(yes).await.unwrap();
                }
            }
            if matches!(second, Second::AcceptAndStaySilent) {
                let _ = stream.read_to_end(&mut Vec::new()).await;
            } else if matches!(second, Second::CloseOnTls) {
                let mut first = [0; 1024];
                assert!(stream.read(&mut first).await.unwrap() > 0);
                assert_eq!(first[0], 0x16);
            }
        };
        tokio::join!(iphone, carry, next);
    }

    /// The iPhone's side of proving a pairing, without checking anything.
    async fn offer_tunnel(stream: tokio::io::DuplexStream) {
        use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::Aead};
        use idevice::remote_pairing::RpPairingSocketProvider;
        use serde_json::json;

        let mut socket = RpPairingSocket::new_device(stream);
        let pairing = |parts: &[u8]| json!({"event": {"_0": {"pairingData": {"_0": {"data": B64.encode(parts)}}}}});
        socket.recv_plain().await.unwrap();
        let hello = json!({"response": {"_1": {"handshake": {"_0": {}}}}});
        socket.send_plain(hello, 0).await.unwrap();

        let message = socket.recv_plain().await.unwrap();
        let mut at = &message;
        for key in ["event", "_0", "pairingData", "_0", "data"] {
            at = &at.as_dictionary().unwrap()[key];
        }
        let parts = B64.decode(at.as_string().unwrap()).unwrap();
        // Its state, then its public key.
        assert_eq!(parts[..5], [6, 1, 1, 3, 32]);
        let theirs: [u8; 32] = parts[5..].try_into().unwrap();
        let secret = x25519_dalek::StaticSecret::from([5; 32]);
        let ours = x25519_dalek::PublicKey::from(&secret);
        let shared = secret.diffie_hellman(&theirs.into()).to_bytes();
        let answer = [&[6, 1, 2, 3, 32], &ours.as_bytes()[..]].concat();
        socket.send_plain(pairing(&answer), 1).await.unwrap();
        socket.recv_plain().await.unwrap();
        socket.send_plain(pairing(&[6, 1, 4]), 2).await.unwrap();

        socket.recv_plain().await.unwrap();
        let mut key = [0; 32];
        hkdf::Hkdf::<sha2::Sha512>::new(None, &shared)
            .expand(b"ServerEncrypt-main", &mut key)
            .unwrap();
        let answer = json!({"response": {"_1": {"createListener": {"port": TUNNEL}}}});
        let sealed = ChaCha20Poly1305::new(&key.into())
            .encrypt(&Nonce::default(), answer.to_string().as_bytes())
            .unwrap();
        socket.send_encrypted(sealed, 3).await.unwrap();
        // Keeps the connection open, as an iPhone does.
        let _ = socket.recv_plain().await;
    }

    #[tokio::test]
    async fn connects_to_nothing_outside_tailscale() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let error = dial(at.ip(), at.port(), None).await.unwrap_err();
        assert!(error.to_string().contains("Tailscale IPv4 address"));
        let reached = timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(reached.is_err(), "it connected anyway");
    }

    /// Returns the error and the steps.
    async fn fail(proxy: impl Future<Output = ()>, address: SocketAddr) -> (String, Vec<String>) {
        let name = format!("ohand-native-{}.plist", uuid::Uuid::new_v4());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, RpPairingFile::generate("test").to_bytes()).unwrap();
        let lines = std::sync::Mutex::new(Vec::new());
        let say = |line: &str| lines.lock().unwrap().push(line.to_owned());
        let steps = Steps::new(&say);
        let connecting = async {
            let host = "100.64.0.1".parse().unwrap();
            let proxy = LocalProxy::http(address).unwrap();
            let work = Native::open(host, 49152, &file, Some(proxy), &steps);
            steps.within(Duration::from_secs(3), work).await
        };
        let (result, ()) = tokio::join!(Box::pin(connecting), Box::pin(proxy));
        std::fs::remove_file(&file).unwrap();
        let error = result.err().unwrap().to_string();
        (error, lines.into_inner().unwrap())
    }

    async fn listen() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        (listener, address)
    }

    #[tokio::test]
    async fn says_how_far_it_got_when_the_proxy_stops_the_tunnel() {
        for (second, step, why) in [
            (
                Second::Refuse,
                "connecting to port 50123",
                "not the second one, for the tunnel: the proxy did not connect to port 50123",
            ),
            (
                Second::CloseOnTls,
                "encrypting the tunnel on port 50123",
                "the proxy closed the tunnel connection to port 50123",
            ),
            (
                Second::AcceptAndStaySilent,
                "encrypting the tunnel on port 50123",
                "did not answer in time",
            ),
        ] {
            let (listener, address) = listen().await;
            let (error, steps) = fail(proxy_with_iphone(listener, second), address).await;
            assert!(error.contains(why), "{error}");
            let stopped = !matches!(second, Second::AcceptAndStaySilent);
            // It is not the iPhone's fault, and there is something to do.
            assert_eq!(error.contains("cannot reach the iPhone"), !stopped);
            assert_eq!(error.contains("`ohand serve` on another"), stopped);
            let last = steps.last().unwrap();
            assert!(
                last.starts_with("Failed: ") && last.contains(step),
                "{last}"
            );
            let all = steps.join("\n");
            for done in ["port 49152", "greeting", "proving", "asking for a tunnel"] {
                let done = |l: &&String| l.starts_with("Done: ") && l.contains(done);
                assert!(steps.iter().any(|l| done(&l)), "{all}");
            }
            for secret in ["SECRET", "100.64", "127.0.0.1"] {
                assert!(!all.contains(secret), "{all}");
                assert!(!error.contains(secret), "{error}");
            }
        }
    }

    #[tokio::test]
    async fn gives_up_on_a_proxy_that_accepts_and_stays_silent() {
        let (listener, address) = listen().await;
        let silent = async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let yes = b"HTTP/1.1 200 OK\r\n\r\n";
            stream.write_all(yes).await.unwrap();
            // Until the other side gives up.
            let _ = stream.read_to_end(&mut Vec::new()).await;
        };
        let (error, _) = fail(silent, address).await;
        assert!(
            error.contains("greeting the iPhone: it did not answer in time"),
            "{error}"
        );
    }

    #[test]
    fn never_repeats_what_the_other_side_wrote() {
        let text = || "\u{1b}[2JSECRET".to_owned();
        for e in [
            RemotePairingError::PairingRejected(text()).into(),
            IdeviceError::UnexpectedResponse(text()),
            IdeviceError::UnknownErrorType(text()),
            IdeviceError::InternalError(text()),
        ] {
            let said = connect_error(e).to_string();
            assert!(
                !said.contains("SECRET") && !said.contains('\u{1b}'),
                "{said}"
            );
        }
        let refused = RemotePairingError::PairingRejected(text());
        let said = connect_error(refused.into()).to_string();
        assert!(said.contains("refused the pairing"), "{said}");
    }

    #[test]
    fn corners_map_to_the_full_range() {
        assert_eq!([to_hid(0.0), to_hid(0.5), to_hid(1.0)], [0, 32768, 65535]);
    }
}
