//! Both computers and a pretend iPhone in one program. Nothing is announced.

use std::{
    cell::RefCell,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine as _, prelude::BASE64_STANDARD};
use idevice_srp::{client::SrpClient, groups::G_3072};
use rcgen::{CertificateParams, KeyPair};
use rustls::{
    ServerConfig,
    crypto::ring::sign::any_supported_type,
    pki_types::PrivatePkcs8KeyDer,
    sign::{CertifiedKey, SingleCertAndKey},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Notify, mpsc, watch},
    time::{sleep, timeout},
};
use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};

use super::{
    Event,
    far::{self, Told, Tried},
    link::{
        Invitation, SAID, ToFar, ToNear, VERSION, client, is_answer, is_from_pairing, receive, send,
    },
    near::Near,
    tests::{FakeIPhone, wrong},
};
use crate::{identity::Pairing, phone::Result};

const IPHONE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(100, 101, 102, 103));

/// Nobody is let go.
static STAY: Notify = Notify::const_new();

type Entry = Arc<Mutex<Vec<(String, String)>>>;

/// The computer near the iPhone, the text for the agent, the port for iPhones once there
/// is one, and what it announced.
async fn near(is_near: fn(IpAddr) -> bool) -> (Near, Invitation, watch::Receiver<u16>, Entry) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (port, ports) = watch::channel(0);
    let entry = Entry::default();
    let seen = entry.clone();
    let announce = move |records: &[(String, String)], _: &str, at: u16| {
        *seen.lock().unwrap() = records.to_vec();
        port.send_replace(at);
        Ok(None)
    };
    let near = Near::with(listener, |_, _| true, is_near, Box::new(announce)).unwrap();
    let invitation = near.invitation().text().parse().unwrap();
    (near, invitation, ports, entry)
}

async fn dial(invitation: &Invitation) -> TcpStream {
    TcpStream::connect(invitation.address).await.unwrap()
}

/// An agent that says what it likes.
async fn stranger(invitation: &Invitation, version: u32, secret: &str) -> TlsStream<TcpStream> {
    let tls = TlsConnector::from(client(invitation.certificate).unwrap());
    let name = invitation.address.ip().into();
    let mut stream = tls.connect(name, dial(invitation).await).await.unwrap();
    let secret = secret.to_owned();
    send(&mut stream, &ToNear::Hello { version, secret })
        .await
        .unwrap();
    stream
}

async fn hear(stream: &mut TlsStream<TcpStream>) -> Value {
    let said = timeout(Duration::from_secs(10), receive::<ToFar>(stream)).await;
    match said.unwrap() {
        Ok(said) => serde_json::to_value(said).unwrap(),
        Err(_) => Value::Null,
    }
}

struct Ended {
    /// What the computer near the iPhone heard in the end.
    near: Result<Option<Tried>>,
    far: Result<Pairing>,
    /// What the owner heard at the computer near the iPhone.
    heard: Vec<Event>,
    told: Vec<Told>,
    entry: Vec<(String, String)>,
}

/// All of it, with an owner who allows it when both computers say the same number.
async fn with<F: Future<Output = ()>>(
    tried: Option<Tried>,
    phone: impl FnOnce(u16, mpsc::UnboundedReceiver<String>) -> F,
) -> Ended {
    let (near, invitation, mut port, entry) = near(|_| true).await;
    let (heard, told) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
    let (codes, shown) = mpsc::unbounded_channel();
    let (number, mut numbers) = mpsc::unbounded_channel();
    let tell = |event: Event| {
        if let Event::Code(code) = &event {
            let _ = codes.send(code.clone());
        }
        heard.borrow_mut().push(event);
    };
    let tell_agent = |what: Told| {
        if let Told::Number(shown) = what {
            let _ = number.send(shown);
        }
        told.borrow_mut().push(what);
    };
    let allows = async |number: u8| numbers.recv().await == Some(number);
    let all = async {
        tokio::join!(
            async { Ok(near.run(IPHONE, allows, &STAY, &tell).await?.tried().await) },
            async {
                let mut paired =
                    far::over(dial(&invitation).await, &invitation, &tell_agent).await?;
                assert_eq!(paired.iphone, IPHONE);
                if let Some(tried) = tried {
                    paired.tell(tried).await;
                }
                Ok(paired.pairing)
            },
            async {
                let port = *port.wait_for(|port| *port != 0).await.unwrap();
                phone(port, shown).await;
            },
        )
    };
    let (near, far, ()) = timeout(Duration::from_secs(60), all).await.unwrap();
    let entry = entry.lock().unwrap().clone();
    Ended {
        near,
        far,
        heard: heard.into_inner(),
        told: told.into_inner(),
        entry,
    }
}

