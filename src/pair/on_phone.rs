//! One attempt with an app-owned Bonjour registration. No raw multicast on iOS.
//! Keep this offer alive from registration through M6. Dropping it or the
//! `accept` future closes the socket. The caller also withdraws the registration.

use std::{collections::BTreeMap, net::IpAddr, time::Duration};

use idevice::remote_pairing::{PAIRABLE_HOST_SERVICE_TYPE, PairableHostInfo, RpPairingFile};
use serde::Serialize;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
};
use uuid::Uuid;

use super::{Door, Event, LIMITS, MODEL, NAME, accept, is_iphone, next};
use crate::{
    identity::Pairing,
    phone::{Error, Result},
};

/// The public DNS-SD fields only. The port is in host byte order. The
/// registration API takes the domain separately from the service type.
#[derive(Serialize)]
pub struct Advertisement<'a> {
    pub instance: &'a str,
    pub service: &'static str,
    pub port: u16,
    pub txt: BTreeMap<String, String>,
}

pub struct Offer {
    listener: TcpListener,
    host: PairableHostInfo,
    pairing: RpPairingFile,
}

impl Offer {
    /// Supply an already listening socket covering the addresses published by
    /// Bonjour. Do not restrict the TCP route to Wi-Fi: a local dial may use lo0.
    pub fn new(listener: TcpListener) -> Self {
        Self {
            listener,
            host: PairableHostInfo::generate(NAME, MODEL),
            pairing: RpPairingFile::generate(&Uuid::new_v4().to_string()),
        }
    }

    /// Serialize this for the native publisher, never the offer or PIN.
    pub fn advertisement(&self) -> Result<Advertisement<'_>> {
        let instance = &self.pairing.identifier;
        let port = self
            .listener
            .local_addr()
            .map_err(|_| Error::Connect("cannot read the pairing port".into()))?
            .port();
        Ok(Advertisement {
            instance,
            service: PAIRABLE_HOST_SERVICE_TYPE.trim_end_matches(".local."),
            port,
            txt: self.host.mdns_txt_records(instance).into_iter().collect(),
        })
    }

    /// Start after the publisher confirms the registration. `connected` only
    /// records an incoming local TCP connection. A code follows the handshake
    /// and M1. Only a subsequent Pair-Verify proves a usable connection.
    pub async fn accept(self, connected: &dyn Fn(), tell: &dyn Fn(Event)) -> Result<Pairing> {
        let door = Local {
            listener: self.listener,
            connected,
        };
        let report = |event| match event {
            // A peer's parse error can contain parts of a message.
            Event::CannotStart(_) => tell(Event::NotStarted),
            other => tell(other),
        };
        accept(
            &door,
            &self.host,
            self.pairing,
            &report,
            &Notify::new(),
            &LIMITS,
        )
        .await
    }
}

struct Local<'a> {
    listener: TcpListener,
    connected: &'a dyn Fn(),
}

fn same_phone(from: IpAddr, to: IpAddr) -> bool {
    let from = from.to_canonical();
    from.is_loopback() || from == to.to_canonical()
}

impl Door for Local<'_> {
    type Stream = TcpStream;
    type Who = ();

    async fn next(&self) -> (TcpStream, ()) {
        loop {
            let (stream, from) = next(&self.listener).await;
            // A Wi-Fi advertisement is visible to neighbours. Do not let
            // another phone start or displace the owner's pairing.
            if stream
                .local_addr()
                .is_ok_and(|to| same_phone(from.ip(), to.ip()))
            {
                (self.connected)();
                return (stream, ());
            }
        }
    }

    async fn is_iphone(&self, stream: &TcpStream, limit: Duration) -> bool {
        is_iphone(stream, limit).await
    }
}

#[cfg(test)]
mod tests {
    use idevice::remote_pairing::PeerDevice;
    use std::cell::Cell;
    use tokio::{io::AsyncReadExt, sync::mpsc, time::timeout};

    use super::*;
    use crate::pair::tests::FakeIPhone;

    async fn offer() -> Offer {
        Offer::new(TcpListener::bind("127.0.0.1:0").await.unwrap())
    }

    #[tokio::test]
    async fn public_record_belongs_to_this_listener_and_this_identity() {
        let first = offer().await;
        let other = offer().await;
        let ad = first.advertisement().unwrap();
        assert_eq!(ad.service, "_remotepairing-pairable-host._tcp");
        assert_eq!(ad.port, first.listener.local_addr().unwrap().port());
        assert_ne!(ad.port, 0);
        assert_ne!(ad.instance, other.advertisement().unwrap().instance);
        assert_eq!(ad.txt.len(), 7);
        for (k, v) in [
            ("name", NAME),
            ("model", MODEL),
            ("flags", "1"),
            ("ver", "26"),
            ("minVer", "17"),
            ("identifier", ad.instance),
        ] {
            assert!(ad.txt.get(k).is_some_and(|value| value == v));
        }
        let valid = |host: &PairableHostInfo| {
            PeerDevice::validate_auth_tag(&host.alt_irk, ad.instance, &ad.txt["authTag"])
        };
        assert!(valid(&first.host));
        assert!(!valid(&other.host));
        let json = serde_json::to_value(ad).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 4);
        assert!(json["txt"]["authTag"].is_string());
    }

    #[test]
    fn neighbours_cannot_start_pairing() {
        let ip = |s: &str| s.parse().unwrap();
        for (from, to, allowed) in [
            ("127.0.0.1", "127.0.0.1", true),
            ("::1", "::1", true),
            ("::ffff:192.168.1.3", "192.168.1.3", true),
            ("192.168.1.4", "192.168.1.3", false),
            ("fe80::2", "fe80::1", false),
        ] {
            assert_eq!(same_phone(ip(from), ip(to)), allowed);
        }
    }

    #[tokio::test]
    async fn expiration_during_a_silent_connection_closes_it_without_a_code() {
        let offer = offer().await;
        let port = offer.advertisement().unwrap().port;
        let seen = Notify::new();
        let connected = || seen.notify_one();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        timeout(Duration::from_secs(3), async {
            tokio::select! {
                _ = offer.accept(&connected, &|_| panic!("no handshake")) => panic!("ended early"),
                () = seen.notified() => {}
            }
            // The publisher expired and dropped the future. The client can
            // observe EOF or a reset but must never get a response.
            assert!(!matches!(stream.read(&mut [0]).await, Ok(1..)));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn advertised_port_reaches_the_responder_and_saves_the_same_identity() {
        let offer = offer().await;
        let ad = offer.advertisement().unwrap();
        let port = ad.port;
        let id = ad.instance.to_owned();
        let (codes, mut shown) = mpsc::unbounded_channel();
        let connected = Cell::new(false);
        let came = || connected.set(true);
        let tell = |event| {
            if let Event::Code(pin) = event {
                assert!(connected.get());
                codes.send(pin).unwrap();
            }
        };
        let phone = async {
            let mut phone = FakeIPhone::choose_computer(port).await;
            let pin = shown.recv().await.unwrap();
            assert!(phone.type_code(&pin).await);
        };
        let (result, ()) = timeout(Duration::from_secs(20), async {
            tokio::join!(offer.accept(&came, &tell), phone)
        })
        .await
        .unwrap();
        let record = result.unwrap();
        assert!(record.ours.identifier == id);
        let plist: plist::Dictionary = plist::from_bytes(&record.to_bytes()).unwrap();
        assert_eq!(plist["iphone_public_key"].as_data().unwrap().len(), 32);
    }
}
