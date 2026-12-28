//! Pair an iPhone without a cable. Since iOS 27, the iPhone looks for computers
//! on its Wi-Fi and its owner types a code that the computer shows.

pub mod far;
mod link;
pub mod near;
pub mod on_phone;
#[cfg(test)]
mod passed_on;

use std::{
    cell::Cell,
    fmt,
    future::pending,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use idevice::{
    IdeviceError, ReadWrite,
    remote_pairing::{
        PAIRABLE_HOST_SERVICE_TYPE, PairableHost, PairableHostInfo, RpPairingFile, RpPairingSocket,
        errors::RemotePairingError,
    },
};
use mdns_sd::{IfKind, IfPredicate, ServiceDaemon, ServiceInfo};
use serde::{Deserialize, Serialize};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
    time::{Instant, sleep, sleep_until, timeout, timeout_at},
};
use uuid::Uuid;

use crate::{
    identity::{Overheard, Paired, Pairing},
    phone::{Error, Result},
};

/// What the iPhone calls this computer. Everyone on the Wi-Fi can see it, so it
/// is not the computer's own name.
const NAME: &str = "orchardhand";
/// The same for an agent on another computer, so that the owner can tell which pairing to
/// remove on the iPhone. It is only shown: every pairing has an identifier of its own.
pub(crate) const AGENT_NAME: &str = "orchardhand agent";
/// iOS only expects Macs here.
const MODEL: &str = "Mac17,7";
/// How every message of the pairing starts.
const MAGIC: &[u8] = b"RPPairing";

struct Limits {
    /// For all of it. `None` waits until someone stops it.
    total: Option<Duration>,
    /// For an iPhone that connected to get as far as the code. Its owner may have to
    /// type its passcode first.
    start: Duration,
    /// When it is worth to say that the code is not there yet.
    slow: Duration,
    /// For one iPhone, from its code to a finished pairing.
    one: Duration,
    /// For a new connection to show that it is an iPhone.
    first_word: Duration,
    /// Until the same iPhone can begin anew while its code is still shown.
    settled: Duration,
    wrong_codes: u32,
    /// After that many wrong codes, and twice as long each time. `None` ends with the
    /// first iPhone that fails.
    pause: Option<Duration>,
    /// After an iPhone that left without a code typed.
    rest: Duration,
}

impl Limits {
    /// Whether another connection takes the place of the one that came, or got its code,
    /// so long ago. Not one from elsewhere: some devices come and go all the time, and
    /// the owner may be typing the passcode.
    fn makes_room(&self, is_same: bool, came: Duration, code: Option<Duration>) -> bool {
        is_same && code.unwrap_or(came) >= self.settled
    }
}

/// How often the time is looked at.
const CHECK: Duration = Duration::from_millis(250);
/// Then somebody has to say that it should go on.
const PAUSES: u32 = 5;

const LIMITS: Limits = Limits {
    total: Some(Duration::from_secs(5 * 60)),
    start: Duration::from_secs(5 * 60),
    slow: Duration::from_secs(2),
    one: Duration::from_secs(2 * 60),
    first_word: Duration::from_secs(5),
    settled: Duration::from_secs(3),
    wrong_codes: 3,
    pause: None,
    rest: Duration::from_secs(1),
};

/// For someone who has to find the way on the iPhone first.
const PATIENT: Limits = Limits {
    total: None,
    one: Duration::from_secs(5 * 60),
    pause: Some(Duration::from_secs(30)),
    ..LIMITS
};

/// What happens while this computer waits for an iPhone.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// The iPhone can find this computer from now on.
    Listening,
    /// An iPhone connected and has no code yet.
    Came,
    /// The 6 digits that the owner types on the iPhone. The ones before are void.
    Code(String),
    WrongCode,
    /// The owner chose this computer again. Another code follows.
    Again,
    /// Too often, so nobody can pair for this long.
    WrongCodes(Duration),
    /// That time is over.
    GoesOn,
    /// Nobody typed the code in time.
    TooOld,
    /// The iPhone went away while its code was shown.
    Ended,
    /// An iPhone connected but got no code.
    NotStarted,
    /// The same, with the library's own words, which do not name the iPhone.
    #[serde(skip)]
    CannotStart(String),
}

