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
    lockdown::LockdownClient,
    provider::IdeviceProvider,
    remote_pairing::{RemotePairingClient, RpPairingFile, errors::RemotePairingError},
    rsd::RsdHandshake,
    tcp::{adapter::Adapter, handle::AdapterHandle},
    tunnel::CdTunnel,
    usbmuxd::{Connection, UsbmuxdAddr},
};
use tokio::{io::BufWriter, net::TcpStream, time::timeout};

use crate::{
    identity::{Overheard, Paired, Pairing, Proved},
    image_restore::{self, Say},
    media::{self, open_service},
    phone::{Error, Node, Phone, Point, Reach, Result},
    proxy::LocalProxy,
    serve::clients::clean_name,
    steps::Steps,
    tunnel_tls,
};

const LABEL: &str = "orchardhand";
/// Where iOS usually listens for computers that are already paired.
pub const REMOTE_PAIRING_PORT: u16 = 49152;
const TUNNEL_SERVICE: &str = "com.apple.internal.dt.coredevice.untrusted.tunnelservice";
/// For the whole way to the iPhone. A proxy can accept a connection and then
/// stay silent.
const CONNECT: Duration = Duration::from_secs(30);
/// What to do when a proxy does not open the way for the tunnel. That is up to whoever runs
/// the proxy, so there is nothing here to get around it.
const ASK_PROXY: &str = "Ask whoever runs the proxy to allow it, or run `ohand serve` on another \
    computer in your tailnet and connect to that";
const FIREWALL: &str = "A firewall or a proxy on the way may block it";
const CLOSED: &str = "The iPhone or something on the way ended it. If this happens every time, run \
    `ohand serve` on another computer in your tailnet and connect to that";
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

