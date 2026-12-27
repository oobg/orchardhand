//! Test peer below IPhone. Only service discovery and byte transports are
//! substituted, with an empty media session for stream lifecycle tests.
//! Never install a Listener, Fronts, Watch or Feed in this peer.
use super::archive::{Archive, Item};
use super::*;
use idevice::tcp::adapter::Adapter;
use plist::{Uid, Value};
use std::sync::{Mutex as Lock, Weak};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::sync::broadcast;

pub(crate) const CALC: &str = "com.apple.calculator";
pub(crate) const SECRET: &str = "com.example.privateone";
pub(crate) const OTHER: &str = "com.example.privatetwo";
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Counts {
    pub connected: usize,
    pub attempts: usize,
    pub on: usize,
    pub off: usize,
    pub closing: usize,
    lost: usize,
    pub overlap: usize,
    pub closed: usize,
    pub started: usize,
    pub stopped: usize,
    pub fired: usize,
    pub sent: usize,
    pub lists: usize,
    pub locks: usize,
    pub asks: usize,
    pub stream: usize,
    pub input: usize,
    pub pictures: usize,
}
#[derive(Clone)]
enum Signal {
    Change(Vec<u8>),
    End,
}
struct State {
    counts: Counts,
    app: Option<&'static str>,
    locked: bool,
    refuse: bool,
    release: Option<oneshot::Receiver<()>>,
    tunnel: Option<DuplexStream>,
}
struct Peer {
    uuid: String,
    state: Lock<State>,
    signal: broadcast::Sender<Signal>,
    film: Film,
}
static PEERS: Lock<Vec<Weak<Peer>>> = Lock::new(Vec::new());

#[derive(Clone)]
pub(crate) struct Phone(Arc<Peer>);

impl Phone {
    pub fn new(app: Option<&'static str>) -> Self {
        let peer = Arc::new(Peer {
            uuid: uuid::Uuid::new_v4().to_string(),
            state: Lock::new(State {
                counts: Counts::default(),
                app,
                locked: false,
                refuse: false,
                release: None,
                tunnel: None,
            }),
            signal: broadcast::Sender::new(16),
            film: Film::default(),
        });
        let mut peers = PEERS.lock().unwrap();
        peers.retain(|p| p.strong_count() > 0);
        peers.push(Arc::downgrade(&peer));
        Self(peer)
    }
    pub fn counts(&self) -> Counts {
        self.0.state.lock().unwrap().counts
    }
    pub(super) fn count(&self, f: impl FnOnce(&mut Counts)) {
        f(&mut self.0.state.lock().unwrap().counts);
    }
    pub fn locked(&self) {
        self.0.state.lock().unwrap().locked = true;
    }
    pub fn refuse(&self) {
        self.0.state.lock().unwrap().refuse = true;
    }
    pub fn answer_home(&self) {
        self.0.state.lock().unwrap().app = None;
    }
    pub fn answer_private(&self) {
        self.0.state.lock().unwrap().app = Some(SECRET);
    }
    pub fn hold_off(&self) -> oneshot::Sender<()> {
        let (release, held) = oneshot::channel();
        self.0.state.lock().unwrap().release = Some(held);
        release
    }
    pub fn services(&self) -> usize {
        self.0.signal.receiver_count()
    }
    pub fn end(&self) {
        let _ = self.0.signal.send(Signal::End);
    }
    // A device action happens even if nobody has enabled monitoring.
    // Freeze the list unless the query-control test explicitly changes it.
    pub fn change(&self, pid: i64, app: &str, state: i64) {
        let about = Dictionary::from_iter([
            ("pid", Value::from(pid)),
            ("state", state.into()),
            ("displayID", app.into()),
        ]);
        let wrapped = Dictionary::from_iter([
            ("ObjectType", Value::from("passthrough")),
            ("Value", about.into()),
        ]);
        let message = dtx::call(70, "hostAppStateChanged:", wrapped, false);
        self.count(|c| c.fired += 1);
        let _ = self.0.signal.send(Signal::Change(message));
    }
}

