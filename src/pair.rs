//! Pair an iPhone without a cable. Since iOS 27, the iPhone looks for computers
//! on its Wi-Fi and its owner types a code that the computer shows.

use std::{
    cell::Cell,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use idevice::{
    IdeviceError,
    remote_pairing::{
        PAIRABLE_HOST_SERVICE_TYPE, PairableHost, PairableHostInfo, RpPairingFile, RpPairingSocket,
        errors::RemotePairingError,
    },
};
use mdns_sd::{IfKind, IfPredicate, ServiceDaemon, ServiceInfo};
use tokio::{
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};
use uuid::Uuid;

use crate::{
    identity::{Overheard, Paired, Pairing},
    phone::{Error, Result},
};

/// What the iPhone calls this computer. Everyone on the Wi-Fi can see it, so it
/// is not the computer's own name.
const NAME: &str = "orchardhand";
/// iOS only expects Macs here.
const MODEL: &str = "Mac17,7";
/// How every message of the pairing starts.
const MAGIC: &[u8] = b"RPPairing";

struct Limits {
    /// For all of it.
    total: Duration,
    /// For one iPhone, from connecting to a finished pairing.
    one: Duration,
    /// For a new connection to show that it is an iPhone.
    first_word: Duration,
    wrong_codes: u32,
}

const LIMITS: Limits = Limits {
    total: Duration::from_secs(5 * 60),
    one: Duration::from_secs(2 * 60),
    first_word: Duration::from_secs(5),
    wrong_codes: 3,
};

/// What the owner does on the iPhone.
pub const HOW: &[&str] = &[
    "On the iPhone, connected to the same Wi-Fi as this computer:",
    "1. Open Settings, Privacy & Security, Developer Mode, Remote Device Pairing.",
    "2. Choose orchardhand.",
    "3. Type the 6-digit code that appears here.",
    "Waiting for 5 minutes. Press Control-C to cancel.",
];

/// Let one iPhone on the same Wi-Fi pair with this computer. This computer only
/// listens until this returns. `say` gets the lines of `how` once it listens, and
/// then the code, as plain lines of text.
pub async fn over_wifi(how: &[&str], say: &dyn Fn(&str)) -> Result<Pairing> {
    // A name of its own for every pairing. iOS may replace a pairing that has the
    // same name, and that could be the one of another computer.
    let pairing = RpPairingFile::generate(&Uuid::new_v4().to_string());
    let host = PairableHostInfo::generate(NAME, MODEL);
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
        .await
        .map_err(|e| Error::Connect(format!("cannot listen on this computer: {e}")))?;
    let port = listener.local_addr().map_err(cannot_announce)?.port();
    let announced = Announced::start(PAIRABLE_HOST_SERVICE_TYPE, &host, &pairing.identifier, port)
        .map_err(cannot_announce)?;

    how.iter().for_each(|line| say(line));
    let result = tokio::select! {
        result = accept(&listener, &host, pairing, say, &LIMITS) => result,
        _ = tokio::signal::ctrl_c() => Err(Error::Invalid("cancelled, nothing was paired".into())),
    };
    drop(listener);
    announced.stop().await;
    result
}

fn cannot_announce(e: impl std::fmt::Display) -> Error {
    Error::Connect(format!("cannot announce this computer on the Wi-Fi: {e}"))
}

/// This computer in the iPhone's list.
struct Announced(ServiceDaemon);

impl Announced {
    fn start(service: &str, host: &PairableHostInfo, id: &str, port: u16) -> mdns_sd::Result<Self> {
        let announced = Self(ServiceDaemon::new()?);
        let daemon = &announced.0;
        // Apple's name is longer than the 15 characters that are usual.
        daemon.set_service_name_len_max(30)?;
        daemon.disable_interface(IfKind::All)?;
        daemon.enable_interface(IfKind::Predicate(IfPredicate::new(|interface| {
            is_local_network(interface.ip())
        })))?;
        let service = ServiceInfo::new(
            service,
            id,
            &format!("{id}.local."),
            "",
            port,
            &host.mdns_txt_records(id)[..],
        )?
        .enable_addr_auto();
        daemon.register(service)?;
        Ok(announced)
    }

    /// Take this computer off the list.
    async fn stop(self) {
        if let Ok(done) = self.0.shutdown() {
            let _ = timeout(Duration::from_secs(2), done.recv_async()).await;
        }
    }
}

impl Drop for Announced {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

/// Leaves out this computer itself and Tailscale, whose addresses are nobody
/// else's business and do not carry this anyway.
fn is_local_network(ip: std::net::IpAddr) -> bool {
    let std::net::IpAddr::V4(ip) = ip else {
        return false;
    };
    let [a, b, ..] = ip.octets();
    !ip.is_loopback() && !(a == 100 && (64..128).contains(&b))
}

/// Wait for one iPhone to finish pairing.
async fn accept(
    listener: &TcpListener,
    host: &PairableHostInfo,
    mut pairing: RpPairingFile,
    say: &dyn Fn(&str),
    limits: &Limits,
) -> Result<Pairing> {
    let work = async {
        let mut wrong = 0;
        loop {
            let (stream, _) = next(listener).await;
            if !is_iphone(&stream, limits.first_word).await {
                continue;
            }
            let shown = Cell::new(false);
            let one = async {
                let (socket, heard) = Overheard::new(RpPairingSocket::new_device(stream));
                let mut host = PairableHost::new(socket, host.clone());
                let show = async |code: String| {
                    shown.set(true);
                    // With spaces, screen readers say one digit at a time.
                    let digits: Vec<String> = code.chars().map(String::from).collect();
                    say(&format!("Code: {}", digits.join(" ")));
                };
                host.accept(&mut pairing, show).await?;
                // The last message is still on its way.
                sleep(Duration::from_millis(500)).await;
                Ok(heard.finish(Paired::WasAsked, pairing.clone(), host.encryption_key()))
            };
            let done = tokio::select! {
                done = timeout(limits.one, one) => done,
                _ = turn_away(listener) => unreachable!("never ends"),
            };
            match done {
                Ok(Ok(paired)) => return paired,
                Ok(Err(IdeviceError::RemotePairing(RemotePairingError::SrpAuthFailed))) => {
                    wrong += 1;
                    if wrong == limits.wrong_codes {
                        return Err(Error::Invalid(format!(
                            "stopped after {wrong} wrong codes, nothing was paired"
                        )));
                    }
                    say(&format!(
                        "That code was wrong. Choose {NAME} on the iPhone again to get a new one."
                    ));
                }
                Err(_) if shown.get() => {
                    return Err(Error::Connect(
                        "nobody typed the code in time, nothing was paired".into(),
                    ));
                }
                Ok(Err(_)) if shown.get() => {
                    return Err(Error::Invalid(
                        "the iPhone ended the pairing before it was finished".into(),
                    ));
                }
                Err(_) => say("An iPhone connected but did not start to pair. Still waiting."),
                // The library's own words, which do not name the iPhone.
                Ok(Err(e)) => say(&format!("An iPhone could not start to pair: {e}")),
            }
        }
    };
    timeout(limits.total, work).await.unwrap_or_else(|_| {
        Err(Error::Connect(
            "no iPhone paired in time. Check that it is on the same Wi-Fi as this computer".into(),
        ))
    })
}

async fn next(listener: &TcpListener) -> (TcpStream, SocketAddr) {
    loop {
        match listener.accept().await {
            Ok(connection) => return connection,
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
}

/// Only one iPhone at a time.
async fn turn_away(listener: &TcpListener) {
    loop {
        drop(next(listener).await);
    }
}

/// Other devices on the Wi-Fi may try every open port.
async fn is_iphone(stream: &TcpStream, limit: Duration) -> bool {
    let word = async {
        let mut start = [0; MAGIC.len()];
        loop {
            match stream.peek(&mut start).await {
                Ok(n) if n > 0 && MAGIC.starts_with(&start[..n]) => {
                    if n == MAGIC.len() {
                        return true;
                    }
                    sleep(Duration::from_millis(20)).await;
                }
                _ => return false,
            }
        }
    };
    timeout(limit, word).await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
    use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::Aead};
    use hkdf::Hkdf;
    use idevice::remote_pairing::RpPairingSocketProvider;
    use idevice_srp::{client::SrpClient, groups::G_3072};
    use serde_json::json;
    use sha2::Sha512;
    use tokio::sync::mpsc;

    use super::*;

    const STATE: u8 = 6;
    const QUICK: Limits = Limits {
        total: Duration::from_secs(20),
        one: Duration::from_secs(10),
        first_word: Duration::from_secs(1),
        wrong_codes: 3,
    };

    /// What an iPhone does when its owner chooses this computer. Written from the
    /// library's side for computers.
    struct FakeIPhone {
        socket: RpPairingSocket<TcpStream>,
        sent: usize,
        /// Its public key, as it sends it.
        key: Vec<u8>,
    }

    /// The first key in RFC 8032.
    const KEY: &str = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";

    impl FakeIPhone {
        async fn choose_computer(port: u16) -> Self {
            let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let socket = RpPairingSocket::new(stream);
            let key = B64.decode(KEY).unwrap();
            let mut phone = Self {
                socket,
                sent: 0,
                key,
            };
            phone
                .send(json!({"request": {"_0": {"handshake": {"_0": {
                "hostOptions": {"attemptPairVerify": false}, "wireProtocolVersion": 26}}}}}))
                .await;
            let answer = phone.socket.recv_plain().await.unwrap();
            assert!(format!("{answer:?}").contains("orchardhand"));
            phone.send_parts(&[(0, &[0]), (STATE, &[1])]).await;
            phone
        }

        async fn send(&mut self, value: serde_json::Value) {
            self.socket.send_plain(value, self.sent).await.unwrap();
            self.sent += 1;
        }

        async fn send_parts(&mut self, parts: &[(u8, &[u8])]) {
            let data = B64.encode(join(parts));
            self.send(json!({"event": {"_0": {"pairingData": {"_0": {
                "data": data, "startNewSession": false, "kind": "setupManualPairing"}}}}}))
                .await;
        }

        async fn part(&mut self, bytes: &[u8], kind: u8) -> Vec<u8> {
            let (mut rest, mut found) = (bytes, Vec::new());
            while let [k, length, tail @ ..] = rest {
                let (value, tail) = tail.split_at(*length as usize);
                if *k == kind {
                    found.extend_from_slice(value);
                }
                rest = tail;
            }
            found
        }

        async fn receive(&mut self) -> Vec<u8> {
            let message = self.socket.recv_plain().await.unwrap();
            let mut at = &message;
            for key in ["event", "_0", "pairingData", "_0", "data"] {
                at = &at.as_dictionary().unwrap()[key];
            }
            B64.decode(at.as_string().unwrap()).unwrap()
        }

        /// Whether the computer took the code.
        async fn type_code(&mut self, code: &str) -> bool {
            let challenge = self.receive().await;
            let salt = self.part(&challenge, 2).await;
            let key = self.part(&challenge, 3).await;
            let srp = SrpClient::<Sha512>::new(&G_3072);
            let secret = [7; 32];
            let public = srp.compute_public_ephemeral(&secret);
            let proof = srp
                .process_reply(&secret, b"Pair-Setup", code.as_bytes(), &salt, &key, false)
                .unwrap();
            self.send_parts(&[(STATE, &[3]), (3, &public), (4, proof.proof())])
                .await;
            let answer = self.receive().await;
            if !self.part(&answer, 7).await.is_empty() {
                return false;
            }
            proof
                .verify_server(&self.part(&answer, 4).await)
                .expect("the computer knows the code");

            let mut key = [0; 32];
            Hkdf::<Sha512>::new(Some(b"Pair-Setup-Encrypt-Salt"), proof.key())
                .expand(b"Pair-Setup-Encrypt-Info", &mut key)
                .unwrap();
            let cipher = ChaCha20Poly1305::new(&key.into());
            let mut info = vec![0xE5];
            for (name, value) in [
                ("accountID", "fake"),
                ("model", "iPhone0,0"),
                ("name", "fake"),
                ("remotepairing_udid", "fake"),
            ] {
                for text in [name, value] {
                    info.push(0x40 + text.len() as u8);
                    info.extend_from_slice(text.as_bytes());
                }
            }
            info.extend_from_slice(b"\x46altIRK\x80");
            info.extend_from_slice(&[9; 16]);
            let identity = cipher
                .encrypt(
                    b"\0\0\0\0PS-Msg05".into(),
                    &join(&[(3, &self.key), (17, &info)])[..],
                )
                .unwrap();
            self.send_parts(&[(5, &identity), (STATE, &[5])]).await;
            let answer = self.receive().await;
            let ours = self.part(&answer, 5).await;
            cipher
                .decrypt(b"\0\0\0\0PS-Msg06".into(), &ours[..])
                .unwrap();
            true
        }
    }

    fn join(parts: &[(u8, &[u8])]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (kind, value) in parts {
            for chunk in value.chunks(255) {
                bytes.extend([*kind, chunk.len() as u8]);
                bytes.extend_from_slice(chunk);
            }
        }
        bytes
    }

    /// Run the computer's side next to `phone`, which gets the port and the codes.
    async fn with<F: Future<Output = ()>>(
        limits: Limits,
        phone: impl FnOnce(u16, mpsc::UnboundedReceiver<String>) -> F,
    ) -> (Result<Pairing>, Vec<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (codes, shown) = mpsc::unbounded_channel();
        let lines = RefCell::new(Vec::new());
        let say = |line: &str| {
            if let Some(code) = line.strip_prefix("Code: ") {
                let _ = codes.send(code.replace(' ', ""));
            }
            lines.borrow_mut().push(line.to_owned());
        };
        let host = PairableHostInfo::generate(NAME, MODEL);
        let pairing = RpPairingFile::generate("test");
        // A mistake must fail, not hang.
        let both = async {
            tokio::join!(
                async {
                    let result = accept(&listener, &host, pairing, &say, &limits).await;
                    drop(listener);
                    result
                },
                phone(port, shown),
            )
        };
        let (result, ()) = timeout(Duration::from_secs(60), both).await.unwrap();
        // A program that another test starts has our open files for a moment, and with
        // them this port.
        let closed = async {
            while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(5), closed)
            .await
            .expect("it still listens");
        (result, lines.into_inner())
    }

    fn wrong(code: &str) -> &'static str {
        if code == "000000" { "000001" } else { "000000" }
    }

    #[tokio::test]
    async fn the_right_code_pairs_even_after_a_wrong_one() {
        let (result, lines) = with(QUICK, |port, mut codes| async move {
            let mut phone = FakeIPhone::choose_computer(port).await;
            let first = codes.recv().await.unwrap();
            assert!(!phone.type_code(wrong(&first)).await);
            let mut phone = FakeIPhone::choose_computer(port).await;
            let second = codes.recv().await.unwrap();
            assert!(phone.type_code(&second).await);
        })
        .await;
        let saved: plist::Dictionary = plist::from_bytes(&result.unwrap().to_bytes()).unwrap();
        assert_eq!(saved["alt_irk"].as_data(), Some(&[9; 16][..]));
        let key = B64.encode(saved["iphone_public_key"].as_data().unwrap());
        assert_eq!(key, KEY);
        let code = lines[0].strip_prefix("Code: ").unwrap();
        assert_eq!(code.split(' ').count(), 6, "{code}");
        assert!(code.split(' ').all(|digit| digit.len() == 1), "{code}");
    }

    #[tokio::test]
    async fn an_iphone_that_sends_no_key_is_not_saved() {
        let (result, _) = with(QUICK, |port, mut codes| async move {
            let mut phone = FakeIPhone::choose_computer(port).await;
            phone.key.clear();
            let code = codes.recv().await.unwrap();
            assert!(phone.type_code(&code).await);
        })
        .await;
        let error = result.err().unwrap().to_string();
        assert!(error.contains("nothing was saved"), "{error}");
    }

    #[tokio::test]
    async fn three_wrong_codes_end_it() {
        let (result, _) = with(QUICK, |port, mut codes| async move {
            for _ in 0..3 {
                let mut phone = FakeIPhone::choose_computer(port).await;
                let code = codes.recv().await.unwrap();
                assert!(!phone.type_code(wrong(&code)).await);
            }
        })
        .await;
        assert!(result.err().unwrap().to_string().contains("3 wrong codes"));
    }

    #[tokio::test]
    async fn cancelling_on_the_iphone_ends_it() {
        let (result, _) = with(QUICK, |port, mut codes| async move {
            let phone = FakeIPhone::choose_computer(port).await;
            codes.recv().await.unwrap();
            drop(phone);
        })
        .await;
        assert!(result.err().unwrap().to_string().contains("ended"));
    }

    #[tokio::test]
    async fn a_code_that_nobody_types_runs_out() {
        // Long enough for a slow computer to get as far as the code.
        let one = Duration::from_secs(3);
        let (result, _) = with(Limits { one, ..QUICK }, |port, mut codes| async move {
            let _phone = FakeIPhone::choose_computer(port).await;
            codes.recv().await.unwrap();
            sleep(Duration::from_secs(4)).await;
        })
        .await;
        assert!(result.err().unwrap().to_string().contains("nobody typed"));
    }

    #[tokio::test]
    async fn nobody_comes() {
        let total = Duration::from_millis(300);
        let (result, lines) = with(Limits { total, ..QUICK }, |_, _| async {}).await;
        assert!(result.err().unwrap().to_string().contains("same Wi-Fi"));
        assert!(lines.is_empty());
    }

    #[tokio::test]
    async fn others_on_the_network_do_not_get_in_the_way() {
        let (result, lines) = with(QUICK, |port, mut codes| async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let at = ("127.0.0.1", port);
            let _silent = TcpStream::connect(at).await.unwrap();
            let mut browser = TcpStream::connect(at).await.unwrap();
            browser.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
            let mut phone = FakeIPhone::choose_computer(port).await;
            let code = codes.recv().await.unwrap();
            // A second one is turned away while the first one pairs.
            let mut second = TcpStream::connect(at).await.unwrap();
            assert!(matches!(second.read(&mut [0; 1]).await, Ok(0) | Err(_)));
            assert!(phone.type_code(&code).await);
        })
        .await;
        result.unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
    }

    #[test]
    fn only_the_local_network_hears_of_it() {
        for (ip, local) in [
            ("192.168.0.7", true),
            ("100.63.0.1", true),
            ("100.64.0.1", false),
            ("100.127.0.1", false),
            ("127.0.0.1", false),
            ("fe80::1", false),
        ] {
            assert_eq!(is_local_network(ip.parse().unwrap()), local, "{ip}");
        }
    }

    /// Needs a network. Run by hand and look with `dns-sd -B _ohand-pairing-self-test._tcp`.
    #[tokio::test]
    #[ignore = "announces a name on the network"]
    async fn announce() {
        let host = PairableHostInfo::generate(NAME, MODEL);
        let id = Uuid::new_v4().to_string();
        let service = "_ohand-pairing-self-test._tcp.local.";
        let announced = Announced::start(service, &host, &id, 9).unwrap();
        sleep(Duration::from_secs(8)).await;
        announced.stop().await;
    }
}