pub(crate) fn connect_error(e: IdeviceError) -> Error {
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

/// Where this computer lists and reaches what is on the cable.
pub(crate) fn usbmuxd() -> Result<UsbmuxdAddr> {
    UsbmuxdAddr::from_env_var().map_err(|e| Error::Invalid(format!("USBMUXD_SOCKET_ADDRESS: {e}")))
}

/// The only iPhone connected by cable.
pub async fn usb_provider() -> Result<Box<dyn IdeviceProvider>> {
    let addr = usbmuxd()?;
    let mut mux = addr.connect(0).await.map_err(|_| {
        Error::Connect(
            "usbmuxd is not running. Windows needs the Apple Devices app, Linux needs usbmuxd"
                .into(),
        )
    })?;
    let mut devices = mux.get_devices().await.map_err(connect_error)?;
    devices.retain(|d| d.connection_type == Connection::Usb);
    match devices.as_slice() {
        [device] => Ok(Box::new(device.to_provider(addr, LABEL))),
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
        Self::handshake(cable_tunnel(proxy)?, port).await
    }

    /// Connect without a cable, using a pairing file made by [`Native::pair`].
    /// With a proxy, every connection goes through it. Whoever answers has to
    /// prove that it is the iPhone that was paired.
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
        let pairing = steps
            .take("reading the pairing file", async {
                Pairing::read(pairing_file)
            })
            .await?;
        let name = format!("connecting to port {port}{through}");
        let stream = steps.take(name, dial(host, port, proxy)).await?;
        let mut iphone = steps
            .take("checking the iPhone's key", Proved::new(stream, &pairing))
            .await?;
        let port = steps
            .take("asking for a tunnel", iphone.tunnel_port())
            .await?;
        // A proxy may allow the first port and not this one.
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
            // Only the iPhone that proved itself knows this secret.
            tunnel_tls::connect(stream, iphone.secret())
                .await
                .map_err(|e| match e.kind() {
                    // Who closed it cannot be seen from here.
                    _ if is_closed(&e) => Error::Invalid(format!(
                        "the first connection worked, but the second one, for the tunnel, to port \
                         {port}{through} was closed when the encryption started. {CLOSED}"
                    )),
                    // The words come from `tunnel_tls`.
                    ErrorKind::InvalidData => Error::Connect(e.to_string()),
                    _ => connect_error(e.into()),
                })
        };
        let stream = steps.take(name, encrypting).await?;
        let opening = async {
            // Its small writes leave as one record.
            let tunnel = CdTunnel::handshake(BufWriter::new(stream)).await;
            tunnel.map_err(connect_error)
        };
        let tunnel = steps.take("opening the tunnel", opening).await?;
        let bad = |_| Error::Connect("the iPhone sent a bad tunnel address".into());
        let ours: IpAddr = tunnel.info.client_address.parse().map_err(bad)?;
        let theirs: IpAddr = tunnel.info.server_address.parse().map_err(bad)?;
        let port = tunnel.info.server_rsd_port;
        let adapter = network_tunnel(tunnel.into_inner().into_inner(), ours, theirs);
        steps
            .take(
                "listing the services in the tunnel",
                Self::handshake(adapter, port),
            )
            .await
    }

    async fn handshake(mut adapter: AdapterHandle, port: u16) -> Result<Self> {
        let rsd = discover(&mut adapter, port).await?;
        Ok(Self {
            adapter,
            rsd,
            rsd_port: port,
        })
    }

    /// The tunnel and what the iPhone offers in it, for services that this does
    /// not cover.
    pub fn into_tunnel(self) -> (AdapterHandle, RsdHandshake) {
        (self.adapter, self.rsd)
    }

    /// Create the pairing that [`Native::over_network`] needs. Works over the
    /// cable, and the iPhone may ask its owner to allow it.
    pub async fn pair(&mut self, name: &str) -> Result<Pairing> {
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
        let (xpc, heard) = Overheard::new(xpc);
        let mut client = RemotePairingClient::new(xpc, name);
        client
            .connect(&mut pairing, async || "000000".to_string())
            .await
            .map_err(|e| Error::Device(explain(e)))?;
        heard.finish(Paired::Asked, pairing, client.encryption_key())
    }

    /// What its owner calls it. `None` when it does not say so soon.
    pub async fn name(&mut self) -> Option<String> {
        let asking = async {
            let mut settings: LockdownClient =
                open_service(&mut self.adapter, &self.rsd).await.ok()?;
            let name = settings.get_value(Some("DeviceName"), None).await.ok()?;
            name.into_string()
        };
        let name = timeout(Duration::from_secs(5), asking).await.ok()??;
        // It goes to a terminal, and to an agent.
        name.chars()
            .any(char::is_alphanumeric)
            .then(|| clean_name(&name))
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

/// A new stream to one of the services in the tunnel. Nothing was sent yet.
pub(crate) async fn stream(
    adapter: &mut AdapterHandle,
    rsd: &RsdHandshake,
    service: &str,
) -> Result<Box<dyn ReadWrite>> {
    let service = rsd.services.get(service);
    let port = service
        .ok_or_else(|| Error::Device("it does not offer this service".into()))?
        .port;
    let stream = adapter.connect(port).await;
    Ok(Box::new(
        stream.map_err(|e| Error::Connect(e.kind().to_string()))?,
    ))
}

// An `Adapter` is 64 KiB large. A future that had one in it would take several times
// that from the stack, and so would every future around it. So only these two see it.

fn cable_tunnel(proxy: CoreDeviceProxy) -> Result<AdapterHandle> {
    let tunnel = proxy.create_software_tunnel();
    tunnel.map(Adapter::to_async_handle).map_err(connect_error)
}

fn network_tunnel(stream: impl ReadWrite + 'static, ours: IpAddr, theirs: IpAddr) -> AdapterHandle {
    Adapter::new(Box::new(stream), ours, theirs).to_async_handle()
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
pub(crate) async fn dial(host: IpAddr, port: u16, proxy: Option<LocalProxy>) -> Result<TcpStream> {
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

/// Prefer an explicit or saved proxy, then a direct route. Only a VM without
/// that route needs a proxy from its environment. Never try another way after
/// sending anything, even if the connection fails.
pub(crate) fn proxy_for(
    host: IpAddr,
    port: u16,
    configured: Option<LocalProxy>,
) -> Result<Option<LocalProxy>> {
    if configured.is_none()
        && let IpAddr::V4(ip) = host
        && crate::serve::tailnet::in_range(host)
        && !has_route(host, port)
    {
        return LocalProxy::from_env(ip, port);
    }
    Ok(configured)
}

fn only_tailscale(host: IpAddr, port: u16) -> Result<()> {
    if !host.is_ipv4() || !crate::serve::tailnet::in_range(host) {
        return Err(Error::Invalid(
            "give the iPhone's Tailscale IPv4 address, which starts with 100".into(),
        ));
    }
    if !has_route(host, port) {
        return Err(Error::Connect("Tailscale is not running here".into()));
    }
    Ok(())
}

/// Carriers use the addresses of Tailscale too, so this computer has to have one of
/// its own on the way there. Asking for the way sends nothing.
fn has_route(host: IpAddr, port: u16) -> bool {
    let ours = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|socket| {
        socket.connect((host, port))?;
        socket.local_addr()
    });
    ours.is_ok_and(|ours| ours.is_ipv4() && crate::serve::tailnet::in_range(ours.ip()))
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

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;
    use crate::{
        control::{Control, Limits, Link, iphone::Tailscale},
        identity::tests::{PORT as TUNNEL, Trick, answer, pairing},
    };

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
    /// that offers a tunnel, or someone else who plays a trick.
    async fn proxy_with_iphone(
        listener: TcpListener,
        second: Second,
        trick: Trick,
        ours: RpPairingFile,
    ) {
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(asked_port(&mut stream).await, 49152);
        stream.set_nodelay(true).unwrap();
        for piece in ["HTT", "P/1.1 200 OK\r\nVia: x\r", "\n\r", "\n"] {
            stream.write_all(piece.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (iphone, there) = tokio::io::duplex(64 * 1024);
        let iphone = answer(iphone, ours, trick);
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
        if trick == Trick::None {
            tokio::join!(iphone, carry, next);
            return;
        }
        let both = async { tokio::join!(iphone, carry) };
        tokio::select! {
            (got_more, _) = both => assert!(!got_more),
            () = next => panic!("someone else got a second connection"),
        }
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
    async fn fail(
        proxy: impl Future<Output = ()>,
        address: SocketAddr,
        pairing: &Pairing,
    ) -> (String, Vec<String>) {
        let name = format!("ohand-native-{}.plist", uuid::Uuid::new_v4());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, pairing.to_bytes()).unwrap();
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
                "to port 50123 through the proxy was closed when the encryption started",
            ),
            (
                Second::AcceptAndStaySilent,
                "encrypting the tunnel on port 50123",
                "did not answer in time",
            ),
        ] {
            let (listener, address) = listen().await;
            let pairing = pairing();
            let ours = pairing.ours.clone();
            let proxy = proxy_with_iphone(listener, second, Trick::None, ours);
            let (error, steps) = fail(proxy, address, &pairing).await;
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
            for done in ["port 49152", "the iPhone's key", "asking for a tunnel"] {
                let done = |l: &&String| l.starts_with("Done: ") && l.contains(done);
                assert!(steps.iter().any(|l| done(&l)), "{all}");
            }
            for secret in ["SECRET", "100.64", "127.0.0.1"] {
                assert!(!all.contains(secret), "{all}");
                assert!(!error.contains(secret), "{error}");
            }
        }
    }

    /// The check of the iPhone's key is part of every connection over the network.
    #[tokio::test]
    async fn someone_else_gets_no_tunnel() {
        for (trick, why) in [
            (Trick::OtherKey, "is not the iPhone that was paired"),
            (Trick::NoProof, "is not the iPhone that was paired"),
            (Trick::Refuses, "before it proved that it is your iPhone"),
        ] {
            let (listener, address) = listen().await;
            let pairing = pairing();
            let ours = pairing.ours.clone();
            let proxy = proxy_with_iphone(listener, Second::AcceptAndStaySilent, trick, ours);
            let (error, steps) = fail(proxy, address, &pairing).await;
            assert!(error.contains(why), "{error}");
            // Nobody can talk the user into a new pairing.
            assert!(!error.to_lowercase().contains("pair again"), "{error}");
            let last = steps.last().unwrap();
            assert!(
                last.starts_with("Failed: checking the iPhone's key"),
                "{last}"
            );
        }
    }

    /// Tokio gives its threads 2 MiB, and builds for tests need the most. This leaves
    /// half of that for what the pretend iPhone does not have.
    #[test]
    fn connecting_and_working_need_little_stack() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_stack_size(1024 * 1024)
            .enable_all()
            .build()
            .unwrap();
        let (listener, address) = runtime.block_on(listen());
        let pairing = pairing();
        let file =
            std::env::temp_dir().join(format!("ohand-native-{}.plist", uuid::Uuid::new_v4()));
        std::fs::write(&file, pairing.to_bytes()).unwrap();
        // The other side does not have to be small.
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let iphone = proxy_with_iphone(listener, Second::CloseOnTls, Trick::None, pairing.ours);
            runtime.unwrap().block_on(Box::pin(iphone));
        });
        let host = "100.64.0.1".parse().unwrap();
        let reach = Tailscale::new(host, file.clone()).proxy(LocalProxy::http(address).unwrap());
        runtime.block_on(async {
            let control = Control::start(reach, Limits::default());
            let why = async {
                loop {
                    if let Link::Down { error, .. } = control.link() {
                        break error;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            let why = timeout(Duration::from_secs(20), why).await.unwrap();
            assert!(why.contains("closed when the encryption started"), "{why}");

            let control = Control::start(crate::fake::Fake::default(), Limits::default());
            control.front().await.unwrap();
        });
        std::fs::remove_file(&file).unwrap();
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
        let (error, _) = fail(silent, address, &pairing()).await;
        assert!(
            error.contains("checking the iPhone's key: it did not answer in time"),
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
