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
    io::{AsyncReadExt, AsyncWriteExt, duplex},
    net::{TcpListener, TcpStream},
    sync::{Notify, mpsc, watch},
    time::{Instant, sleep, timeout},
};
use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};

use super::{
    Event,
    far::{self, Told, Tried},
    link::{
        Invitation, LIFE, PHONES, SAID, ToFar, ToNear, VERSION, binding, client, is_answer,
        is_from_pairing, number, promise, receive, send, server,
    },
    near::{Near, Why, is_private},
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

/// Its part of the number, which it knows then.
async fn agree(stream: &mut TlsStream<TcpStream>) -> u8 {
    let promised = hear(stream).await;
    let ours = [5; 32];
    send(stream, &ToNear::Random { random: ours })
        .await
        .unwrap();
    let theirs = hear(stream).await["Reveal"]["random"].take();
    let theirs = serde_json::from_value(theirs).unwrap();
    assert_eq!(promised, json!({"Promise": {"hash": promise(&theirs)}}));
    number(&binding(stream.get_ref().1).unwrap(), &theirs, &ours)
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
    near: std::result::Result<Option<Tried>, Why>,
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
            async {
                Ok(near
                    .run(IPHONE, allows, &STAY, &tell, &|| {})
                    .await?
                    .tried()
                    .await)
            },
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
    // The entry is that of the pairing, under the name for agents.
    let record = |key: &str| {
        ended
            .entry
            .iter()
            .find(|(k, _)| k == key)
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(record("name"), super::AGENT_NAME);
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
        leave.notify_one();
        assert_eq!(other.read(&mut [0]).await.unwrap_or(0), 0);
        let mut phone = FakeIPhone::choose_computer(port).await;
        let code = shown.recv().await.unwrap();
        assert!(phone.type_code(&code).await);
    };
    let all = async {
        tokio::join!(
            near.run(IPHONE, async |_| true, &leave, &tell, &|| {}),
            async { far::over(dial(&invitation).await, &invitation, &|_| {}).await },
            phones,
        )
    };
    let (near, far, ()) = timeout(Duration::from_secs(20), all).await.unwrap();
    assert!(near.is_ok() && far.is_ok());
}

/// Whoever types the code has asked for it.
#[tokio::test]
async fn an_iphone_with_a_code_stays() {
    let (near, invitation, mut port, _) = near(|_| true).await;
    let leave = Notify::new();
    let (codes, mut shown) = mpsc::unbounded_channel();
    let tell = |event| {
        if let Event::Code(code) = event {
            let _ = codes.send(code);
        }
    };
    let phone = async {
        // Nobody is there yet, so this is for nobody.
        leave.notify_one();
        let port = *port.wait_for(|port| *port != 0).await.unwrap();
        let mut phone = FakeIPhone::choose_computer(port).await;
        let code = shown.recv().await.unwrap();
        leave.notify_one();
        sleep(Duration::from_millis(500)).await;
        assert!(phone.type_code(&code).await);
    };
    let all = async {
        tokio::join!(
            near.run(IPHONE, async |_| true, &leave, &tell, &|| {}),
            async { far::over(dial(&invitation).await, &invitation, &|_| {}).await },
            phone,
        )
    };
    let (near, far, ()) = timeout(Duration::from_secs(20), all).await.unwrap();
    assert!(near.is_ok() && far.is_ok());
}

/// Nobody can be sure then, so the owner has to look.
#[tokio::test]
async fn after_a_code_nobody_says_that_nothing_was_paired() {
    enum End {
        Near,
        Far,
        Time,
    }
    for end in [End::Near, End::Far, End::Time] {
        let (mut near, invitation, mut port, _) = near(|_| true).await;
        if let End::Time = end {
            // The agent's side takes no new iPhone in the last 5 seconds.
            near.ends_in(Duration::from_secs(12));
        }
        let shown = Notify::new();
        let tell = |event| {
            if let Event::Code(_) = event {
                shown.notify_one();
            }
        };
        // It stays until the end, while its owner types.
        let mut phone = Box::pin(async {
            let port = *port.wait_for(|port| *port != 0).await.unwrap();
            let _phone = FakeIPhone::choose_computer(port).await;
            std::future::pending::<()>().await;
        });
        let mut near = Box::pin(near.run(IPHONE, async |_| true, &STAY, &tell, &|| {}));
        let stream = dial(&invitation).await;
        let mut far = Box::pin(far::over(stream, &invitation, &|_| {}));
        let all = async {
            tokio::select! {
                _ = &mut near => panic!("the helper ended"),
                _ = &mut far => panic!("the agent ended"),
                () = &mut phone => {}
                () = shown.notified() => {}
            }
            // So that both have heard of it.
            let both = async { tokio::join!(&mut near, &mut far) };
            let _ = timeout(Duration::from_millis(500), both).await;
            match end {
                End::Near => {
                    drop(near);
                    vec![far.await.err().unwrap().to_string()]
                }
                End::Far => {
                    drop(far);
                    assert_eq!(near.await.err(), Some(Why::Other));
                    Vec::new()
                }
                End::Time => {
                    let (near, far) = tokio::join!(near, far);
                    assert_eq!(near.err(), Some(Why::TimeOver));
                    vec![far.err().unwrap().to_string()]
                }
            }
        };
        for why in timeout(Duration::from_secs(40), all).await.unwrap() {
            assert!(
                why.contains("look for orchardhand agent in its list"),
                "{why}"
            );
            assert!(!why.contains("Nothing was paired"), "{why}");
        }
    }
}

/// The agent's side with a computer that says these things, each after a while. How it
/// ended, and how long that took.
async fn hears(said: Vec<(Duration, Value)>) -> (String, Duration) {
    let (config, certificate) = server().unwrap();
    let invitation = Invitation::new("100.64.0.1:7718".parse().unwrap(), certificate);
    let (ours, theirs) = duplex(1 << 20);
    let computer = async {
        let mut stream = TlsAcceptor::from(config).accept(theirs).await.unwrap();
        for (after, said) in said {
            sleep(after).await;
            send(&mut stream, &said).await.unwrap();
        }
        // It hears all of it, and never hangs up first.
        while receive::<ToNear>(&mut stream).await.is_ok() {}
    };
    let began = Instant::now();
    let far = async {
        let ended = far::over(ours, &invitation, &|_| {}).await;
        (ended.err().unwrap().to_string(), began.elapsed())
    };
    tokio::join!(far, computer).0
}

/// The part of the number of the computer near the iPhone.
fn its_part(promised: [u8; 32], revealed: [u8; 32]) -> [Value; 2] {
    let hash = promise(&promised);
    [
        json!({"Promise": {"hash": hash}}),
        json!({"Reveal": {"random": revealed}}),
    ]
}

#[tokio::test(start_paused = true)]
async fn the_number_belongs_to_what_was_promised() {
    let said = its_part([1; 32], [2; 32]).map(|said| (Duration::ZERO, said));
    let (why, _) = hears(said.into()).await;
    assert!(why.contains("Do not use this text again"), "{why}");
}

#[test]
fn the_number_comes_from_the_connection_and_from_both_sides() {
    let all = |number: &dyn Fn([u8; 32]) -> u8| {
        let all: Vec<_> = (0..=255).map(|n| number([n; 32])).collect();
        assert!(all.iter().all(|n| (10..100).contains(n)));
        all.into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
    };
    let same = [0; 32];
    assert!(all(&|other| number(&other, &same, &same)) > 60);
    assert!(all(&|other| number(&same, &other, &same)) > 60);
    assert!(all(&|other| number(&same, &same, &other)) > 60);
}

#[test]
fn no_digits_get_into_a_log() {
    let told = [Told::Number(42), Told::Event(Event::Code("123456".into()))];
    assert_eq!(format!("{told:?}"), "[Number(..), Code(..)]");
}

#[tokio::test(start_paused = true)]
async fn the_agent_does_not_wait_longer_than_a_pairing_can_take() {
    let allowed = json!({"Allowed": {"seconds": u64::MAX, "iphone": IPHONE}});
    let [promised, revealed] = its_part([1; 32], [1; 32]);
    let all = [promised, revealed, allowed, json!("Listening")];
    for heard in 0..=all.len() {
        // Slowly, because it is one limit for all of them.
        let said = all[..heard].iter().cloned();
        let slowly = said.map(|said| (Duration::from_secs(140), said)).collect();
        let (why, took) = hears(slowly).await;
        let expected = match heard {
            // Between the promise and the number.
            1 => "Do not use this text again",
            4 => "no iPhone paired in time",
            _ => "did not go on in time",
        };
        assert!(why.contains(expected), "{why}");
        assert!(took >= LIFE && took < LIFE + GOODBYES, "{took:?}");
    }
}

/// The end is said to a computer that may not answer.
const GOODBYES: Duration = Duration::from_secs(15);

#[tokio::test(start_paused = true)]
async fn only_so_many_iphones_can_be_there_at_once() {
    let came = |phone: usize| json!({"Came": {"phone": phone, "device": phone}});
    let gone = |phone: usize| json!({"Gone": {"phone": phone}});
    let [promised, revealed] = its_part([1; 32], [1; 32]);
    for (many, is_fine) in [(PHONES, true), (PHONES + 1, false)] {
        let now = Duration::ZERO;
        let mut said = vec![
            (now, promised.clone()),
            (now, revealed.clone()),
            (now, json!({"Allowed": {"seconds": 60, "iphone": IPHONE}})),
            (now, json!("Listening")),
        ];
        // They do not count once they left.
        for phone in 0..PHONES {
            said.extend([(now, came(phone)), (now, gone(phone))]);
        }
        // Once all of those were looked at, one more comes and goes. Right after that nobody
        // is looked at, so all of the next ones are there at once.
        said.extend([(Duration::from_secs(20), came(99)), (now, gone(99))]);
        said.push((Duration::from_millis(100), came(100)));
        said.extend((1..many).map(|n| (now, came(100 + n))));
        let (why, took) = hears(said).await;
        assert_eq!(took >= Duration::from_secs(60), is_fine, "{why} {took:?}");
        assert_eq!(why.contains("ended it"), !is_fine, "{why}");
    }
}

#[test]
fn only_a_private_address_can_be_an_iphone_on_the_wifi() {
    for (ip, is_near) in [
        ("192.168.0.7", true),
        ("10.1.2.3", true),
        ("172.20.10.2", true),
        ("169.254.8.9", true),
        ("172.32.0.1", false),
        ("100.64.0.1", false),
        ("203.0.113.7", false),
        ("8.8.8.8", false),
        ("127.0.0.1", false),
        ("fe80::1", false),
    ] {
        assert_eq!(is_private(ip.parse().unwrap()), is_near, "{ip}");
    }
}

/// Otherwise the text could send the agent to any address.
#[tokio::test]
async fn the_iphone_is_only_looked_for_in_the_tailnet() {
    for elsewhere in ["127.0.0.1", "192.168.0.9", "8.8.8.8", "fd7a:115c:a1e0::9"] {
        let (near, invitation, port, _) = near(|_| true).await;
        let (near, far) = tokio::join!(
            near.run(
                elsewhere.parse().unwrap(),
                async |_| true,
                &STAY,
                &|_| {},
                &|| {}
            ),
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
        near.run(IPHONE, async |_| false, &STAY, &|_| {}, &|| {}),
        far::over(dial(&invitation).await, &invitation, &|_| {}),
    );
    assert_eq!(near.err(), Some(Why::Refused));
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
        let number = agree(&mut agent).await;
        assert_eq!(asks.recv().await, Some(number));
        let mut again = stranger(&invitation, VERSION, &invitation.secret).await;
        let twice = json!({"No": "UsedTwice"});
        assert_eq!(hear(&mut again).await, twice);
        assert_eq!(hear(&mut agent).await, twice);
    };
    let (ended, ()) = tokio::join!(near.run(IPHONE, owner, &STAY, &|_| {}, &|| {}), others);
    assert_eq!(ended.err(), Some(Why::UsedTwice));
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
            agree(&mut agent).await;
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
        let (ended, ()) = tokio::join!(near.run(IPHONE, async |_| true, &STAY, &tell, &|| {}), bad);
        assert!(ended.is_err());
        let expected = then.map(|_| Event::Listening);
        assert_eq!(heard.into_inner(), Vec::from_iter(expected));
    }
}

