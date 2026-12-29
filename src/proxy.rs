//! Reach the iPhone through a SOCKS5 or HTTP proxy on this computer, or
//! through one nearby that the user trusts.
//!
//! Without root, Tailscale runs in userspace mode: it adds no network interface
//! and only offers such a proxy. <https://tailscale.com/docs/concepts/userspace-networking>

use std::{
    fmt, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    str::FromStr,
    time::Duration,
};

use ipnet::Ipv4Net;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

use crate::{
    phone::{Error, Result},
    serve::tailnet::in_range,
};

const TIMEOUT: Duration = Duration::from_secs(10);
/// Of the whole answer of an HTTP proxy, in bytes.
const LONGEST_ANSWER: usize = 8 * 1024;
const FORM: &str = "give an IP address and a port, e.g. 127.0.0.1:1055 for SOCKS5 or \
    http://127.0.0.1:1055 for HTTP";

/// A proxy on this computer, or a trusted one nearby. It only carries connections to Tailscale
/// IPv4 addresses, and a failure never leads to a direct connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "Saved", into = "Saved")]
pub struct LocalProxy {
    address: SocketAddr,
    http: bool,
    source: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Local,
    Trusted,
    Environment,
}

impl LocalProxy {
    /// A SOCKS5 proxy.
    pub fn new(address: SocketAddr) -> Result<Self> {
        Self {
            address,
            http: false,
            source: Source::Local,
        }
        .checked()
    }

    /// A proxy that understands HTTP `CONNECT`.
    pub fn http(address: SocketAddr) -> Result<Self> {
        Ok(Self {
            http: true,
            ..Self::new(address)?
        })
    }

    /// Like [`LocalProxy::from_str`], but also accepts a private address of
    /// another computer. Only for a proxy that the user said to trust: whoever
    /// runs it sees when and how much is sent, and can end the connection.
    pub fn trusted(text: &str) -> Result<Self> {
        Self {
            source: Source::Trusted,
            ..Self::read(text)?
        }
        .checked()
    }

    /// Whether the user had to say that they trust it.
    pub fn is_trusted(self) -> bool {
        self.source == Source::Trusted
    }

    pub(crate) fn is_automatic(self) -> bool {
        self.source == Source::Environment
    }

    /// Only for a tailnet destination without a direct route. Nothing from the
    /// environment is a reason to trust a proxy on another computer.
    pub(crate) fn from_env(host: Ipv4Addr, port: u16) -> Result<Option<Self>> {
        // In CGI, a request header can set HTTP_PROXY.
        if std::env::var_os("REQUEST_METHOD").is_some() {
            return Ok(None);
        }
        environment(host, port, variable)
    }

    /// Names are not looked up, so nothing can point them elsewhere.
    fn read(text: &str) -> Result<Self> {
        let http = text.strip_prefix("http://");
        let address = http.map_or(text, |rest| rest.strip_suffix('/').unwrap_or(rest));
        Ok(Self {
            address: address.parse().map_err(|_| Error::Invalid(FORM.into()))?,
            http: http.is_some(),
            source: Source::Local,
        })
    }

    fn checked(self) -> Result<Self> {
        let ip = self.address.ip();
        if ip.is_loopback() || self.is_trusted() && is_private(ip) {
            Ok(self)
        } else if is_private(ip) {
            Err(Error::Invalid(
                "the proxy is not on this computer. Whoever runs it sees when and how \
                 much is sent, and can end the connection. If you trust them, add --proxy-trusted"
                    .into(),
            ))
        } else {
            Err(Error::Invalid(
                "the proxy must be on this computer, e.g. 127.0.0.1:1055. With --proxy-trusted, a \
                 private IPv4 address works too"
                    .into(),
            ))
        }
    }

    pub(crate) async fn connect(self, host: IpAddr, port: u16) -> Result<TcpStream> {
        match host {
            IpAddr::V4(ip) if in_range(host) => {
                // The iPhone only just picked the tunnel port. Do not send it
                // to the proxy if it is excluded, or switch routes mid-session.
                if self.excludes(ip, port, variable) {
                    return Err(Error::Invalid(format!("NO_PROXY excludes port {port}")));
                }
                self.ask(ip, port, TIMEOUT).await
            }
            _ => Err(Error::Invalid(
                "with a proxy, give the iPhone's Tailscale IPv4 address, which starts with 100"
                    .into(),
            )),
        }
    }

