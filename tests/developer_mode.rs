//! `ohand pair --show-developer-mode` with a pretend iPhone on a pretend cable. It
//! keeps every message, because this must ask for nothing else.

mod common;

use std::{
    io::Cursor,
    process::Output,
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{Folder, ohand, text};
use idevice::{provider::UsbmuxdProvider, usbmuxd::UsbmuxdAddr};
use orchardhand::developer_mode;
use plist::{Dictionary, Value};
use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;

const LOCKDOWN: u16 = 62078;
const AMFI: u16 = 5000;
const UDID: &str = "SECRET-UDID";

#[derive(Default)]
struct State {
    /// To the program that lists what is on the cable.
    cable: Vec<Dictionary>,
    lockdown: Vec<Dictionary>,
    amfi: Vec<Dictionary>,
    /// How often it still says that nobody trusts this computer.
    distrusts: usize,
    forgot: usize,
    refuses: Option<&'static str>,
}

#[derive(Clone)]
struct Cable {
    port: u16,
    state: Arc<Mutex<State>>,
    acceptor: TlsAcceptor,
    record: Vec<u8>,
}

fn dict(pairs: &[(&str, Value)]) -> Dictionary {
    let pairs = pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone()));
    pairs.collect()
}

fn xml(message: &Dictionary) -> Vec<u8> {
    let mut bytes = Vec::new();
    plist::to_writer_xml(&mut bytes, message).unwrap();
    bytes
}

impl Cable {
    async fn plug_in(state: State) -> Self {
        let made = rcgen::generate_simple_self_signed(["Device".to_owned()]).unwrap();
        let (cert, key) = (made.cert.pem(), made.signing_key.serialize_pem());
        // As in the server.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![made.cert.der().clone()],
                PrivateKeyDer::from_pem_slice(key.as_bytes()).unwrap(),
            )
            .unwrap();
        let (cert, key) = (
            Value::Data(cert.into_bytes()),
            Value::Data(key.into_bytes()),
        );
        let record = xml(&dict(&[
            ("DeviceCertificate", cert.clone()),
            ("HostCertificate", cert.clone()),
            ("HostPrivateKey", key.clone()),
            ("RootCertificate", cert),
            ("RootPrivateKey", key),
            ("SystemBUID", "SECRET-BUID".into()),
            ("HostID", "SECRET-HOST".into()),
            ("WiFiMACAddress", "SECRET-MAC".into()),
        ]));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cable = Self {
            port: listener.local_addr().unwrap().port(),
            state: Arc::new(Mutex::new(state)),
            acceptor: TlsAcceptor::from(Arc::new(config)),
            record,
        };
        let serving = cable.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let cable = serving.clone();
                // Ends with an error when the program leaves.
                tokio::spawn(async move { cable.serve(stream).await });
            }
        });
        cable
    }

    fn with<T>(&self, work: impl FnOnce(&mut State) -> T) -> T {
        work(&mut self.state.lock().unwrap())
    }

    async fn serve(self, mut stream: TcpStream) -> std::io::Result<()> {
        loop {
            let mut head = [0; 16];
            stream.read_exact(&mut head).await?;
            let size = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
            let mut body = vec![0; size - 16];
            stream.read_exact(&mut body).await?;
            let asked: Dictionary = plist::from_reader(Cursor::new(body)).unwrap();
            self.with(|state| state.cable.push(asked.clone()));
            let ok = dict(&[("MessageType", "Result".into()), ("Number", 0.into())]);
            let (answer, port) = match asked["MessageType"].as_string().unwrap() {
                "ListDevices" => {
                    let about = dict(&[
                        ("ConnectionType", "USB".into()),
                        ("SerialNumber", UDID.into()),
                    ]);
                    let device = dict(&[
                        ("DeviceID", 1.into()),
                        ("Properties", Value::Dictionary(about)),
                    ]);
                    let all = Value::Array(vec![Value::Dictionary(device)]);
                    (dict(&[("DeviceList", all)]), None)
                }
                "ReadPairRecord" => {
                    let is_unknown = self.with(|state| {
                        let is_unknown = state.distrusts > 0;
                        state.distrusts = state.distrusts.saturating_sub(1);
                        is_unknown
                    });
                    let record = Value::Data(self.record.clone());
                    let known = dict(&[("PairRecordData", record)]);
                    let unknown = dict(&[("Number", 2.into())]);
                    (if is_unknown { unknown } else { known }, None)
                }
                "Connect" => {
                    let port = asked["PortNumber"].as_unsigned_integer().unwrap();
                    (ok, Some(u16::try_from(port).unwrap().swap_bytes()))
                }
                other => panic!("{other} is not expected"),
            };
            let body = xml(&answer);
            for number in [body.len() as u32 + 16, 1, 8, 0] {
                stream.write_all(&number.to_le_bytes()).await?;
            }
            stream.write_all(&body).await?;
            match port {
                None => {}
                Some(LOCKDOWN) => return self.lockdown(stream).await,
                Some(AMFI) => return self.amfi(stream).await,
                Some(port) => panic!("port {port} is not expected"),
            }
        }
    }

    async fn lockdown(&self, mut stream: TcpStream) -> std::io::Result<()> {
        loop {
            let asked = receive(&mut stream).await?;
            let is_session = asked["Request"].as_string() == Some("StartSession");
            let answer = self.answer(asked);
            let is_refused = answer.contains_key("Error");
            send(&mut stream, &answer).await?;
            if is_session && !is_refused {
                break;
            }
        }
        let mut stream = self.acceptor.accept(stream).await?;
        loop {
            let answer = self.answer(receive(&mut stream).await?);
            send(&mut stream, &answer).await?;
        }
    }

    fn answer(&self, asked: Dictionary) -> Dictionary {
        let request = asked["Request"].as_string().unwrap().to_owned();
        self.with(|state| {
            state.lockdown.push(asked);
            match request.as_str() {
                "GetValue" => dict(&[("Value", "27.2.1".into())]),
                "StartSession" if state.forgot > 0 => {
                    state.forgot -= 1;
                    dict(&[("Error", "InvalidHostID".into())])
                }
                "StartSession" => {
                    dict(&[("EnableSessionSSL", true.into()), ("SessionID", "1".into())])
                }
                "StartService" => match state.refuses {
                    Some(why) => dict(&[("Error", why.into())]),
                    None => dict(&[("Port", AMFI.into())]),
                },
                other => panic!("{other} is not expected"),
            }
        })
    }

    async fn amfi(&self, mut stream: TcpStream) -> std::io::Result<()> {
        loop {
            let asked = receive(&mut stream).await?;
            self.with(|state| state.amfi.push(asked));
            send(&mut stream, &dict(&[("success", true.into())])).await?;
        }
    }

    /// The kinds of requests, each once.
    fn requests(&self) -> Vec<String> {
        let mut all = self.with(|state| {
            let cable = state.cable.iter().map(|m| (m, "MessageType"));
            let lockdown = state.lockdown.iter().map(|m| (m, "Request"));
            let name = |(m, key): (&Dictionary, &str)| m[key].as_string().unwrap().to_owned();
            cable.chain(lockdown).map(name).collect::<Vec<_>>()
        });
        all.sort();
        all.dedup();
        all
    }

    async fn run(&self, folder: &Folder) -> Output {
        let mut command = ohand(folder);
        command
            .env("USBMUXD_SOCKET_ADDRESS", format!("127.0.0.1:{}", self.port))
            .args(["pair", "--show-developer-mode"]);
        let output = tokio::task::spawn_blocking(move || command.output().unwrap());
        tokio::time::timeout(Duration::from_secs(30), output)
            .await
            .expect("the command hangs")
            .unwrap()
    }
}