/// Without the digits, so that they get into no log.
impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Listening => "Listening",
            Self::Came => "Came",
            Self::Code(_) => "Code(..)",
            Self::WrongCode => "WrongCode",
            Self::Again => "Again",
            Self::WrongCodes(pause) => return write!(f, "WrongCodes({pause:?})"),
            Self::GoesOn => "GoesOn",
            Self::TooOld => "TooOld",
            Self::Ended => "Ended",
            Self::NotStarted => "NotStarted",
            Self::CannotStart(why) => return write!(f, "CannotStart({why:?})"),
        })
    }
}

/// Nobody came before the time was up.
pub const NOBODY: &str = "no iPhone paired in time";
/// It paused often enough, and codes were still wrong.
pub const TOO_MANY: &str = "too many wrong codes";

/// What the owner does on the iPhone.
pub const HOW: &[&str] = &[
    "On the iPhone, connected to the same Wi-Fi as this computer:",
    "1. Open Settings, Privacy & Security, Developer Mode.",
    "2. Choose \"Pair with orchardhand\" in the list of other devices there, and confirm it.",
    "3. If the iPhone asks for its passcode, type it on the iPhone, never here.",
    "4. Type the 6-digit code that appears here.",
    "Waiting for 5 minutes. Press Control-C to cancel.",
];

/// Let one iPhone on the same Wi-Fi pair with this computer. This computer only
/// listens until this returns. `say` gets the lines of `how` once it listens, and
/// then the code, as plain lines of text.
pub async fn over_wifi(how: &[&str], say: &dyn Fn(&str)) -> Result<Pairing> {
    let tell = |event: Event| match event {
        Event::Listening => how.iter().for_each(|line| say(line)),
        // With spaces, screen readers say one digit at a time.
        Event::Code(code) => say(&format!("Code: {}", spread(&code, " "))),
        Event::WrongCode => say(&format!(
            "That code was wrong. Choose \"Pair with {NAME}\" on the iPhone again to get a new one."
        )),
        Event::Came => say(
            "An iPhone is here. The code appears once it is ready for it. If nothing shows on your \
             iPhone, this may be another device.",
        ),
        Event::NotStarted => say("An iPhone connected but did not start to pair. Still waiting."),
        Event::CannotStart(why) => say(&format!("An iPhone could not start to pair: {why}")),
        Event::Again => say("The iPhone started again. The code before no longer works."),
        // These end it, and the error says so.
        Event::WrongCodes(_) | Event::GoesOn | Event::TooOld | Event::Ended => {}
    };
    let leave = Notify::new();
    tokio::select! {
        result = wait(&LIMITS, &leave, &tell) => result,
        _ = tokio::signal::ctrl_c() => Err(Error::Invalid("cancelled, nothing was paired".into())),
    }
}

/// Like [`over_wifi`], but what goes wrong on the iPhone does not end it. Only `total`
/// does, or dropping this, or so many wrong codes that somebody may be guessing. `leave`
/// lets go of an iPhone that has no code yet, and the next one can come.
pub async fn until_paired(
    total: Option<Duration>,
    leave: &Notify,
    tell: &dyn Fn(Event),
) -> Result<Pairing> {
    wait(&Limits { total, ..PATIENT }, leave, tell).await
}

/// The digits of a code one by one.
pub fn spread(code: &str, between: &str) -> String {
    let digits: Vec<String> = code.chars().map(String::from).collect();
    digits.join(between)
}