/// The bytes of all that the computers said to each other, as deep as they are wrapped.
fn unwrapped() -> Vec<u8> {
    fn add(value: &Value, all: &mut Vec<u8>) {
        match value {
            Value::Array(list) => list.iter().for_each(|value| add(value, all)),
            Value::Object(object) => object.values().for_each(|value| add(value, all)),
            Value::String(text) => {
                all.extend_from_slice(text.as_bytes());
                if let Ok(inner) = serde_json::from_str::<Value>(text)
                    && inner.is_object()
                {
                    add(&inner, all);
                } else if let Ok(bytes) = BASE64_STANDARD.decode(text) {
                    all.extend_from_slice(&bytes);
                }
            }
            _ => {}
        }
        all.push(0);
    }
    let mut all = Vec::new();
    SAID.with_borrow(|said| {
        for said in said {
            add(&serde_json::from_str(said).unwrap(), &mut all);
        }
    });
    all
}

fn has(all: &[u8], part: &[u8]) -> bool {
    assert!(!part.is_empty());
    all.windows(part.len()).any(|window| window == part)
}

#[tokio::test]
async fn the_key_is_made_far_away_and_the_helper_never_sees_it() {
    let ended = with(Some(Tried::Connected), |port, mut codes| async move {
        // A wrong code, one that leaves, and then the right one.
        let mut phone = FakeIPhone::choose_computer(port).await;
        let code = codes.recv().await.unwrap();
        assert!(!phone.type_code(wrong(&code)).await);
        let phone = FakeIPhone::choose_computer(port).await;
        codes.recv().await.unwrap();
        drop(phone);
        sleep(Duration::from_millis(1200)).await;
        let mut phone = FakeIPhone::choose_computer(port).await;
        let code = codes.recv().await.unwrap();
        // It gets the last message, too.
        assert!(phone.type_code(&code).await);
    })
    .await;
    assert_eq!(ended.near.unwrap(), Some(Tried::Connected));
    let pairing = ended.far.unwrap();
    let expected = |event: &Event| match event {
        Event::Code(_) => "code",
        Event::Listening => "listening",
        Event::WrongCode => "wrong",
        Event::Ended => "ended",
        _ => "other",
    };
    let heard: Vec<_> = ended.heard.iter().map(expected).collect();
    assert_eq!(
        heard,
        ["listening", "code", "wrong", "code", "ended", "code"]
    );
    let told = ended.told.iter().filter_map(|told| match told {
        Told::Event(event) => Some(event.clone()),
        Told::Number(_) => None,
    });
    assert_eq!(told.collect::<Vec<_>>(), ended.heard);

    let all = unwrapped();
    // What an iPhone sends openly is found, so the search works.
    let open = SrpClient::<Sha512>::new(&G_3072).compute_public_ephemeral(&[7; 32]);
    assert!(has(&all, &open[..200]));
    let saved: plist::Dictionary = plist::from_bytes(&pairing.to_bytes()).unwrap();
    let keys: Vec<_> = saved
        .iter()
        .filter(|(_, v)| v.as_data().is_some())
        .collect();
    assert!(keys.len() >= 4, "{}", keys.len());
    for (name, value) in keys {
        assert!(!has(&all, value.as_data().unwrap()), "{name}");
    }
    // The helper says each code to the owner and hears it only for that.
    for event in &ended.heard {
        if let Event::Code(code) = event {
            let with_it = SAID.with_borrow(|said| {
                let said = said
                    .iter()
                    .filter(|said| said.contains(&format!("\"{code}\"")));
                said.cloned().collect::<Vec<_>>()
            });
            assert_eq!(with_it, [json!({"Event": {"Code": code}}).to_string()]);
        }
    }
    // The entry is that of the pairing, under ohand's own name.
    let record = |key: &str| {
        ended
            .entry
            .iter()
            .find(|(k, _)| k == key)
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(record("name"), "orchardhand");
    assert_eq!(
        Some(&*record("identifier")),
        saved["identifier"].as_string()
    );
}

/// The first connection of the iPhone is dead, but nobody was told.
#[tokio::test]
async fn the_same_iphone_can_begin_anew_from_far_away() {
    let ended = with(Some(Tried::NotSaved), |port, mut codes| async move {
        let _dead = FakeIPhone::choose_computer(port).await;
        codes.recv().await.unwrap();
        sleep(super::PATIENT.settled + Duration::from_millis(200)).await;
        let mut phone = FakeIPhone::choose_computer(port).await;
        let code = codes.recv().await.unwrap();
        assert!(phone.type_code(&code).await);
    })
    .await;
    assert_eq!(ended.near.unwrap(), Some(Tried::NotSaved));
    ended.far.unwrap();
    assert!(ended.heard.contains(&Event::Again));
}

/// The iPhone is paired, so nobody may say that nothing was.
#[tokio::test]
async fn an_agent_that_goes_after_the_pairing_is_no_failure() {
    let ended = with(None, |port, mut codes| async move {
        let mut phone = FakeIPhone::choose_computer(port).await;
        let code = codes.recv().await.unwrap();
        assert!(phone.type_code(&code).await);
    })
    .await;
    assert_eq!(ended.near.unwrap(), None);
    ended.far.unwrap();
}

#[tokio::test]
async fn the_owner_can_let_go_of_another_device() {
    let (near, invitation, mut port, _) = near(|_| true).await;
    let leave = Notify::new();
    let (codes, mut shown) = mpsc::unbounded_channel();
    let tell = |event| {
        if let Event::Code(code) = event {
            let _ = codes.send(code);
        }
    };
    let phones = async {
        let port = *port.wait_for(|port| *port != 0).await.unwrap();
        // It keeps the place and does nothing.
        let mut other = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        other.write_all(b"RPPairing").await.unwrap();
        sleep(Duration::from_millis(500)).await;
        leave.notify_waiters();
        assert_eq!(other.read(&mut [0]).await.unwrap_or(0), 0);
        let mut phone = FakeIPhone::choose_computer(port).await;
        let code = shown.recv().await.unwrap();
        assert!(phone.type_code(&code).await);
    };
    let all = async {
        tokio::join!(
            near.run(IPHONE, async |_| true, &leave, &tell),
            async { far::over(dial(&invitation).await, &invitation, &|_| {}).await },
            phones,
        )
    };
    let (near, far, ()) = timeout(Duration::from_secs(20), all).await.unwrap();
    assert!(near.is_ok() && far.is_ok());
}

/// Otherwise the text could send the agent to any address.
#[tokio::test]
async fn the_iphone_is_only_looked_for_in_the_tailnet() {
    for elsewhere in ["127.0.0.1", "192.168.0.9", "8.8.8.8", "fd7a:115c:a1e0::9"] {
        let (near, invitation, port, _) = near(|_| true).await;
        let (near, far) = tokio::join!(
            near.run(elsewhere.parse().unwrap(), async |_| true, &STAY, &|_| {}),
            async { far::over(dial(&invitation).await, &invitation, &|_| {}).await },
        );
        let why = far.err().unwrap().to_string();
        assert!(why.contains("not from Tailscale"), "{why}");
        assert!(near.is_err());
        assert_eq!(*port.borrow(), 0);
    }
}

#[tokio::test]
async fn nothing_is_announced_without_the_owner() {
    let (near, invitation, port, _) = near(|_| true).await;
    let (near, far) = tokio::join!(
        near.run(IPHONE, async |_| false, &STAY, &|_| {}),
        far::over(dial(&invitation).await, &invitation, &|_| {}),
    );
    assert!(near.err().unwrap().to_string().contains("did not allow"));
    let why = far.err().unwrap().to_string();
    assert!(why.contains("did not allow"), "{why}");
    assert_eq!(*port.borrow(), 0);
}

#[tokio::test]
async fn only_the_text_lets_in_and_only_once() {
    let (near, invitation, port, _) = near(|_| true).await;
    let (asked, mut asks) = mpsc::unbounded_channel();
    let owner = async |number| {
        asked.send(number).unwrap();
        std::future::pending().await
    };
    let others = async {
        // Someone without a word does not keep others out.
        let _silent = dial(&invitation).await;
        let mut other = stranger(&invitation, VERSION, "guessed").await;
        assert_eq!(hear(&mut other).await, json!({"No": "NotInvited"}));
        assert!(asks.try_recv().is_err());
        let mut old = stranger(&invitation, VERSION + 1, &invitation.secret).await;
        assert_eq!(hear(&mut old).await, json!({"No": "OtherVersion"}));
        assert!(asks.try_recv().is_err());

        let mut agent = stranger(&invitation, VERSION, &invitation.secret).await;
        let number = asks.recv().await.unwrap();
        assert!((10..100).contains(&number));
        assert_eq!(hear(&mut agent).await, json!({"Ask": {"number": number}}));
        let mut again = stranger(&invitation, VERSION, &invitation.secret).await;
        let twice = json!({"No": "UsedTwice"});
        assert_eq!(hear(&mut again).await, twice);
        assert_eq!(hear(&mut agent).await, twice);
    };
    let (ended, ()) = tokio::join!(near.run(IPHONE, owner, &STAY, &|_| {}), others);
    assert!(ended.err().unwrap().to_string().contains("used twice"));
    assert_eq!(*port.borrow(), 0);
    let gone = TcpStream::connect(invitation.address).await;
    assert!(gone.is_err(), "it still listens");
}

/// An agent that has the text and turns against the owner.
#[tokio::test]
async fn passes_on_nothing_but_a_pairing() {
    let id = "9f0c1f2e-5a56-4d1c-8f0b-6f1f6a3f4a11";
    let tag = BASE64_STANDARD.encode([1; 6]);
    let said = |message: Value| json!({"Said": {"phone": 1, "message": message.to_string()}});
    let announce = |id: &str, tag: &str| json!({"Announce": {"identifier": id, "tag": tag}});
    let sealed = json!({"message": {"streamEncrypted": {"_0": "AAAA"}}});
    let request = json!({"message": {"plain": {"_0": {"request": {"_0": {}}}}}});
    let cases = [
        (announce("orchardhand", &tag), None),
        (announce(id, "bmFtZQ=="), None),
        (announce(id, &tag), Some(said(sealed))),
        (announce(id, &tag), Some(said(request))),
        (
            announce(id, &tag),
            Some(json!({"Event": {"Code": "1\n2345"}})),
        ),
        (announce(id, &tag), Some(json!({"Event": "Listening"}))),
        (
            announce(id, &tag),
            Some(json!({"Event": {"WrongCodes": {"secs": 601, "nanos": 0}}})),
        ),
        // Nothing is paired yet.
        (announce(id, &tag), Some(json!({"Tried": "Connected"}))),
    ];
    for (announce, then) in cases {
        let (near, invitation, mut port, _) = near(|_| true).await;
        let heard = RefCell::new(Vec::new());
        let bad = async {
            let mut agent = stranger(&invitation, VERSION, &invitation.secret).await;
            hear(&mut agent).await;
            assert!(hear(&mut agent).await["Allowed"]["seconds"].as_u64() < Some(600));
            send(&mut agent, &announce).await.unwrap();
            let Some(then) = &then else {
                assert_eq!(hear(&mut agent).await, json!({"No": "Other"}));
                return;
            };
            assert_eq!(hear(&mut agent).await, json!("Listening"));
            let port = *port.wait_for(|port| *port != 0).await.unwrap();
            let mut phone = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            phone.write_all(b"RPPairing").await.unwrap();
            let came = hear(&mut agent).await;
            assert_eq!(came, json!({"Came": {"phone": 1, "device": 0}}));
            send(&mut agent, then).await.unwrap();
            assert_eq!(hear(&mut agent).await, json!({"No": "Other"}));
            let mut got = Vec::new();
            let _ = phone.read_to_end(&mut got).await;
            assert!(got.is_empty());
        };
        let tell = |event| heard.borrow_mut().push(event);
        let (ended, ()) = tokio::join!(near.run(IPHONE, async |_| true, &STAY, &tell), bad);
        assert!(ended.is_err());
        let expected = then.map(|_| Event::Listening);
        assert_eq!(heard.into_inner(), Vec::from_iter(expected));
    }
}

/// What an iPhone says after it was paired is for whoever has the key.
#[test]
fn knows_what_belongs_to_a_pairing() {
    let whole = |said: Value| json!({"message": {"plain": {"_0": said}}}).to_string();
    let part = |kind: &str| {
        whole(json!({"event": {"_0": {"pairingData": {"_0": {"data": "", "kind": kind}}}}}))
    };
    let handshake = whole(json!({"response": {"_1": {"handshake": {"_0": {}}}}}));
    assert!(is_answer(&part("setupManualPairing")) && is_answer(&handshake));
    let listener = whole(json!({"response": {"_1": {"createListener": {"port": 1}}}}));
    let both = json!({"message": {"plain": {"_0": {}}, "streamEncrypted": {}}}).to_string();
    for other in [&part("verifyManualPairing"), &listener, &both, "", "[]"] {
        assert!(!is_answer(other), "{other}");
    }
    assert!(is_from_pairing(&part("setupManualPairing")));
    assert!(!is_from_pairing(&both) && !is_from_pairing(r#"{"message":{"streamEncrypted":{}}}"#));
}

#[tokio::test]
async fn other_devices_get_no_answer() {
    let (mut near, invitation, mut port, _) = near(|_| false).await;
    near.ends_in(Duration::from_secs(3));
    let phone = async {
        let port = *port.wait_for(|port| *port != 0).await.unwrap();
        let mut phone = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let _ = phone.write_all(b"RPPairing").await;
        assert!(!matches!(phone.read(&mut [0]).await, Ok(1)));
    };
    let began = std::time::Instant::now();
    let (near, far, ()) = tokio::join!(
        near.run(IPHONE, async |_| true, &STAY, &|event| assert_eq!(
            event,
            Event::Listening
        )),
        far::over(dial(&invitation).await, &invitation, &|_| {}),
        phone,
    );
    // It also ends by itself, whatever the agent does.
    assert!(near.is_err() && far.is_err());
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn the_time_is_over_even_when_nobody_came() {
    let (mut near, invitation, ..) = near(|_| true).await;
    near.ends_in(Duration::from_millis(100));
    let ended = near.run(IPHONE, async |_| true, &STAY, &|_| {}).await;
    let why = ended.err().unwrap().to_string();
    assert!(why.contains("the time is over"), "{why}");
    assert!(TcpStream::connect(invitation.address).await.is_err());
}

/// Whoever is on the way can show the certificate, but not prove its key.
#[tokio::test]
async fn the_secret_goes_only_to_the_right_computer() {
    let keys = [KeyPair::generate().unwrap(), KeyPair::generate().unwrap()];
    let of = |key| {
        let made = CertificateParams::new(vec!["ohand".into()]).unwrap();
        made.self_signed(key).unwrap().der().clone()
    };
    let right = of(&keys[0]);
    // Its own certificate, and the right one without the key.
    for (shown, key) in [(of(&keys[1]), &keys[1]), (right.clone(), &keys[1])] {
        let key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
        let key = CertifiedKey::new(vec![shown], any_supported_type(&key).unwrap());
        let config = ServerConfig::builder_with_provider(Arc::new(
            #[allow(deprecated)]
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(key)));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let invitation = Invitation::new(address, Sha256::digest(&right).into());
        let impostor = async {
            let (stream, _) = listener.accept().await.unwrap();
            let tls = TlsAcceptor::from(Arc::new(config));
            if let Ok(mut stream) = tls.accept(stream).await {
                assert!(receive::<ToNear>(&mut stream).await.is_err());
            }
        };
        let (far, ()) = tokio::join!(
            async { far::over(dial(&invitation).await, &invitation, &|_| {}).await },
            impostor
        );
        let why = far.err().unwrap().to_string();
        assert!(
            why.contains("not the computer that made this text"),
            "{why}"
        );
    }
}

#[test]
fn a_part_of_the_text_is_not_enough() {
    let whole = Invitation::new("100.64.0.1:7719".parse().unwrap(), [7; 32]).text();
    let read = |text: &str| text.parse::<Invitation>();
    assert_eq!(read(&format!(" {whole}\n")).ok().unwrap().text(), whole);
    let (start, secret) = whole.rsplit_once('/').unwrap();
    for bad in ["", start, &whole[..whole.len() - 1], &format!("{whole}/x")] {
        let why = read(bad).err().unwrap().to_string();
        assert!(!why.contains(secret), "{why}");
    }
}