    fn excludes(self, host: Ipv4Addr, port: u16, get: impl Fn(&str) -> Option<String>) -> bool {
        self.is_automatic() && excluded(host, port, get)
    }

    async fn ask(self, host: Ipv4Addr, port: u16, limit: Duration) -> Result<TcpStream> {
        // Without the address of the proxy, because people paste errors in public.
        let failed =
            |why: &str| Error::Connect(format!("the proxy did not connect to port {port}: {why}"));
        let asking = async {
            let mut stream = TcpStream::connect(self.address).await?;
            // See `dial` in native.rs.
            let _ = stream.set_nodelay(true);
            if self.http {
                http_connect(&mut stream, host, port).await?;
            } else {
                socks5(&mut stream, host, port).await?;
            }
            Ok::<_, io::Error>(stream)
        };
        match timeout(limit, asking).await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(e)) => Err(failed(&e.to_string())),
            Err(_) => Err(failed("timed out")),
        }
    }
}

fn variable(name: &str) -> Option<String> {
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

fn setting(name: &str, get: impl Fn(&str) -> Option<String>) -> Option<String> {
    [name, &name.to_ascii_lowercase()]
        .into_iter()
        .filter_map(get)
        .find(|value| !value.trim().is_empty())
}

fn excluded(host: Ipv4Addr, port: u16, get: impl Fn(&str) -> Option<String>) -> bool {
    setting("NO_PROXY", get).is_some_and(|no| {
        no.split(',').map(str::trim).any(|entry| {
            entry == "*"
                || entry.parse::<Ipv4Addr>() == Ok(host)
                || entry.parse::<SocketAddr>() == Ok(SocketAddr::new(host.into(), port))
                || entry
                    .parse::<Ipv4Net>()
                    .is_ok_and(|net| net.contains(&host))
        })
    })
}

/// The relay and the iPhone both need a tunnel, even for a port other than 443.
fn environment(
    host: Ipv4Addr,
    port: u16,
    get: impl Fn(&str) -> Option<String>,
) -> Result<Option<LocalProxy>> {
    if excluded(host, port, &get) {
        return Ok(None);
    }
    for name in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"] {
        let Some(value) = setting(name, &get) else {
            continue;
        };
        // A bare address means HTTP here, unlike --proxy. Never echo a URL:
        // it can contain a login. Never downgrade an https:// proxy to HTTP.
        let value = value.trim();
        let (scheme, address) = value.split_once("://").unwrap_or(("http", value));
        let address = address.strip_suffix('/').unwrap_or(address);
        let proxy = match (scheme.to_ascii_lowercase().as_str(), address.parse()) {
            ("http", Ok(address)) => LocalProxy::http(address),
            ("socks5" | "socks5h", Ok(address)) => LocalProxy::new(address),
            _ => {
                return Err(Error::Invalid(format!(
                    "{name}: give an HTTP or SOCKS5 proxy by IP address and port, without a login"
                )));
            }
        };
        let proxy = proxy.map_err(|_| Error::Invalid(format!(
            "{name}: only a proxy on this computer is automatic. For a private proxy you trust, \
             give its address with --proxy and --proxy-trusted"
        )))?;
        return Ok(Some(LocalProxy {
            source: Source::Environment,
            ..proxy
        }));
    }
    Ok(None)
}

/// How a proxy is written down: as on the command line, and one that the user
/// said to trust under a name of its own, so that nothing else turns that on.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Saved {
    Here(String),
    Elsewhere { trusted: String },
    // Only on the pipe to the background process. It must check NO_PROXY
    // again for the tunnel port and must not reuse a different proxy.
    Automatic { automatic: String },
}

impl TryFrom<Saved> for LocalProxy {
    type Error = Error;

    fn try_from(saved: Saved) -> Result<Self> {
        match saved {
            Saved::Here(text) => text.parse().map_err(Error::Invalid),
            Saved::Elsewhere { trusted } => Self::trusted(&trusted),
            Saved::Automatic { automatic } => Ok(Self {
                source: Source::Environment,
                ..automatic.parse().map_err(Error::Invalid)?
            }),
        }
    }
}