async fn wait(limits: &Limits, leave: &Notify, tell: &dyn Fn(Event)) -> Result<Pairing> {
    // A name of its own for every pairing. iOS may replace a pairing that has the
    // same name, and that could be the one of another computer.
    let pairing = RpPairingFile::generate(&Uuid::new_v4().to_string());
    let host = PairableHostInfo::generate(NAME, MODEL);
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
        .await
        .map_err(|e| Error::Connect(format!("cannot listen on this computer: {e}")))?;
    let port = listener.local_addr().map_err(cannot_announce)?.port();
    let id = &pairing.identifier;
    let records = host.mdns_txt_records(id);
    let announced = Announced::start(PAIRABLE_HOST_SERVICE_TYPE, &records, id, port)
        .map_err(cannot_announce)?;

    tell(Event::Listening);
    let result = accept(&listener, &host, pairing, tell, leave, limits).await;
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
    fn start(
        service: &str,
        records: &[(String, String)],
        id: &str,
        port: u16,
    ) -> mdns_sd::Result<Self> {
        let announced = Self(ServiceDaemon::new()?);
        let daemon = &announced.0;
        // Apple's name is longer than the 15 characters that are usual.
        daemon.set_service_name_len_max(30)?;
        daemon.disable_interface(IfKind::All)?;
        daemon.enable_interface(IfKind::Predicate(IfPredicate::new(|interface| {
            is_local_network(interface.ip())
        })))?;
        let service = ServiceInfo::new(service, id, &format!("{id}.local."), "", port, records)?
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

/// Where iPhones that want to pair come from.
trait Door {
    type Stream: ReadWrite;
    /// Tells devices apart.
    type Who: Copy + PartialEq;

    async fn next(&self) -> (Self::Stream, Self::Who);

    /// Whether it says what only an iPhone would, within this time.
    async fn is_iphone(&self, stream: &Self::Stream, limit: Duration) -> bool;
}

impl Door for TcpListener {
    type Stream = TcpStream;
    type Who = IpAddr;

    async fn next(&self) -> (TcpStream, IpAddr) {
        let (stream, from) = next(self).await;
        (stream, from.ip())
    }

    async fn is_iphone(&self, stream: &TcpStream, limit: Duration) -> bool {
        is_iphone(stream, limit).await
    }
}

/// Wait for one iPhone to finish pairing.
async fn accept<D: Door>(
    door: &D,
    host: &PairableHostInfo,
    mut pairing: RpPairingFile,
    tell: &dyn Fn(Event),
    leave: &Notify,
    limits: &Limits,
) -> Result<Pairing> {
    let until = limits.total.map(|total| Instant::now() + total);
    let is_over = || until.is_some_and(|until| until <= Instant::now());
    let nobody = || {
        Error::Connect(format!(
            "{NOBODY}. Check that it is on the same Wi-Fi as this computer"
        ))
    };
    let next_iphone = async || {
        loop {
            let (stream, from) = door.next().await;
            if door.is_iphone(&stream, limits.first_word).await {
                return (stream, from);
            }
        }
    };
    {
        let mut wrong = 0;
        let mut pauses = 0;
        let mut again = None;
        loop {
            // The one that is there may finish, because its owner may be typing. After
            // that no other one counts, however many come.
            if is_over() {
                return Err(nobody());
            }
            let (stream, from) = match (again.take(), until) {
                (Some(connection), _) => connection,
                (None, None) => next_iphone().await,
                (None, Some(until)) => timeout_at(until, next_iphone())
                    .await
                    .map_err(|_| nobody())?,
            };
            let came = Instant::now();
            let shown = Cell::new(None::<Instant>);
            let is_paired = Cell::new(false);
            let one = async {
                let (socket, heard) = Overheard::new(RpPairingSocket::new_device(stream));
                let mut host = PairableHost::new(socket, host.clone());
                let show = async |code: String| {
                    shown.set(Some(Instant::now()));
                    tell(Event::Code(code));
                };
                host.accept(&mut pairing, show).await?;
                is_paired.set(true);
                // The last message is still on its way.
                sleep(Duration::from_millis(500)).await;
                Ok(heard.finish(Paired::WasAsked, pairing.clone(), host.encryption_key()))
            };
            let too_long = async {
                let mut is_told = false;
                loop {
                    // The iPhone has it already, so it must not be lost here.
                    if is_paired.get() {
                        pending::<()>().await;
                    }
                    if !is_told && shown.get().is_none() && came.elapsed() >= limits.slow {
                        is_told = true;
                        tell(Event::Came);
                    }
                    let until = match shown.get() {
                        Some(at) => at + limits.one,
                        None => came + limits.start,
                    };
                    if until <= Instant::now() {
                        return;
                    }
                    // The code can come at any time.
                    sleep_until(until.min(Instant::now() + CHECK)).await;
                }
            };
            let is_let_go = async {
                loop {
                    leave.notified().await;
                    if shown.get().is_none() {
                        return;
                    }
                }
            };
            let may_begin_anew = |other: D::Who| {
                let shown = shown.get().map(|at| at.elapsed());
                !is_paired.get() && limits.makes_room(other == from, came.elapsed(), shown)
            };
            let done = tokio::select! {
                // First, so that a wrong code counts although the iPhone is back already.
                biased;
                done = one => Some(done),
                () = too_long => None,
                () = is_let_go => {
                    sleep(limits.rest).await;
                    continue;
                }
                connection = same_again(door, &may_begin_anew, limits) => {
                    again = Some(connection);
                    if shown.get().is_some() {
                        tell(Event::Again);
                    }
                    continue;
                }
            };
            let shown = shown.get().is_some();
            match done {
                Some(Ok(paired)) => return paired,
                Some(Err(IdeviceError::RemotePairing(RemotePairingError::SrpAuthFailed))) => {
                    wrong += 1;
                    if wrong < limits.wrong_codes {
                        tell(Event::WrongCode);
                        continue;
                    }
                    let Some(pause) = limits.pause else {
                        return Err(Error::Invalid(format!(
                            "stopped after {wrong} wrong codes, nothing was paired"
                        )));
                    };
                    if pauses == PAUSES {
                        return Err(Error::Invalid(format!("{TOO_MANY}, nothing was paired")));
                    }
                    let pause = pause * 2u32.pow(pauses);
                    pauses += 1;
                    tell(Event::WrongCodes(pause));
                    let goes_on = Instant::now() + pause;
                    sleep_until(until.map_or(goes_on, |until| until.min(goes_on))).await;
                    if is_over() {
                        return Err(nobody());
                    }
                    tell(Event::GoesOn);
                    wrong = 0;
                    continue;
                }
                None if shown && limits.pause.is_none() => {
                    return Err(Error::Connect(
                        "nobody typed the code in time, nothing was paired".into(),
                    ));
                }
                Some(Err(_)) if shown && limits.pause.is_none() => {
                    return Err(Error::Invalid(
                        "the iPhone ended the pairing before it was finished".into(),
                    ));
                }
                None if shown => tell(Event::TooOld),
                Some(Err(_)) if shown => tell(Event::Ended),
                None => tell(Event::NotStarted),
                Some(Err(e)) => tell(Event::CannotStart(e.to_string())),
            }
            // Some devices would come back at once, again and again.
            sleep(limits.rest).await;
        }
    }
}

async fn next(listener: &TcpListener) -> (TcpStream, SocketAddr) {
    loop {
        match listener.accept().await {
            Ok(connection) => return connection,
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
}

/// Only one iPhone at a time. The others are turned away, so that nobody else can end
/// a pairing. But the same one may have lost its first connection
/// without a word, and its owner chose this computer again.
async fn same_again<D: Door>(
    door: &D,
    may_begin_anew: &dyn Fn(D::Who) -> bool,
    limits: &Limits,
) -> (D::Stream, D::Who) {
    loop {
        let (stream, from) = door.next().await;
        if may_begin_anew(from)
            && door.is_iphone(&stream, limits.first_word).await
            && may_begin_anew(from)
        {
            return (stream, from);
        }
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
    use tokio::{io::AsyncWriteExt, sync::mpsc};

    use super::*;

    const STATE: u8 = 6;
    const QUICK: Limits = Limits {
        total: Some(Duration::from_secs(20)),
        start: Duration::from_secs(10),
        slow: Duration::from_secs(9),
        one: Duration::from_secs(10),
        first_word: Duration::from_secs(1),
        settled: Duration::ZERO,
        wrong_codes: 3,
        pause: None,
        rest: Duration::from_millis(10),
    };
    /// Goes on after everything that goes wrong.
    const PATIENT: Limits = Limits {
        pause: Some(Duration::from_millis(300)),
        ..QUICK
    };

    /// What an iPhone does when its owner chooses this computer. Written from the
    /// library's side for computers.
    pub(super) struct FakeIPhone {
        pub(super) socket: RpPairingSocket<TcpStream>,
        sent: usize,
        /// Its public key, as it sends it.
        key: Vec<u8>,
    }

    /// The first key in RFC 8032.
    const KEY: &str = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";

    impl FakeIPhone {
        pub(super) async fn choose_computer(port: u16) -> Self {
            Self::connect(port).await.ask_for_a_code().await
        }

        pub(super) async fn ask_for_a_code(mut self) -> Self {
            self.send_parts(&[(0, &[0]), (STATE, &[1])]).await;
            self
        }

        pub(super) async fn connect(port: u16) -> Self {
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
            phone
        }

        pub(super) async fn send(&mut self, value: serde_json::Value) {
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
        pub(super) async fn type_code(&mut self, code: &str) -> bool {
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
    ) -> (Result<Pairing>, Vec<Event>) {
        with_owner(limits, false, phone).await
    }

    /// With `leaves`, the owner lets go of whatever came and has no code.
    async fn with_owner<F: Future<Output = ()>>(
        limits: Limits,
        leaves: bool,
        phone: impl FnOnce(u16, mpsc::UnboundedReceiver<String>) -> F,
    ) -> (Result<Pairing>, Vec<Event>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (codes, shown) = mpsc::unbounded_channel();
        let events = RefCell::new(Vec::new());
        let leave = Notify::new();
        let tell = |event: Event| {
            if leaves && event == Event::Came {
                leave.notify_waiters();
            }
            if let Event::Code(code) = &event {
                let _ = codes.send(code.clone());
            }
            events.borrow_mut().push(event);
        };
        let host = PairableHostInfo::generate(NAME, MODEL);
        let pairing = RpPairingFile::generate("test");
        // A mistake must fail, not hang.
        let both = async {
            tokio::join!(
                async {
                    let result = accept(&listener, &host, pairing, &tell, &leave, &limits).await;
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
        (result, events.into_inner())
    }

    pub(super) fn wrong(code: &str) -> &'static str {
        if code == "000000" { "000001" } else { "000000" }
    }

    #[tokio::test]
    async fn the_right_code_pairs_even_after_a_wrong_one() {
        let (result, events) = with(QUICK, |port, mut codes| async move {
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
        let [Event::Code(code), Event::WrongCode, Event::Code(_)] = &events[..] else {
            panic!("{events:?}");
        };
        assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(spread("123456", " "), "1 2 3 4 5 6");
    }

    /// For setup, where someone may need several tries.
    #[tokio::test]
    async fn goes_on_after_everything_that_goes_wrong() {
        let one = Duration::from_secs(3);
        let (result, events) = with(Limits { one, ..PATIENT }, |port, mut codes| async move {
            for _ in 0..3 {
                let mut phone = FakeIPhone::choose_computer(port).await;
                let code = codes.recv().await.unwrap();
                assert!(!phone.type_code(wrong(&code)).await);
            }
            // Cancelled on the iPhone.
            let phone = FakeIPhone::choose_computer(port).await;
            codes.recv().await.unwrap();
            drop(phone);
            // Nobody is back at once.
            sleep(Duration::from_millis(200)).await;
            // Nobody types.
            let _phone = FakeIPhone::choose_computer(port).await;
            codes.recv().await.unwrap();
            sleep(Duration::from_secs(4)).await;
            let mut phone = FakeIPhone::choose_computer(port).await;
            let code = codes.recv().await.unwrap();
            assert!(phone.type_code(&code).await);
        })
        .await;
        result.unwrap();
        let but_codes: Vec<_> = events
            .into_iter()
            .filter(|event| !matches!(event, Event::Code(_)))
            .collect();
        let wrong = Event::WrongCode;
        let wrongs = Event::WrongCodes(PATIENT.pause.unwrap());
        let expected = [
            wrong.clone(),
            wrong,
            wrongs,
            Event::GoesOn,
            Event::Ended,
            Event::TooOld,
        ];
        assert_eq!(but_codes, expected);
    }

    /// Nobody can go on to guess for a whole night.
    #[tokio::test]
    async fn waits_longer_after_wrong_codes_and_then_gives_up() {
        let pause = Some(Duration::from_millis(5));
        let (result, events) = with(Limits { pause, ..PATIENT }, |port, mut codes| async move {
            for _ in 0..3 * (PAUSES + 1) {
                let mut phone = FakeIPhone::choose_computer(port).await;
                let code = codes.recv().await.unwrap();
                assert!(!phone.type_code(wrong(&code)).await);
            }
        })
        .await;
        assert!(result.err().unwrap().to_string().contains(TOO_MANY));
        let pauses = events.iter().filter_map(|event| match event {
            Event::WrongCodes(pause) => Some(pause.as_millis()),
            _ => None,
        });
        assert_eq!(pauses.collect::<Vec<_>>(), [5, 10, 20, 40, 80]);
    }

    #[tokio::test]
    async fn rests_after_an_iphone_that_left() {
        let rest = Duration::from_millis(300);
        let (result, events) = with(Limits { rest, ..PATIENT }, |port, mut codes| async move {
            let began = Instant::now();
            for _ in 0..3 {
                drop(FakeIPhone::choose_computer(port).await);
                codes.recv().await.unwrap();
            }
            let mut phone = FakeIPhone::choose_computer(port).await;
            let code = codes.recv().await.unwrap();
            assert!(began.elapsed() >= 3 * rest);
            assert!(phone.type_code(&code).await);
        })
        .await;
        result.unwrap();
        assert_eq!(events.iter().filter(|e| **e == Event::Ended).count(), 3);
    }

    /// Its first connection is still open, for example because the Wi-Fi was gone.
    #[tokio::test]
    async fn the_same_iphone_can_begin_anew() {
        for (settled, begins) in [(Duration::ZERO, true), (Duration::from_secs(9), false)] {
            let limits = Limits { settled, ..PATIENT };
            let (result, events) = with(limits, |port, mut codes| async move {
                let mut first = FakeIPhone::choose_computer(port).await;
                let code = codes.recv().await.unwrap();
                if !begins {
                    // Too soon, so the first one counts.
                    let mut second = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let _ = second.write_all(MAGIC).await;
                    assert!(matches!(second.read(&mut [0; 1]).await, Ok(0) | Err(_)));
                    assert!(first.type_code(&code).await);
                    return;
                }
                let mut second = FakeIPhone::choose_computer(port).await;
                let code = codes.recv().await.unwrap();
                assert!(second.type_code(&code).await);
            })
            .await;
            result.unwrap();
            let again = events
                .iter()
                .filter(|event| **event == Event::Again)
                .count();
            assert_eq!(again, usize::from(begins), "{events:?}");
            assert_eq!(events.len(), 1 + 2 * again, "{events:?}");
        }
    }

    #[tokio::test]
    async fn an_iphone_that_never_starts_is_let_go() {
        let start = Duration::from_millis(300);
        let (result, events) = with(Limits { start, ..PATIENT }, |port, mut codes| async move {
            use tokio::io::AsyncWriteExt;
            let mut silent = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            silent.write_all(MAGIC).await.unwrap();
            sleep(Duration::from_millis(600)).await;
            // Slower than that, but it has its code.
            let mut phone = FakeIPhone::choose_computer(port).await;
            let code = codes.recv().await.unwrap();
            sleep(Duration::from_millis(600)).await;
            assert!(phone.type_code(&code).await);
        })
        .await;
        result.unwrap();
        assert!(
            matches!(events[..], [Event::NotStarted, Event::Code(_)]),
            "{events:?}"
        );
    }

    /// Its owner types the passcode of the iPhone before the code comes.
    #[tokio::test]
    async fn there_is_time_for_the_passcode() {
        let limits = Limits {
            slow: Duration::from_millis(50),
            one: Duration::from_secs(3),
            ..PATIENT
        };
        let (result, events) = with(limits, |port, mut codes| async move {
            let phone = FakeIPhone::connect(port).await;
            sleep(Duration::from_secs(4)).await;
            let mut phone = phone.ask_for_a_code().await;
            let code = codes.recv().await.unwrap();
            assert!(phone.type_code(&code).await);
        })
        .await;
        result.unwrap();
        assert!(
            matches!(events[..], [Event::Came, Event::Code(_)]),
            "{events:?}"
        );
    }

    /// The first connection was lost before there was a code.
    #[tokio::test]
    async fn an_iphone_without_a_code_can_begin_anew() {
        let (result, events) = with(PATIENT, |port, mut codes| async move {
            let _silent = FakeIPhone::connect(port).await;
            let mut phone = FakeIPhone::choose_computer(port).await;
            let code = codes.recv().await.unwrap();
            assert!(phone.type_code(&code).await);
        })
        .await;
        result.unwrap();
        assert!(matches!(events[..], [Event::Code(_)]), "{events:?}");

        let seconds = Duration::from_secs;
        for (is_same, since, code, makes_room) in [
            (true, 1, None, false),
            (true, 4, None, true),
            (false, 200, None, false),
            (true, 60, Some(1), false),
            (true, 60, Some(4), true),
            (false, 200, Some(100), false),
        ] {
            let room = super::PATIENT.makes_room(is_same, seconds(since), code.map(seconds));
            assert_eq!(room, makes_room, "{is_same} {since} {code:?}");
        }
    }

    #[tokio::test]
    async fn the_owner_can_let_go_of_one_without_a_code() {
        let limits = Limits {
            slow: Duration::from_millis(100),
            // Nobody takes the place of the first one by itself.
            settled: Duration::from_secs(60),
            ..PATIENT
        };
        let (result, events) = with_owner(limits, true, |port, mut codes| async move {
            let mut silent = FakeIPhone::connect(port).await;
            assert!(silent.socket.recv_plain().await.is_err());
            let mut phone = FakeIPhone::choose_computer(port).await;
            let code = codes.recv().await.unwrap();
            assert!(phone.type_code(&code).await);
        })
        .await;
        result.unwrap();
        assert!(
            matches!(events[..], [Event::Came, Event::Code(_)]),
            "{events:?}"
        );
    }

    /// The time is up, however many still come.
    #[tokio::test]
    async fn connections_do_not_make_it_wait_longer() {
        for is_iphone in [false, true] {
            let limits = Limits {
                total: Some(Duration::from_millis(500)),
                start: Duration::from_millis(100),
                ..PATIENT
            };
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let host = PairableHostInfo::generate(NAME, MODEL);
            let pairing = RpPairingFile::generate("test");
            let leave = Notify::new();
            let others = async {
                loop {
                    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                    if is_iphone {
                        let _ = stream.write_all(MAGIC).await;
                    }
                    sleep(Duration::from_millis(20)).await;
                }
            };
            // The end of this, and not when the others notice it. Windows tries a closed
            // port again for about 2 seconds.
            let ended = async {
                tokio::select! {
                    result = accept(&listener, &host, pairing, &|_| {}, &leave, &limits) => result,
                    () = others => unreachable!("never ends"),
                }
            };
            let result = timeout(Duration::from_secs(2), ended)
                .await
                .unwrap_or_else(|_| panic!("it still waits, {is_iphone}"));
            assert!(result.err().unwrap().to_string().contains(NOBODY));
        }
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
        let total = Some(Duration::from_millis(300));
        let (result, events) = with(Limits { total, ..QUICK }, |_, _| async {}).await;
        assert!(result.err().unwrap().to_string().contains("same Wi-Fi"));
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn others_on_the_network_do_not_get_in_the_way() {
        let (result, events) = with(QUICK, |port, mut codes| async move {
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
        assert_eq!(events.len(), 1, "{events:?}");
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
        let announced = Announced::start(service, &host.mdns_txt_records(&id), &id, 9).unwrap();
        sleep(Duration::from_secs(8)).await;
        announced.stop().await;
    }
}