/// The computer near the iPhone goes by what it passed on itself.
#[tokio::test]
async fn knows_by_itself_whether_an_iphone_got_an_answer() {
    let id = "9f0c1f2e-5a56-4d1c-8f0b-6f1f6a3f4a11";
    let tag = BASE64_STANDARD.encode([1; 6]);
    let answer = json!({"message": {"plain": {"_0": {
        "response": {"_1": {"handshake": {"_0": {}}}}}}}});
    let answer = json!({"Said": {"phone": 1, "message": answer.to_string()}});
    let many = |event: &str| vec![json!({ "Event": event }); 201];
    let nobody = json!({"Failed": "Nobody"});
    // Other devices may come and go as often as they like.
    let visits = ["Came", "NotStarted", "Ended"].map(many).concat();
    let cases = [
        (vec![json!({"Failed": "Nobody"})], Why::Nobody, false),
        (vec![answer, json!({"Failed": "Nobody"})], Why::Nobody, true),
        (many("WrongCode"), Why::Other, false),
        ([visits, vec![nobody]].concat(), Why::Nobody, false),
    ];
    for (says, why, is_answered) in cases {
        let (near, invitation, mut port, _) = near(|_| true).await;
        let answered = std::cell::Cell::new(false);
        let agent = async {
            let mut agent = stranger(&invitation, VERSION, &invitation.secret).await;
            agree(&mut agent).await;
            hear(&mut agent).await;
            let announce = json!({"Announce": {"identifier": id, "tag": tag}});
            send(&mut agent, &announce).await.unwrap();
            assert_eq!(hear(&mut agent).await, json!("Listening"));
            let port = *port.wait_for(|port| *port != 0).await.unwrap();
            let mut phone = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            phone.write_all(b"RPPairing").await.unwrap();
            hear(&mut agent).await;
            for said in &says {
                // It may have ended already.
                let _ = send(&mut agent, said).await;
            }
            while hear(&mut agent).await != Value::Null {}
        };
        let answers = || answered.set(true);
        let wrong = std::cell::Cell::new(0);
        let tell = |event| wrong.set(wrong.get() + usize::from(event == Event::WrongCode));
        let near = near.run(IPHONE, async |_| true, &STAY, &tell, &answers);
        let (ended, ()) = tokio::join!(near, agent);
        assert_eq!(ended.err(), Some(why));
        assert_eq!(answered.get(), is_answered);
        assert_eq!(wrong.get(), if why == Why::Other { 200 } else { 0 });
    }
}

