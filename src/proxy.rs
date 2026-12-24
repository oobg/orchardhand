//! Reach the iPhone through a SOCKS5 proxy on this computer.
//!
//! Without root, Tailscale runs in userspace mode: it adds no network interface
//! and only offers such a proxy. <https://tailscale.com/docs/concepts/userspace-networking>

use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    str::FromStr,
    time::Duration,
};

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

/// A SOCKS5 proxy on this computer. It only carries connections to Tailscale
/// IPv4 addresses, and a failure never leads to a direct connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalProxy(SocketAddr);

impl LocalProxy {
    pub fn new(address: SocketAddr) -> Result<Self> {
        if !address.ip().is_loopback() {
            return Err(Error::Invalid(
                "the proxy must be on this computer, e.g. 127.0.0.1:1055".into(),
            ));
        }
        Ok(Self(address))
    }

    pub fn address(self) -> SocketAddr {
        self.0
    }

    pub(crate) async fn connect(self, host: IpAddr, port: u16) -> Result<TcpStream> {
        match host {
            IpAddr::V4(ip) if in_range(host) => self.ask(ip, port, TIMEOUT).await,
            _ => Err(Error::Invalid(
                "with a proxy, give the iPhone's Tailscale IPv4 address, which starts with 100"
                    .into(),
            )),
        }
    }

    async fn ask(self, host: Ipv4Addr, port: u16, limit: Duration) -> Result<TcpStream> {
        let failed = |why: &str| Error::Connect(format!("the proxy at {}: {why}", self.0));
        match timeout(limit, socks5(self.0, host, port)).await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(e)) => Err(failed(&e.to_string())),
            Err(_) => Err(failed("timed out")),
        }
    }
}

impl FromStr for LocalProxy {
    type Err = String;

    /// Names are not looked up, so nothing can point them elsewhere.
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let address = s
            .parse()
            .map_err(|_| "give an IP address and a port, e.g. 127.0.0.1:1055")?;
        Self::new(address).map_err(|e| e.to_string())
    }
}

/// RFC 1928, without a login. Reads nothing past the proxy's reply, because
/// what follows already comes from the iPhone.
async fn socks5(proxy: SocketAddr, host: Ipv4Addr, port: u16) -> io::Result<TcpStream> {
    let other = io::Error::other::<&str>;
    let mut stream = TcpStream::connect(proxy).await?;
    // See `dial` in native.rs.
    let _ = stream.set_nodelay(true);

    stream.write_all(&[5, 1, 0]).await?;
    match read(&mut stream).await? {
        [5, 0] => {}
        [5, _] => return Err(other("it asks for a login, which is not supported")),
        _ => return Err(other("it is not a SOCKS5 proxy")),
    }

    let mut request = vec![5, 1, 0, 1];
    request.extend(host.octets());
    request.extend(port.to_be_bytes());
    stream.write_all(&request).await?;
    let [version, reply, _, kind] = read(&mut stream).await?;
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
        3 => usize::from(read::<1>(&mut stream).await?[0]),
        4 => 16,
        _ => return Err(other("it is not a SOCKS5 proxy")),
    };
    stream.read_exact(&mut vec![0; address + 2]).await?;
    Ok(stream)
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
            let mut stream = LocalProxy(address)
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
            let result = LocalProxy(address)
                .ask(Ipv4Addr::LOCALHOST, target.port(), LIMIT)
                .await;
            let error = result.unwrap_err().to_string();
            assert!(error.contains(why), "{why}: {error}");
            proxy.abort();
        }
        // Nothing listens here any more.
        let (listener, address) = listen().await;
        drop(listener);
        let off = LocalProxy(address).ask(Ipv4Addr::LOCALHOST, target.port(), LIMIT);
        assert!(off.await.is_err());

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
            let result = LocalProxy(address)
                .connect(host.parse().unwrap(), 49152)
                .await;
            assert!(matches!(result, Err(Error::Invalid(_))), "{host}");
        }
        let asked = timeout(Duration::from_millis(100), listener.accept()).await;
        assert!(asked.is_err(), "the proxy was asked");
    }

    #[test]
    fn only_accepts_an_address_on_this_computer() {
        for good in ["127.0.0.1:1055", "127.0.0.2:1", "[::1]:1055"] {
            assert!(good.parse::<LocalProxy>().is_ok(), "{good}");
        }
        for bad in [
            "192.0.2.1:1055",
            "0.0.0.0:1055",
            "100.64.0.1:1055",
            "[2001:db8::1]:1055",
            "localhost:1055",
            "127.0.0.1",
        ] {
            assert!(bad.parse::<LocalProxy>().is_err(), "{bad}");
        }
    }
}