impl Connect for Phone {
    type Device = IPhone;
    async fn connect(&mut self, _: Say<'_>) -> Result<IPhone, Fault> {
        self.count(|c| c.connected += 1);
        let (ours, theirs) = duplex(1 << 16);
        self.0.state.lock().unwrap().tunnel = Some(theirs);
        let adapter = Adapter::new(
            Box::new(ours),
            "fd00::1".parse().unwrap(),
            "fd00::2".parse().unwrap(),
        )
        .to_async_handle();
        let rsd = RsdHandshake {
            services: HashMap::new(),
            protocol_version: 0,
            properties: HashMap::new(),
            uuid: self.0.uuid.clone(),
        };
        Ok(IPhone::new(
            adapter,
            rsd,
            SYSTEM_SCREENS.map(String::from).to_vec(),
            tree::Turns::default(),
            self.0.film.clone(),
        ))
    }
    fn film(&self) -> Option<Film> {
        Some(self.0.film.clone())
    }
}

pub(super) fn find(rsd: &RsdHandshake) -> Option<Phone> {
    PEERS
        .lock()
        .unwrap()
        .iter()
        .filter_map(Weak::upgrade)
        .find(|p| p.uuid == rsd.uuid)
        .map(Phone)
}
pub(super) struct Endpoint {
    pub port: u16,
    pub peer: Option<Phone>,
}
pub(super) fn endpoint(rsd: &RsdHandshake) -> Option<Endpoint> {
    let peer = find(rsd);
    let port = if peer.is_some() {
        17231
    } else {
        rsd.services.get(listen::SERVICE)?.port
    };
    Some(Endpoint { port, peer })
}

pub(super) async fn open(
    adapter: &mut AdapterHandle,
    port: u16,
    peer: Option<Phone>,
) -> std::io::Result<Socket> {
    let Some(phone) = peer else {
        return Ok(Box::new(
            adapter.connect(port).await.map_err(std::io::Error::other)?,
        ));
    };
    phone.count(|c| c.attempts += 1);
    if phone.0.state.lock().unwrap().refuse {
        return Err(std::io::ErrorKind::ConnectionRefused.into());
    }
    let (ours, theirs) = duplex(1 << 16);
    tokio::spawn(async move {
        let _ = notifications(theirs, phone.clone()).await;
        phone.count(|c| c.closed += 1);
    });
    Ok(Box::new(ours))
}

async fn read(stream: &mut DuplexStream) -> std::io::Result<Dictionary> {
    let n = stream.read_u32().await? as usize;
    assert!(n < 1 << 16);
    let mut body = vec![0; n];
    stream.read_exact(&mut body).await?;
    Ok(plist::from_bytes(&body).unwrap())
}
async fn reply(stream: &mut DuplexStream, body: Dictionary) -> std::io::Result<()> {
    let mut data = vec![];
    plist::to_writer_xml(&mut data, &body).unwrap();
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(&data).await
}
async fn notifications(mut stream: DuplexStream, phone: Phone) -> std::io::Result<()> {
    let request = read(&mut stream).await?;
    assert_eq!(request["Request"].as_string(), Some("RSDCheckin"));
    for name in ["RSDCheckin", "StartService"] {
        reply(
            &mut stream,
            Dictionary::from_iter([("Request", Value::from(name))]),
        )
        .await?;
    }
    let mut inbox = dtx::Inbox::default();
    let mut changes = phone.0.signal.subscribe();
    let mut enabled = false;
    loop {
        tokio::select! {
            msg = inbox.next(&mut stream) => {
                let Some(msg) = msg? else { return Ok(()) };
                let method = Archive::open(&msg.body).unwrap();
                if method.root().and_then(Item::text) == Some("deviceSetAppMonitoringEnabled:") {
                    let flag = plist::from_bytes::<Value>(&msg.arguments[0]).unwrap();
                    enabled = format!("{flag:?}").contains("Boolean(true)");
                    if enabled {
                        phone.count(|c| {
                            c.overlap += usize::from(c.on != c.off + c.lost);
                            c.on += 1;
                        });
                    } else {
                        phone.count(|c| c.closing += 1);
                        let held = phone.0.state.lock().unwrap().release.take();
                        if let Some(held) = held {
                            let _ = held.await;
                        }
                        phone.count(|c| {
                            c.closing -= 1;
                            c.off += 1;
                        });
                    }
                }
                if msg.wants_reply { stream.write_all(&msg.acknowledgement()).await?; }
            }
            change = changes.recv() => match change {
                Ok(Signal::Change(data)) if enabled => {
                    stream.write_all(&data).await?;
                    phone.count(|c| c.sent += 1);
                }
                Ok(Signal::Change(_)) => {}
                _ => {
                    phone.count(|c| c.lost += usize::from(enabled));
                    return Ok(());
                }
            }
        }
    }
}