impl From<LocalProxy> for Saved {
    fn from(proxy: LocalProxy) -> Self {
        let text = proxy.to_string();
        match proxy.source {
            Source::Local => Self::Here(text),
            Source::Trusted => Self::Elsewhere { trusted: text },
            Source::Environment => Self::Automatic { automatic: text },
        }
    }
}

impl FromStr for LocalProxy {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, String> {
        Self::read(s)
            .and_then(Self::checked)
            .map_err(|e| e.to_string())
    }
}

/// RFC 1918, link-local, and the range that RFC 2544 reserves for tests, which
/// some cloud computers use for their neighbours.
fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_private() || ip.is_link_local() || a == 198 && b & 0xFE == 18
        }
        IpAddr::V6(_) => false,
    }
}

/// The form that [`LocalProxy::from_str`] and [`LocalProxy::trusted`] read. It
/// does not tell if the proxy is trusted.
impl fmt::Display for LocalProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = if self.http { "http://" } else { "" };
        write!(f, "{scheme}{}", self.address)
    }
}

/// RFC 9110, section 9.3.6. Reads one byte at a time, because what follows the
/// empty line already comes from the iPhone. Nothing the proxy wrote is shown.
async fn http_connect(stream: &mut TcpStream, host: Ipv4Addr, port: u16) -> io::Result<()> {
    let request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    while !answer.ends_with(b"\n\r\n") && !answer.ends_with(b"\n\n") {
        if answer.len() == LONGEST_ANSWER {
            return Err(io::Error::other("its answer is too long"));
        }
        answer.extend(read::<1>(stream).await?);
    }
    let why = match http_status(&answer) {
        Some(200..=299) => return Ok(()),
        Some(407) => "it asks for a login, which is not supported".into(),
        Some(403) => "not allowed (HTTP 403)".into(),
        Some(status) => format!("it could not connect to the iPhone (HTTP {status})"),
        None => "it is not an HTTP proxy".into(),
    };
    Err(io::Error::other(why))
}

fn http_status(answer: &[u8]) -> Option<u16> {
    let [
        b'H',
        b'T',
        b'T',
        b'P',
        b'/',
        b'1',
        b'.',
        b'0' | b'1',
        b' ',
        a,
        b,
        c,
        b' ' | b'\r' | b'\n',
        ..,
    ] = answer
    else {
        return None;
    };
    let digits = [*a, *b, *c];
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(&digits).ok()?.parse().ok()
}

/// RFC 1928, without a login. Reads nothing past the proxy's reply, because
/// what follows already comes from the iPhone.
async fn socks5(stream: &mut TcpStream, host: Ipv4Addr, port: u16) -> io::Result<()> {
    let other = io::Error::other::<&str>;
    stream.write_all(&[5, 1, 0]).await?;
    match read(stream).await? {
        [5, 0] => {}
        [5, _] => return Err(other("it asks for a login, which is not supported")),
        _ => {
            return Err(other(
                "it is not a SOCKS5 proxy. For an HTTP proxy, put http:// before its address",
            ));
        }
    }

    let mut request = vec![5, 1, 0, 1];
    request.extend(host.octets());
    request.extend(port.to_be_bytes());
    stream.write_all(&request).await?;
    let [version, reply, _, kind] = read(stream).await?;
    if version != 5 {
        return Err(other("it is not a SOCKS5 proxy"));
    }
    if reply != 0 {
        return Err(other(match reply {
            2 => "not allowed",
            3 => "network unreachable",
            4 => "the iPhone is unreachable",
            5 => "the iPhone refused the connection",
            6 => "the iPhone did not answer",
            _ => "it could not connect to the iPhone",
        }));
    }
    let address = match kind {
        1 => 4,
        3 => usize::from(read::<1>(stream).await?[0]),
        4 => 16,
        _ => return Err(other("it is not a SOCKS5 proxy")),
    };
    stream.read_exact(&mut vec![0; address + 2]).await?;
    Ok(())
}