/// Otherwise it would keep the place of another one.
#[tokio::test]
async fn an_iphone_that_was_let_go_is_closed_soon() {
    let (near, invitation, mut port, _) = near(|_| true).await;
    let agent = async {
        let mut agent = stranger(&invitation, VERSION, &invitation.secret).await;
        agree(&mut agent).await;
        hear(&mut agent).await;
        let id = "9f0c1f2e-5a56-4d1c-8f0b-6f1f6a3f4a11";
        let tag = BASE64_STANDARD.encode([1; 6]);
        let announce = json!({"Announce": {"identifier": id, "tag": tag}});
        send(&mut agent, &announce).await.unwrap();
        hear(&mut agent).await;
        let port = *port.wait_for(|port| *port != 0).await.unwrap();
        // More than have a place at once, and none of them hangs up.
        let mut phones = Vec::new();
        for phone in 1..=3 {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream.write_all(b"RPPairing").await.unwrap();
            phones.push(stream);
            let came = json!({"Came": {"phone": phone, "device": 0}});
            assert_eq!(hear(&mut agent).await, came);
            let gone = json!({"Gone": {"phone": phone}});
            send(&mut agent, &gone).await.unwrap();
            sleep(Duration::from_millis(1500)).await;
        }
        send(&mut agent, &json!({"Failed": "Nobody"}))
            .await
            .unwrap();
    };
    let near = near.run(IPHONE, async |_| true, &STAY, &|_| {}, &|| {});
    let (ended, ()) = tokio::join!(near, agent);
    assert_eq!(ended.err(), Some(Why::Nobody));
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
        near.run(
            IPHONE,
            async |_| true,
            &STAY,
            &|event| assert_eq!(event, Event::Listening),
            &|| {}
        ),
        far::over(dial(&invitation).await, &invitation, &|_| {}),
        phone,
    );
    // It also ends by itself, whatever the agent does.
    assert!(near.is_err() && far.is_err());
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn the_time_is_over_even_when_nobody_came() {
    // Another test may get the port right after. That does not happen every time.
    for _ in 0..5 {
        let (mut near, invitation, ..) = near(|_| true).await;
        near.ends_in(Duration::from_millis(100));
        let ended = near
            .run(IPHONE, async |_| true, &STAY, &|_| {}, &|| {})
            .await;
        assert_eq!(ended.err(), Some(Why::TimeOver));
        if TcpStream::connect(invitation.address).await.is_err() {
            return;
        }
    }
    panic!("somebody can still connect");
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