async fn receive(stream: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Dictionary> {
    let mut body = vec![0; stream.read_u32().await? as usize];
    stream.read_exact(&mut body).await?;
    Ok(plist::from_reader(Cursor::new(body)).unwrap())
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), answer: &Dictionary) -> std::io::Result<()> {
    let body = xml(answer);
    stream.write_u32(body.len() as u32).await?;
    stream.write_all(&body).await?;
    stream.flush().await
}

#[tokio::test(flavor = "multi_thread")]
async fn sends_only_the_request_to_show_the_entry() {
    let (cable, folder) = (Cable::plug_in(State::default()).await, Folder::new());
    let before = std::fs::read_dir(&folder.0).unwrap().count();
    let out = cable.run(&folder).await;
    let said = text(&out.stdout) + &text(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("Nothing was turned on."), "{said}");
    assert!(!said.contains("SECRET"), "{said}");

    // 0 shows the entry, 1 turns Developer Mode on and 2 confirms that.
    let wanted = vec![dict(&[("action", 0.into())])];
    assert_eq!(cable.with(|state| state.amfi.clone()), wanted);
    // Nothing that sets a value, pairs or saves something.
    assert_eq!(
        cable.requests(),
        [
            "Connect",
            "GetValue",
            "ListDevices",
            "ReadPairRecord",
            "StartService",
            "StartSession"
        ]
    );
    let services = cable.with(|state| {
        let all = state.lockdown.iter().filter_map(|m| m.get("Service"));
        all.cloned().collect::<Vec<_>>()
    });
    assert_eq!(services, [Value::from("com.apple.amfi.lockdown")]);
    // No file either.
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn waits_until_the_owner_trusts_this_computer() {
    let state = State {
        distrusts: 1,
        forgot: 1,
        ..State::default()
    };
    let (cable, folder) = (Cable::plug_in(state).await, Folder::new());
    let out = cable.run(&folder).await;
    let said = text(&out.stdout);
    assert!(out.status.success(), "{said}{}", text(&out.stderr));
    assert_eq!(said.matches("choose Trust").count(), 1, "{said}");
    assert_eq!(cable.with(|state| state.amfi.len()), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_nothing_without_trust() {
    let state = State {
        distrusts: usize::MAX,
        ..State::default()
    };
    let cable = Cable::plug_in(state).await;
    let iphone = UsbmuxdProvider {
        addr: UsbmuxdAddr::TcpSocket(([127, 0, 0, 1], cable.port).into()),
        tag: 0,
        udid: UDID.into(),
        device_id: 1,
        label: "test".into(),
    };
    let done = developer_mode::show(&iphone, Duration::ZERO, &|_| {}).await;
    let error = done.unwrap_err().to_string();
    assert!(error.contains("does not trust this computer"), "{error}");
    assert!(error.contains("unplug the cable"), "{error}");
    assert_eq!(cable.requests(), ["ReadPairRecord"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_the_iphone_was_not_asked() {
    let state = State {
        refuses: Some("DeviceLocked"),
        ..State::default()
    };
    let (cable, folder) = (Cable::plug_in(state).await, Folder::new());
    let out = cable.run(&folder).await;
    assert_eq!(out.status.code(), Some(1));
    let said = text(&out.stderr);
    assert!(said.contains("the iPhone is locked"), "{said}");
    assert!(cable.with(|state| state.amfi.is_empty()));

    // Without the option nothing changes for `ohand pair`.
    for args in [
        &["pair"][..],
        &["pair", "a.plist", "--show-developer-mode"],
        &["pair", "--cable", "--show-developer-mode"],
    ] {
        let out = common::run(&folder, args).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}
