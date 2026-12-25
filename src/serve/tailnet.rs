//! Decides where the server may listen and who may connect: Tailscale only.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};

use tokio::net::{TcpListener, TcpStream};

use crate::{
    aloud::warn_once,
    cli::setup::words::Line,
    phone::{Error, Result},
};

/// One address of one network interface of this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub interface: String,
    pub ip: IpAddr,
}

pub fn local_addresses() -> io::Result<Vec<Local>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .map(|i| Local {
            ip: i.ip(),
            interface: i.name,
        })
        .collect())
}

/// Tailscale's ranges, without the parts it never gives to a device.
/// <https://tailscale.com/docs/reference/reserved-ip-addresses>
pub fn in_range(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => in_range_v4(ip),
        IpAddr::V6(ip) => in_range_v6(ip),
    }
}

fn in_range_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let reserved = matches!((b, c), (100, 0 | 100) | (115, 92 | 93));
    a == 100 && (64..128).contains(&b) && !reserved
}

fn in_range_v6(ip: Ipv6Addr) -> bool {
    ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] && ip != MAGIC_DNS_V6
}

const MAGIC_DNS_V6: Ipv6Addr = Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0x53);

/// Carriers and other VPNs use 100.64.0.0/10 too, so the range alone proves
/// nothing. macOS names every VPN `utunN`; there, Tailscale's own IPv6 prefix on
/// the same interface tells them apart. The prefix alone is not enough either: a
/// router on the LAN could advertise it to a Wi-Fi interface.
fn is_tailscale(interface: &str, all: &[Local]) -> bool {
    let name = interface.to_ascii_lowercase();
    name.starts_with("tailscale")
        || name.starts_with("utun")
            && all.iter().any(|l| {
                l.interface == interface && matches!(l.ip, IpAddr::V6(ip) if in_range_v6(ip))
            })
}

/// The address to listen on, or why there is none.
pub fn choose(all: &[Local], wanted: Option<IpAddr>) -> Result<IpAddr> {
    let mut ours: Vec<IpAddr> = all
        .iter()
        .filter(|l| in_range(l.ip) && is_tailscale(&l.interface, all))
        .map(|l| l.ip)
        .collect();
    ours.sort_by_key(IpAddr::is_ipv6);
    match wanted {
        Some(ip) if ours.contains(&ip) => Ok(ip),
        Some(_) => Err(Error::Invalid(
            "not started: --address must be one of this computer's own Tailscale addresses. \
             Other networks are never used, because the server has no login"
                .into(),
        )),
        None => ours.first().copied().ok_or_else(|| {
            Error::Invalid(
                "not started: Tailscale is not connected on this computer. Install it, sign in \
                 and turn it on, then try again. The server listens on Tailscale only. \
                 Tailscale's userspace networking mode, common in containers, has no network \
                 interface and does not work"
                    .into(),
            )
        }),
    }
}

/// Accepts connections from the tailnet and from this computer itself.
///
/// Listening on the Tailscale address is not enough: some systems accept packets
/// for any of their addresses on any interface, so a computer on the LAN could
/// still reach it.
pub struct TailnetOnly {
    pub listener: TcpListener,
    pub allow: fn(peer: IpAddr, ours: IpAddr) -> bool,
    /// Only this device, if there is one.
    pub only: Option<IpAddr>,
}

pub fn allow(peer: IpAddr, ours: IpAddr) -> bool {
    in_range(peer) || peer == ours
}

impl axum::serve::Listener for TailnetOnly {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            // axum's own implementation waits and retries when accepting fails.
            let (stream, peer) = axum::serve::Listener::accept(&mut self.listener).await;
            let is_near = stream
                .local_addr()
                .is_ok_and(|ours| (self.allow)(peer.ip(), ours.ip()));
            if !is_near {
                warn_once(Line::RefusedAway, || {
                    complain!("refused a connection from outside the tailnet");
                });
            } else if self.only.is_some_and(|device| device != peer.ip()) {
                warn_once(Line::RefusedOther, || {
                    complain!("refused a connection that is not from the iPhone");
                });
            } else {
                return (stream, peer);
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locals(list: &[(&str, &str)]) -> Vec<Local> {
        list.iter()
            .map(|(interface, ip)| Local {
                interface: (*interface).into(),
                ip: ip.parse().unwrap(),
            })
            .collect()
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    const V4: &str = "100.101.102.103";
    const V6: &str = "fd7a:115c:a1e0::1234";

    #[test]
    fn finds_tailscale_on_every_system() {
        for name in ["tailscale0", "Tailscale", "utun4"] {
            let all = locals(&[("en0", "192.168.0.2"), (name, V6), (name, V4)]);
            assert_eq!(choose(&all, None).unwrap(), ip(V4), "{name}");
            assert_eq!(choose(&all, Some(ip(V6))).unwrap(), ip(V6), "{name}");
        }
    }

    #[test]
    fn tells_tailscale_from_another_vpn_in_the_same_range() {
        let all = locals(&[("utun4", "100.64.0.9"), ("utun5", V6), ("utun5", V4)]);
        assert_eq!(choose(&all, None).unwrap(), ip(V4));
        assert!(choose(&all, Some(ip("100.64.0.9"))).is_err());
    }

    #[test]
    fn never_picks_another_network() {
        for all in [
            locals(&[]),
            locals(&[("lo", "127.0.0.1"), ("eth0", "192.168.0.2")]),
            // A carrier or another VPN that uses the same range.
            locals(&[("pdp_ip0", V4)]),
            locals(&[("utun4", V4)]),
            // A router advertising Tailscale's prefix on the LAN.
            locals(&[("eth0", V6), ("eth0", V4)]),
            // Tailscale is installed but off.
            locals(&[("Tailscale", "169.254.83.107"), ("tailscale0", "fe80::1")]),
        ] {
            assert!(choose(&all, None).is_err(), "{all:?}");
        }
    }

    #[test]
    fn never_listens_where_it_was_told_to_if_that_is_not_tailscale() {
        let all = locals(&[
            ("lo", "127.0.0.1"),
            ("eth0", "192.168.0.2"),
            ("tailscale0", V4),
        ]);
        for wanted in [
            "0.0.0.0",
            "::",
            "127.0.0.1",
            "::1",
            "192.168.0.2",
            "100.101.102.104",
        ] {
            assert!(choose(&all, Some(ip(wanted))).is_err(), "{wanted}");
        }
    }

    #[test]
    fn only_the_tailnet_and_this_computer_may_connect() {
        for peer in ["100.64.0.1", "100.127.255.254", V6] {
            assert!(allow(ip(peer), ip(V4)), "{peer}");
        }
        for peer in [
            "192.168.0.9",
            "10.0.0.9",
            "127.0.0.1",
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.1",
            "100.100.100.100",
            "100.115.92.7",
            "fd7a:115c:a1e0::53",
            "fd7a:115c:a1e1::1",
            "::1",
            "::ffff:100.64.0.1",
        ] {
            assert!(!allow(ip(peer), ip(V4)), "{peer}");
        }
        assert!(allow(ip("127.0.0.1"), ip("127.0.0.1")));
    }
}