// The worker, IPhone and its notification services run as usual. No encoder,
// frame or media transport runs, including when the last viewer leaves.
pub(super) fn video(phone: Phone) -> LiveStream {
    let (stop, stopped) = oneshot::channel();
    phone.count(|c| c.started += 1);
    let task = tokio::spawn(async move {
        let _ = stopped.await;
        phone.count(|c| c.stopped += 1);
    });
    LiveStream {
        stop,
        reception: Arc::new(watch::Sender::new(Reception {
            packet: Instant::now(),
            video: None,
            dated: None,
        })),
        is_flickering: Arc::default(),
        changes: Arc::new(watch::Sender::new(Scene::default())),
        task,
    }
}

pub(super) fn lockdown(phone: Phone) -> LockdownClient {
    let (ours, mut peer) = duplex(1 << 16);
    tokio::spawn(async move {
        while let Ok(req) = read(&mut peer).await {
            assert_eq!(req["Request"].as_string(), Some("GetValue"));
            assert_eq!(req["Key"].as_string(), Some("PasswordProtected"));
            phone.count(|c| c.locks += 1);
            let locked = phone.0.state.lock().unwrap().locked;
            let answer = Dictionary::from_iter([
                ("Request", Value::from("GetValue")),
                ("Value", locked.into()),
            ]);
            if reply(&mut peer, answer).await.is_err() {
                break;
            }
        }
    });
    LockdownClient::new(idevice::Idevice::new(Box::new(ours), "test"))
}

fn archive(app: Option<&str>) -> Vec<u8> {
    let uid = |i: u64| Value::Uid(Uid::new(i));
    let mut objects = vec![
        "$null".into(),
        Value::Array(vec![]),
        "pid".into(),
        "name".into(),
        "bundleIdentifier".into(),
        "foregroundRunning".into(),
    ];
    let mut items = vec![];
    let mut add = |pid: i64, name: &str, id: &str| {
        let n = objects.len() as u64;
        items.push(uid(n));
        let fields = Dictionary::from_iter([
            ("NS.keys", Value::Array((2..6).map(uid).collect())),
            (
                "NS.objects",
                Value::Array((n + 1..n + 5).map(uid).collect()),
            ),
        ]);
        objects.extend([
            Value::from(fields),
            pid.into(),
            name.into(),
            id.into(),
            true.into(),
        ]);
    };
    add(1, "SpringBoard", "com.apple.springboard");
    if let Some(id) = app {
        add(3, "Example", id);
    }
    objects[1] = Dictionary::from_iter([("NS.objects", Value::Array(items))]).into();
    let top = Dictionary::from_iter([("root", uid(1))]);
    let value = Dictionary::from_iter([("$objects", Value::Array(objects)), ("$top", top.into())]);
    let mut data = vec![];
    Value::from(value).to_writer_binary(&mut data).unwrap();
    data
}

pub(super) fn processes(phone: Phone) -> Socket {
    let (ours, mut peer) = duplex(1 << 16);
    tokio::spawn(async move {
        let mut inbox = dtx::Inbox::default();
        let mut channel = false;
        while let Ok(Some(msg)) = inbox.next(&mut peer).await {
            if !msg.wants_reply {
                continue;
            }
            let body = if channel {
                phone.count(|c| c.lists += 1);
                archive(phone.0.state.lock().unwrap().app)
            } else {
                channel = true;
                vec![]
            };
            let response = dtx::tests::answer_with(&msg, &body);
            if peer.write_all(&response).await.is_err() {
                break;
            }
        }
    });
    Box::new(ours)
}
