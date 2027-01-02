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
    pub stop_eof: usize,
    pub late_rejected: usize,
    pub unanswered: usize,
    pub suppressed: usize,
    pub display_missing: usize,
    pub display_errors: usize,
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
// SWITCH itself has no answer. Only interfere with the SIGN immediately
// after OFF. A late device-wide effect is a separate hypothetical control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopFault {
    LateReply,
    LostReply,
    LateSwitch,
}

struct StopGate {
    fault: StopFault,
    asked: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

struct State {
    counts: Counts,
    app: Option<&'static str>,
    locked: bool,
    refuse: bool,
    list_delay: Duration,
    sign_delay: Duration,
    dropped_lists: std::collections::VecDeque<Duration>,
    release: Option<oneshot::Receiver<()>>,
    stop_gate: Option<StopGate>,
    display_gate: Option<oneshot::Receiver<()>>,
    tunnel: Option<DuplexStream>,
}
struct Peer {
    uuid: String,
    state: Lock<State>,
    signal: broadcast::Sender<Signal>,
    // Only LateSwitch can silence an already enabled successor.
    silenced: AtomicBool,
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
                list_delay: Duration::ZERO,
                sign_delay: Duration::ZERO,
                dropped_lists: Default::default(),
                release: None,
                stop_gate: None,
                display_gate: None,
                tunnel: None,
            }),
            signal: broadcast::Sender::new(16),
            silenced: AtomicBool::new(false),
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
    pub fn delay_lists(&self, delay: Duration) {
        self.0.state.lock().unwrap().list_delay = delay;
    }
    /// The next sign of life comes this late, and all news with it.
    pub fn delay_sign(&self, delay: Duration) {
        self.0.state.lock().unwrap().sign_delay = delay;
    }
    pub fn touched(&self) {
        let what = Dictionary::from_iter([("ObjectType", Value::from("passthrough"))]);
        let message = dtx::call(70, "hostInspectorMonitoredEventTypeChanged:", what, false);
        let _ = self.0.signal.send(Signal::Change(message));
    }
    pub fn drop_lists_after(&self, delays: impl IntoIterator<Item = Duration>) {
        self.0.state.lock().unwrap().dropped_lists.extend(delays);
    }
    pub fn disconnect(&self) {
        self.0.state.lock().unwrap().tunnel.take();
    }
    pub fn answer_calculator(&self) {
        self.0.state.lock().unwrap().app = Some(CALC);
    }
    pub fn answer_private(&self) {
        self.0.state.lock().unwrap().app = Some(SECRET);
    }
    pub fn hold_off(&self) -> oneshot::Sender<()> {
        let (release, held) = oneshot::channel();
        self.0.state.lock().unwrap().release = Some(held);
        release
    }
    pub fn stop_fault(&self, fault: StopFault) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (asked, seen) = oneshot::channel();
        let (resume, release) = oneshot::channel();
        let mut state = self.0.state.lock().unwrap();
        assert!(state.stop_gate.is_none());
        state.stop_gate = Some(StopGate {
            fault,
            asked,
            release,
        });
        (seen, resume)
    }
    pub fn hold_missing_display(&self) -> oneshot::Sender<()> {
        let (resume, held) = oneshot::channel();
        self.0.state.lock().unwrap().display_gate = Some(held);
        resume
    }
    pub(super) async fn missing_display(&self) -> bool {
        let gate = self.0.state.lock().unwrap().display_gate.take();
        let Some(held) = gate else { return false };
        self.count(|c| c.display_missing += 1);
        let _ = held.await;
        true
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
    let mut after_off = None;
    loop {
        tokio::select! {
            msg = inbox.next(&mut stream) => {
                let Some(msg) = msg? else { return Ok(()) };
                let method = Archive::open(&msg.body).unwrap();
                if method.root().and_then(Item::text) == Some("deviceSetAppMonitoringEnabled:") {
                    let flag = plist::from_bytes::<Value>(&msg.arguments[0]).unwrap();
                    enabled = format!("{flag:?}").contains("Boolean(true)");
                    if enabled {
                        phone.0.silenced.store(false, Ordering::SeqCst);
                        phone.count(|c| {
                            c.overlap += usize::from(c.on != c.off + c.lost);
                            c.on += 1;
                        });
                    } else {
                        after_off = phone.0.state.lock().unwrap().stop_gate.take();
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
                if msg.wants_reply {
                    let ack = msg.acknowledgement();
                    let late = std::mem::take(&mut phone.0.state.lock().unwrap().sign_delay);
                    if !late.is_zero() {
                        sleep(late).await;
                    }
                    if let Some(gate) = after_off.take() {
                        assert_eq!(method.root().and_then(Item::text), Some(listen::SIGN));
                        drop(changes);
                        return stop_reply(stream, &phone, gate, &ack).await;
                    }
                    stream.write_all(&ack).await?;
                }
            }
            change = changes.recv() => match change {
                Ok(Signal::Change(data)) if enabled => {
                    if phone.0.silenced.load(Ordering::SeqCst) {
                        phone.count(|c| c.suppressed += 1);
                        continue;
                    }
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

async fn stop_reply(
    mut stream: DuplexStream,
    phone: &Phone,
    gate: StopGate,
    ack: &[u8],
) -> std::io::Result<()> {
    let _ = gate.asked.send(());
    // Keep the socket open without replying. The actual listener must reach
    // its own timeout and close first, even in the lost-response case.
    assert_eq!(stream.read(&mut [0; 1]).await?, 0);
    phone.count(|c| c.stop_eof += 1);
    if gate.fault == StopFault::LostReply {
        phone.count(|c| c.unanswered += 1);
        return Ok(());
    }
    // The test releases only once the next listener has a baseline.
    let _ = gate.release.await;
    if gate.fault == StopFault::LateSwitch {
        phone.0.silenced.store(true, Ordering::SeqCst);
    }
    assert!(stream.write_all(ack).await.is_err());
    phone.count(|c| c.late_rejected += 1);
    Ok(())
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
        frames: watch::channel(None).1,
        reception: Arc::new(watch::Sender::new(Reception {
            skip: Some(crate::control::VideoSkip::NoPackets),
            video_packet: Instant::now(),
            marked: None,
            launch_frame_start: None,
            video: None,
            dated: None,
        })),
        is_flickering: Arc::default(),
        keys: Arc::default(),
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
                let (app, delay, drop_after) = {
                    let mut state = phone.0.state.lock().unwrap();
                    (state.app, state.list_delay, state.dropped_lists.pop_front())
                };
                if let Some(after) = drop_after {
                    tokio::time::sleep(after).await;
                    break;
                }
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                archive(app)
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

#[tokio::test(start_paused = true)]
async fn device27_video_reason_survives_the_server_and_cli_wrappers() {
    let mut phone = crate::serve::desk::measured(
        Phone::new(Some(CALC)),
        Default::default(),
        Default::default(),
        Default::default(),
    );
    let device = phone.connect(&|_| {}).await.unwrap();
    assert_eq!(device.video_skip(), crate::control::VideoSkip::NoPackets);
}

#[tokio::test(start_paused = true)]
async fn each_release_checks_the_connection_without_listing_apps() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    let before = phone.counts();
    device.confirm_release().await.unwrap();
    phone.locked();
    device.confirm_release().await.unwrap();
    let after = phone.counts();
    assert_eq!(after.locks, before.locks + 2);
    assert_eq!(after.lists, before.lists);
}

#[tokio::test(start_paused = true)]
async fn direction_reuses_the_service_but_never_the_answer() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    let (ours, mut peer) = duplex(1 << 16);
    *device.orientation.lock().await = Some(SpringBoardServicesClient::new(idevice::Idevice::new(
        Box::new(ours),
        "test",
    )));
    for (value, expected) in [(1u64, Orientation::Portrait), (2, Orientation::UpsideDown)] {
        let (go, ready) = oneshot::channel();
        let question = tokio::spawn(device.ask_orientation(ready));
        assert!(
            timeout(Duration::from_millis(5), peer.read_u8())
                .await
                .is_err()
        );
        go.send(()).unwrap();
        let request = read(&mut peer).await.unwrap();
        assert_eq!(
            request["command"].as_string(),
            Some("getInterfaceOrientation")
        );
        reply(
            &mut peer,
            Dictionary::from_iter([("interfaceOrientation", Value::from(value))]),
        )
        .await
        .unwrap();
        assert_eq!(question.await.unwrap(), Some(expected));
    }
    device.release().await;
}

#[tokio::test(start_paused = true)]
async fn protected_exits_follow_the_request_across_listener_start_and_reuse() {
    for active in [false, true] {
        let mut phone = Phone::new(Some(CALC));
        let mut device = phone.connect(&|_| {}).await.unwrap();
        if !active {
            device.protect_apps(&[SECRET.to_uppercase()]);
        }
        device.resume_screen_events();
        let mut heard = device.fronts().unwrap();
        heard.wait_for(Option::is_some).await.unwrap();
        if active {
            device.protect_apps(&[SECRET.to_uppercase()]);
        }
        let before = device.front_revision().unwrap();
        phone.change(5, OTHER, 2);
        phone.change(6, SECRET, 1);
        phone.change(7, "com.apple.WebKit.Networking", 2);
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(phone.counts().sent, 3);
        let now = device.front_revision().unwrap();
        assert_eq!(now.last_interruption, before.app_changes + 1);
        assert_eq!(now.app_changes, now.last_interruption);
        assert!(now.screen.is_none());
        device.release().await;
    }
}

#[tokio::test(start_paused = true)]
async fn foreground_callers_share_dispatch_but_not_a_previous_sample() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    let first = device.ask_front();
    let second = device.ask_front();
    let (one, two) = tokio::join!(first, second);
    assert_eq!(one, Ok(Front::App(CALC.into())));
    assert_eq!(two, one);
    assert_eq!((phone.counts().lists, phone.counts().locks), (1, 1));
    phone.locked();
    assert_eq!(device.ask_front().await, Ok(Front::Locked));
    assert_eq!(phone.counts().lists, 2);
}

#[tokio::test(start_paused = true)]
async fn unclear_heartbeats_allow_a_slow_direct_answer_but_not_a_switch() {
    for target in [
        Front::Home,
        Front::App(CALC.into()),
        Front::Locked,
        Front::App(SECRET.into()),
    ] {
        let mut phone = Phone::new(Some(CALC));
        let mut device = phone.connect(&|_| {}).await.unwrap();
        device.protect_apps(&[SECRET.into()]);
        device.resume_screen_events();
        let mut heard = device.fronts().unwrap();
        heard.wait_for(Option::is_some).await.unwrap();
        phone.change(4, OTHER, 8);
        heard
            .wait_for(|h| {
                h.as_ref()
                    .is_some_and(|h| matches!(h.front, Front::Unclear(_)))
            })
            .await
            .unwrap();
        phone.delay_lists(Duration::from_millis(600));
        if target == Front::Home {
            phone.answer_home();
        }
        let began = Instant::now();
        let answer = device.ask_front();
        let interrupt = async {
            tokio::time::sleep(Duration::from_millis(350)).await;
            match &target {
                Front::Locked => phone.locked(),
                Front::App(id) if id == SECRET => phone.change(5, SECRET, 8),
                _ => (),
            }
        };
        let (result, ()) = tokio::join!(answer, interrupt);
        if matches!(&target, Front::App(id) if id == SECRET) || target == Front::Locked {
            assert_eq!(result, Err(Fault::ForegroundChanged));
        } else {
            assert_eq!(result, Ok(target));
        }
        assert!(began.elapsed() < Duration::from_secs(1));
        assert_eq!(phone.counts().input, 0);
        device.release().await;
    }
}

#[tokio::test(start_paused = true)]
async fn interrupted_shared_foreground_discards_both_waiters() {
    for delay in [30, 1030] {
        for case in ["protected", "locked", "touch", "unclear"] {
            let mut phone = Phone::new(Some(CALC));
            let mut device = phone.connect(&|_| {}).await.unwrap();
            device.protect_apps(&[SECRET.into()]);
            device.resume_screen_events();
            device
                .fronts()
                .unwrap()
                .wait_for(Option::is_some)
                .await
                .unwrap();
            let log = device.front.listener.as_ref().unwrap().log.clone();
            phone.delay_lists(Duration::from_millis(delay));
            let count = phone.counts().lists;
            let first = device.ask_front();
            let second = device.ask_front();
            let interrupt = async {
                tokio::time::sleep(Duration::from_millis(2)).await;
                assert_eq!(phone.counts().lists, count + 1);
                match case {
                    "protected" => log.app_state(Front::App(SECRET.into()), true, false),
                    "locked" => log.record(&Front::Locked),
                    "touch" => log.interrupted(crate::control::Interruption::Touch),
                    _ => log.record(&Front::Unclear("moving".into())),
                }
            };
            let began = Instant::now();
            let (one, two, ()) = tokio::join!(first, second, interrupt);
            assert_eq!(one, Err(Fault::ForegroundChanged), "{case}");
            assert_eq!(two, one);
            assert_eq!(device.recent_front(began), None);
            assert!(device.front.last_list.lock().unwrap().is_none());
            device.release().await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn interrupted_shared_foreground_checks_a_late_consumer_in_either_order() {
    for reverse in [false, true] {
        let mut phone = Phone::new(Some(CALC));
        let mut device = phone.connect(&|_| {}).await.unwrap();
        device.resume_screen_events();
        device
            .fronts()
            .unwrap()
            .wait_for(Option::is_some)
            .await
            .unwrap();
        let first = device.ask_front();
        let second = device.ask_front();
        let (early, late) = if reverse {
            (second, first)
        } else {
            (first, second)
        };
        assert_eq!(early.await, Ok(Front::App(CALC.into())));
        device.front.listener.as_ref().unwrap().log.changed(true);
        assert!(late.await.is_err());
        device.release().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_recent_answer_is_bound_to_the_live_listener_and_input_boundary() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    device.resume_screen_events();
    device
        .fronts()
        .unwrap()
        .wait_for(Option::is_some)
        .await
        .unwrap();
    let began = Instant::now();
    let app = Front::App(CALC.into());
    assert_eq!(device.ask_front().await, Ok(app.clone()));
    let calls = phone.counts().lists;
    for _ in 0..4 {
        assert_eq!(device.recent_front(began), Some(app.clone()));
    }
    assert_eq!(phone.counts().lists, calls);
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert_eq!(device.recent_front(Instant::now()), None);
    device.front.listener.as_ref().unwrap().log.changed(false);
    assert_eq!(device.recent_front(began), None);
    assert_eq!(device.ask_front().await, Ok(app));
    phone.locked();
    assert_eq!(device.ask_lock().await, Ok(true));
    assert_eq!(device.recent_front(began), None);
    device.release().await;
}

#[tokio::test(start_paused = true)]
async fn home_preflight_checks_the_lock_without_a_process_list() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    assert_eq!(device.ask_lock().await, Ok(false));
    phone.locked();
    assert_eq!(device.ask_lock().await, Ok(true));
    let calls = phone.counts();
    assert_eq!((calls.locks, calls.lists, calls.stream), (2, 0, 0));
}

#[tokio::test(start_paused = true)]
async fn text_only_monitor_checks_the_lock_without_relisting_or_opening_video() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    // The peer advertises no tree service. The monitor is independent.
    assert!(device.read_tree(true).await.is_err());
    let mut rx = device.fronts().unwrap();
    rx.wait_for(Option::is_some).await.unwrap();
    let before = phone.counts();
    assert_eq!(before.lists, 1);
    for _ in 0..4 {
        assert_eq!(device.confirm_front().await, Ok(Front::App(CALC.into())));
    }
    let after = phone.counts();
    assert_eq!((after.stream, after.lists, after.on), (0, 1, 1));
    assert!(after.locks >= before.locks + 4);
    phone.locked();
    assert_eq!(device.confirm_front().await, Ok(Front::Locked));
    assert!(device.front_revision().unwrap().screen.is_none());
    device.release().await;
    assert!(rx.has_changed().is_err());
    assert_eq!(phone.counts().off, 1);
    assert!(phone.film().unwrap().idle_offered());
}

// Use the real connection's listener gate and timer, without a server or
// wall-clock sleeps. Both services run on this one paused Tokio runtime.
#[tokio::test(start_paused = true)]
async fn off_timeout_keeps_the_gate_until_one_second() {
    for mode in [StopFault::LateReply, StopFault::LostReply] {
        let mut phone = Phone::new(Some(CALC));
        let device = phone.connect(&|_| {}).await.unwrap();
        let film = phone.film().unwrap();
        let (old, mut first) = film.app_events().unwrap();
        let bounded = Duration::from_secs(5);
        timeout(bounded, first.wait_for(Option::is_some))
            .await
            .unwrap()
            .unwrap();
        let (asked, release) = phone.stop_fault(mode);
        drop(old);
        timeout(bounded, asked).await.unwrap().unwrap();
        assert!(first.has_changed().is_err());
        // Cancel a queued replacement. It must not send a stray ON/OFF
        // after its successor acquires the gate.
        let (cancelled, mut never) = film.app_events().unwrap();
        tokio::task::yield_now().await;
        drop(cancelled);
        assert!(
            timeout(Duration::from_millis(100), never.changed())
                .await
                .unwrap()
                .is_err()
        );
        let (next, mut fresh) = film.app_events().unwrap();
        // Let the replacement task contend for the lock before advancing.
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(999)).await;
        tokio::task::yield_now().await;
        let c = phone.counts();
        assert_eq!((c.attempts, c.on, c.off, c.stop_eof), (1, 1, 1, 0));
        assert!(fresh.borrow().is_none());
        tokio::time::advance(Duration::from_millis(2)).await;
        timeout(Duration::from_millis(50), fresh.wait_for(Option::is_some))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(phone.counts().on, 2);
        if mode == StopFault::LateReply {
            release.send(()).unwrap();
        }
        timeout(bounded, async {
            while phone.counts().closed != 1 {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        let c = phone.counts();
        assert_eq!(c.stop_eof, 1);
        assert_eq!(c.late_rejected, usize::from(mode == StopFault::LateReply));
        assert_eq!(c.unanswered, usize::from(mode == StopFault::LostReply));
        film.end_events().await;
        assert!(fresh.has_changed().is_err());
        drop(next);
        timeout(bounded, async {
            while phone.counts().closed != 2 {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        let c = phone.counts();
        assert_eq!(
            (c.attempts, c.on, c.off, c.overlap, phone.services()),
            (2, 2, 2, 0, 0)
        );
        drop(device);
    }
}

#[tokio::test]
async fn missing_display_returns_the_actual_open_error_and_reoffers_idle() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    assert!(device.rsd.services.is_empty());
    let film = phone.film().unwrap();
    let resume = phone.hold_missing_display();
    let release = async {
        while film.fronts().is_none_or(|f| f.borrow().is_none()) {
            sleep(Duration::from_millis(5)).await;
        }
        assert!(!film.idle_offered());
        resume.send(()).unwrap();
    };
    let (result, ()) = timeout(Duration::from_secs(8), async {
        tokio::join!(device.show(), release)
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(Fault::Failed(_))));
    assert_eq!(phone.counts().display_errors, 1);
    assert!(device.front.listener.is_none() && device.stream.is_none());
    assert!(film.fronts().is_none() && film.idle_offered());
    let c = phone.counts();
    assert_eq!(
        (c.display_missing, c.started, c.stopped, c.on, c.off),
        (1, 0, 0, 1, 1)
    );
    let (_lease, mut idle) = film.app_events().unwrap();
    timeout(Duration::from_secs(5), idle.wait_for(Option::is_some))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(phone.counts().on, 2);
    film.end_events().await;
    assert!(idle.has_changed().is_err());
    timeout(Duration::from_secs(5), async {
        while phone.counts().closed != 2 {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let c = phone.counts();
    assert_eq!(
        (
            c.off,
            c.overlap,
            c.asks,
            c.input,
            c.pictures,
            phone.services()
        ),
        (2, 0, 0, 0, 0, 0)
    );
}

#[tokio::test(start_paused = true)]
async fn invalidated_before_dispatch_sends_no_process_or_lock_request() {
    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    let stale = device.ask_front();
    device.front.invalidate();
    assert_eq!(stale.await, Err(Fault::ForegroundChanged));
    // Also invalidate after coalescing while a preceding question owns
    // the service. The queued request must never reach either transport.
    let slot = device.front.questions.end().await;
    let waiting = device.ask_front();
    let invalidate = async {
        tokio::time::sleep(Duration::from_millis(2)).await;
        device.front.invalidate();
        drop(slot);
    };
    let (answer, ()) = tokio::join!(waiting, invalidate);
    assert_eq!(answer, Err(Fault::ForegroundChanged));
    assert_eq!((phone.counts().lists, phone.counts().locks), (0, 0));
    assert_eq!(device.ask_front().await, Ok(Front::App(CALC.into())));
    assert_eq!((phone.counts().lists, phone.counts().locks), (1, 1));
}