async fn read<const N: usize>(stream: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(1);

    #[test]
    fn the_relay_and_the_iphone_can_have_different_routes() {
        let relay = Ipv4Addr::new(100, 64, 0, 1);
        let phone = Ipv4Addr::new(100, 64, 0, 2);
        let proxy = "http://127.0.0.1:1055";
        let route = |ip, port, no: &str| {
            environment(ip, port, |name| match name {
                "https_proxy" => Some(proxy.into()),
                "HTTP_PROXY" | "ALL_PROXY" => Some("bad".into()),
                "no_proxy" => Some(no.into()),
                _ => None,
            })
            .unwrap()
        };
        for no in [
            "*",
            "100.64.0.0/10",
            "localhost, 100.64.0.1 ",
            "100.64.0.1:7718",
        ] {
            assert_eq!(route(relay, 7718, no), None);
        }
        for no in ["100.64.0.1", "100.64.0.0/31", "100.64.0.2:7718"] {
            assert_eq!(route(phone, 49152, no).unwrap().to_string(), proxy);
        }
    }

    #[test]
    fn the_background_process_checks_the_port_chosen_by_the_iphone_too() {
        let phone = Ipv4Addr::new(100, 64, 0, 2);
        let get = |name: &str| match name {
            "HTTP_PROXY" => Some("http://127.0.0.1:1055".into()),
            "NO_PROXY" => Some("100.64.0.2:50000".into()),
            _ => None,
        };
        let proxy = environment(phone, 49152, get).unwrap().unwrap();
        let pipe = serde_json::to_vec(&proxy).unwrap();
        let kept: LocalProxy = serde_json::from_slice(&pipe).unwrap();
        assert!(kept.excludes(phone, 50000, get));
        assert!(!kept.excludes(phone, 50001, get));
        let explicit = "http://127.0.0.1:1055".parse::<LocalProxy>().unwrap();
        assert_ne!(kept, explicit);
        assert!(!explicit.excludes(phone, 50000, get));
        let other = r#"{"automatic":"http://198.18.0.1:3128"}"#;
        assert!(serde_json::from_str::<LocalProxy>(other).is_err());
    }

    #[test]
    fn environmental_proxies_do_not_gain_trust_or_reveal_a_login() {
        let route = |key, value: &str| {
            environment(Ipv4Addr::new(100, 64, 0, 1), 7718, |name| {
                (name == key).then(|| value.into())
            })
        };
        for name in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "all_proxy"] {
            let proxy = route(name, "127.0.0.1:1055").unwrap().unwrap();
            assert_eq!(proxy.to_string(), "http://127.0.0.1:1055");
        }
        let socks = route("ALL_PROXY", "socks5h://127.0.0.1:1080/")
            .unwrap()
            .unwrap();
        assert_eq!(socks.to_string(), "127.0.0.1:1080");
        for value in [
            "http://user:secret@127.0.0.1:3128",
            "https://127.0.0.1:3128",
            "http://198.18.0.1:3128",
            "http://192.0.2.1:3128",
            "http://secret.example:3128",
        ] {
            let why = route("HTTPS_PROXY", value).unwrap_err().to_string();
            assert!(why.contains("HTTPS_PROXY"));
            assert!(!why.contains("secret") && !why.contains("3128"));
        }
    }

    async fn listen() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        (listener, address)
    }

    /// A proxy that answers the greeting and the request with these bytes, then
    /// hangs up or stays silent. Returns the request it got.
    async fn pretend(
        listener: TcpListener,
        [greeting, reply]: [Vec<u8>; 2],
        hang_up: bool,
    ) -> Vec<u8> {
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(read(&mut stream).await.unwrap(), [5, 1, 0]);
        let _ = stream.write_all(&greeting).await;
        let mut request = vec![0; 10];
        if stream.read_exact(&mut request).await.is_ok() {
            let _ = stream.write_all(&reply).await;
        }
        if !hang_up {
            tokio::time::sleep(LIMIT * 4).await;
        }
        request
    }

    #[tokio::test]
    async fn asks_the_proxy_and_leaves_what_follows_to_the_caller() {
        let replies: [&[u8]; 3] = [
            &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0],
            &[5, 0, 0, 3, 2, b'h', b'i', 0, 0],
            &[
                5, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ];
        for reply in replies {
            let (listener, address) = listen().await;
            let reply = [reply, b"iPhone"].concat();
            let proxy = tokio::spawn(pretend(listener, [vec![5, 0], reply], true));
            let mut stream = LocalProxy::new(address)
                .unwrap()
                .connect("100.64.0.1".parse().unwrap(), 49152)
                .await
                .unwrap();
            let mut rest = String::new();
            stream.read_to_string(&mut rest).await.unwrap();
            assert_eq!(rest, "iPhone");
            assert_eq!(
                proxy.await.unwrap(),
                [5, 1, 0, 1, 100, 64, 0, 1, 0xC0, 0x00]
            );
        }
    }

    #[tokio::test]
    async fn a_failing_proxy_never_leads_to_a_direct_connection() {
        let (server, target) = listen().await;
        let answers: [(&[u8], &[u8], bool, &str); 8] = [
            (&[5, 0xFF], &[], false, "login"),
            (b"HTTP/1.1", &[], false, "not a SOCKS5 proxy"),
            (&[5, 0], &[5, 5, 0, 1, 0, 0, 0, 0, 0, 0], false, "refused"),
            (
                &[5, 0],
                &[5, 99, 0, 1, 0, 0, 0, 0, 0, 0],
                false,
                "could not",
            ),
            (&[5, 0], &[5, 0, 0, 9, 0, 0], false, "not a SOCKS5 proxy"),
            (&[5, 0], &[5, 0, 0, 1, 0], true, "eof"),
            (&[], &[], false, "timed out"),
            (&[5, 0], &[], false, "timed out"),
        ];
        for (greeting, reply, hang_up, why) in answers {
            let (listener, address) = listen().await;
            let answers = [greeting.to_vec(), reply.to_vec()];
            let proxy = tokio::spawn(pretend(listener, answers, hang_up));
            let result = LocalProxy::new(address)
                .unwrap()
                .ask(Ipv4Addr::LOCALHOST, target.port(), LIMIT)
                .await;
            let error = result.unwrap_err().to_string();
            assert!(error.contains(why), "{why}: {error}");
            proxy.abort();
        }
        // Nothing listens here any more.
        let (listener, address) = listen().await;
        drop(listener);
        let off = LocalProxy::new(address)
            .unwrap()
            .ask(Ipv4Addr::LOCALHOST, target.port(), LIMIT);
        assert!(off.await.is_err());

        let direct = timeout(Duration::from_millis(100), server.accept()).await;
        assert!(direct.is_err(), "connected without the proxy");
    }

    /// An HTTP proxy that gives this answer, then hangs up or stays silent.
    async fn pretend_http(listener: TcpListener, answer: Vec<u8>, hang_up: bool) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.extend(read::<1>(&mut stream).await.unwrap());
        }
        let _ = stream.write_all(&answer).await;
        if !hang_up {
            tokio::time::sleep(LIMIT * 4).await;
        }
        String::from_utf8(request).unwrap()
    }

    #[tokio::test]
    async fn asks_an_http_proxy_and_leaves_what_follows_to_the_caller() {
        for answer in [
            "HTTP/1.1 200 OK\r\n\r\n",
            "HTTP/1.0 200 Connection established\r\nVia: x\r\n\r\n",
            "HTTP/1.1 204\n\n",
        ] {
            let (listener, address) = listen().await;
            let answer = [answer.as_bytes(), b"iPhone\r\n\r\n"].concat();
            let proxy = tokio::spawn(pretend_http(listener, answer, true));
            let mut stream = LocalProxy::http(address)
                .unwrap()
                .connect("100.64.0.1".parse().unwrap(), 49152)
                .await
                .unwrap();
            let mut rest = String::new();
            stream.read_to_string(&mut rest).await.unwrap();
            assert_eq!(rest, "iPhone\r\n\r\n");
            assert_eq!(
                proxy.await.unwrap(),
                "CONNECT 100.64.0.1:49152 HTTP/1.1\r\nHost: 100.64.0.1:49152\r\n\r\n"
            );
        }
    }

    #[tokio::test]
    async fn a_failing_http_proxy_never_leads_to_a_direct_connection() {
        let (server, target) = listen().await;
        let long = format!("HTTP/1.1 200 OK\r\nX: {}", "a".repeat(LONGEST_ANSWER));
        let answers = [
            ("HTTP/1.1 407 SECRET\r\n\r\n", false, "login"),
            ("HTTP/1.1 403 SECRET\r\n\r\nSECRET", false, "not allowed"),
            ("HTTP/1.1 502 SECRET\u{1b}[2J\r\n\r\n", false, "HTTP 502"),
            (
                "HTTP/1.1 302 SECRET\r\nLocation: SECRET\r\n\r\n",
                false,
                "HTTP 302",
            ),
            ("HTTP/1.1 2000 SECRET\r\n\r\n", false, "not an HTTP proxy"),
            ("SECRET\r\n\r\n", false, "not an HTTP proxy"),
            (&long, false, "too long"),
            ("HTTP/1.1 200 OK\r\nX: SECRET", true, "eof"),
            ("HTTP/1.1 200 OK\r\nX: SECRET", false, "timed out"),
            ("", false, "timed out"),
        ];
        for (answer, hang_up, why) in answers {
            let (listener, address) = listen().await;
            let proxy = tokio::spawn(pretend_http(listener, answer.into(), hang_up));
            let result = LocalProxy::http(address)
                .unwrap()
                .ask(Ipv4Addr::LOCALHOST, target.port(), LIMIT)
                .await;
            let error = result.unwrap_err().to_string();
            assert!(error.contains(why), "{why}: {error}");
            assert!(
                !error.contains("SECRET") && !error.contains('\u{1b}'),
                "{error}"
            );
            proxy.abort();
        }
        // Nothing listens here any more.
        let (listener, address) = listen().await;
        drop(listener);
        let off = LocalProxy::http(address).unwrap();
        assert!(
            off.ask(Ipv4Addr::LOCALHOST, target.port(), LIMIT)
                .await
                .is_err()
        );

        let direct = timeout(Duration::from_millis(100), server.accept()).await;
        assert!(direct.is_err(), "connected without the proxy");
    }

    #[tokio::test]
    async fn only_carries_connections_to_tailscale() {
        let (listener, address) = listen().await;
        for host in [
            "127.0.0.1",
            "192.0.2.1",
            "100.63.255.255",
            "100.128.0.0",
            "2001:db8::1",
        ] {
            let result = LocalProxy::new(address)
                .unwrap()
                .connect(host.parse().unwrap(), 49152)
                .await;
            assert!(matches!(result, Err(Error::Invalid(_))), "{host}");
        }
        let asked = timeout(Duration::from_millis(100), listener.accept()).await;
        assert!(asked.is_err(), "the proxy was asked");
    }

    #[test]
    fn only_accepts_an_address_on_this_computer() {
        for good in [
            "127.0.0.1:1055",
            "127.0.0.2:1",
            "[::1]:1055",
            "http://127.0.0.1:1055",
            "http://[::1]:1055",
        ] {
            let proxy = good.parse::<LocalProxy>().unwrap();
            assert_eq!(proxy.to_string(), good);
        }
        let slash = "http://127.0.0.1:1055/".parse::<LocalProxy>().unwrap();
        assert_eq!(slash.to_string(), "http://127.0.0.1:1055");
        // Only with the user's word.
        for near in [
            "10.0.0.1:1",
            "172.31.255.255:1",
            "192.168.0.1:1",
            "169.254.0.1:1",
            "198.18.0.0:1",
            "http://198.19.255.255:3130",
        ] {
            let error = near.parse::<LocalProxy>().unwrap_err();
            assert!(error.contains("--proxy-trusted"), "{near}: {error}");
            let proxy = LocalProxy::trusted(near).unwrap();
            assert!(proxy.is_trusted());
            assert_eq!(proxy.to_string(), near);
        }
        for bad in [
            "172.32.0.1:1",
            "198.17.255.255:1",
            "198.20.0.0:1",
            "[fe80::1]:1055",
            "[::ffff:10.0.0.1]:1055",
            "192.0.2.1:1055",
            "0.0.0.0:1055",
            "100.64.0.1:1055",
            "[2001:db8::1]:1055",
            "localhost:1055",
            "127.0.0.1",
            "http://192.0.2.1:1055",
            "http://localhost:1055",
            "http://127.0.0.1",
            "http://127.0.0.1:1055/path",
            "http://user:password@127.0.0.1:1055",
            "https://127.0.0.1:1055",
        ] {
            assert!(bad.parse::<LocalProxy>().is_err(), "{bad}");
            assert!(LocalProxy::trusted(bad).is_err(), "{bad}");
        }
    }
}
