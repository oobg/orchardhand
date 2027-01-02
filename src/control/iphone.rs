//! A real iPhone, reached over Tailscale through the developer services of iOS 27.
//!
//! Two connections are nested here. The tunnel is one TCP connection over
//! Tailscale, and every service is a small TCP connection inside it. A service
//! gives up after about 13 seconds without an answer, while the tunnel can go
//! quiet for a minute and come back. So a failed service is opened again inside
//! the same tunnel, and only a closed tunnel counts as a lost connection.

mod archive;
mod dtx;
mod focus;
mod listen;
mod motion;
mod processes;
mod quiet;
#[cfg(test)]
pub(crate) mod synthetic;
mod video;

use std::{
    borrow::Cow,
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::PathBuf,
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures_util::TryStreamExt;
use idevice::{
    IdeviceError, ReadWrite, RsdService,
    core_device::{
        AppServiceClient, CoreDeviceError, CoreDeviceServiceClient, ImageFormat,
        PasteboardServiceClient, ScreenCaptureServiceClient,
        hid::{
            ButtonState, IndigoHidClient, KeyboardUsage, MainKeyboardError, MainKeyboardService,
            TOUCHSCREEN_STATE_CONTACT, TOUCHSCREEN_STATE_RELEASE, TouchscreenContact,
            UniversalHidServiceClient,
        },
    },
    lockdown::LockdownClient,
    rsd::RsdHandshake,
    springboardservices::{InterfaceOrientation, SpringBoardServicesClient},
    tcp::handle::AdapterHandle,
};
use plist::{Dictionary, Value};
use tokio::{
    sync::{Mutex, oneshot, watch},
    time::{Instant, sleep, timeout},
};
use zeroize::Zeroizing;

use front::FrontState;
pub(super) use listen::IN_FRONT;
pub(crate) use listen::Listener;
use listen::{EmojiUpdate, KeyboardOrder, Shown};
use motion::Motion;
use processes::Processes;
use quiet::Quiet;
#[cfg(test)]
pub(crate) use video::Reel;
#[cfg(not(test))]
use video::Reel;

use super::{
    App, Asking, Asks, AtHome, Button, Changes, Connect, Device, Fault, Fingers, Front, Fronts,
    Input, Launch, Listing, Naming, Power, Powering, Reading, Say, Scene, Services, Touch,
    TreeReading, Turning,
    pace::{OneByOne, Pace},
    tree::{Orientation, RawTree, Unread},
    watching::Film,
};
use crate::{
    media,
    native::{self, Native, REMOTE_PAIRING_PORT},
    native_page::Apps,
    phone::Point,
    proxy::LocalProxy,
};

mod tree;

type Socket = Box<dyn ReadWrite>;
/// How long a reading waits to hear which way the screen is turned.
const TURNED: Duration = Duration::from_secs(2);

/// Only iOS itself can put something here.
const SYSTEM_EXTENSIONS: &str = "/System/Library/ExtensionKit/Extensions/";
const CONNECT: Duration = Duration::from_secs(30);
const CONSUMER_PAGE: u64 = 0x0C;
const CLIPBOARD: &str = "general";
const HOME_SCREEN: &str = "SpringBoard";
/// Seen on a phone as in front whatever the owner was looking at.
const SYSTEM_SCREENS: [&str; 3] = ["AccessibilityUIServer", "InputUI", EMOJI_KEYBOARD];
const WIDGETS: &str = "com.apple.chrono.WidgetRenderer";
/// Part of the emoji keyboard, seen as in front while that is on screen.
const EMOJI_KEYBOARD: &str = "StickerPickerService";
const STICKER_PICKER: &str = "com.apple.StickerKit.StickerPickerService";
/// iOS needs a moment to notice a keyboard that was just plugged in.
const KEYBOARD_READY: Duration = Duration::from_millis(300);
/// Without video for this long, the stream that input depends on may have ended.
const STREAM_TIMEOUT: Duration = Duration::from_secs(10);

/// Connects to one paired iPhone over Tailscale and never any other way.
pub struct Tailscale {
    host: IpAddr,
    port: u16,
    pairing_file: PathBuf,
    proxy: Option<LocalProxy>,
    system_screens: Vec<String>,
    latest: Latest,
    turns: tree::Turns,
    film: Film,
}

/// The newest connection, for [`Connect::services`].
type Latest = Arc<std::sync::Mutex<Option<(AdapterHandle, RsdHandshake)>>>;

impl Tailscale {
    /// `pairing_file` is made once over the cable with `ohand pair`.
    pub fn new(host: IpAddr, pairing_file: PathBuf) -> Self {
        Self {
            host,
            port: REMOTE_PAIRING_PORT,
            pairing_file,
            proxy: None,
            system_screens: SYSTEM_SCREENS.map(String::from).to_vec(),
            latest: Latest::default(),
            turns: tree::Turns::default(),
            film: Film::default(),
        }
    }

    /// Where its video goes.
    pub fn film(mut self, film: Film) -> Self {
        self.film = film;
        self
    }

    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// For Tailscale in userspace mode, which adds no network interface and only
    /// offers this proxy. Whether the proxy is Tailscale's cannot be checked.
    pub fn proxy(mut self, proxy: LocalProxy) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// More processes that this iPhone always reports as in front. While an
    /// unnamed one is there, the app in front stays unclear and nothing is sent.
    pub fn system_screens(mut self, names: Vec<String>) -> Self {
        self.system_screens.extend(names);
        self
    }

    async fn open(&mut self, say: Say<'_>) -> Result<IPhone, Fault> {
        // The proxy itself refuses every address that is not Tailscale's.
        if self.proxy.is_none() {
            only_tailscale(self.host, route_to(self.host, self.port))?;
        }
        let connecting = Native::over_network(self.host, self.port, &self.pairing_file, self.proxy);
        let mut native = match timeout(CONNECT, connecting).await {
            Ok(Ok(native)) => native,
            Ok(Err(e)) => return Err(Fault::Failed(e.to_string())),
            Err(_) => return Err(Fault::Failed("the iPhone did not answer".into())),
        };
        native
            .prepare_and_say(say)
            .await
            .map_err(|e| Fault::Failed(e.to_string()))?;
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((native.adapter.clone(), native.rsd.clone()));
        // The old connection is closed before anybody reads over this one, and with it
        // whatever still ran there.
        if self.turns.are_stuck() {
            self.turns = tree::Turns::default();
        }
        Ok(IPhone::new(
            native.adapter,
            native.rsd,
            self.system_screens.clone(),
            self.turns.clone(),
            self.film.clone(),
        ))
    }
}

impl Connect for Tailscale {
    type Device = IPhone;

    async fn connect(&mut self, say: Say<'_>) -> Result<IPhone, Fault> {
        self.open(say).await
    }

    fn services(&self) -> Option<Services> {
        let latest = self.latest.clone();
        Some(Arc::new(move |service| {
            let latest = latest.lock().unwrap_or_else(PoisonError::into_inner);
            let latest = latest.clone();
            Box::pin(async move {
                let (mut adapter, rsd) = latest
                    .ok_or_else(|| crate::phone::Error::Connect("there is no connection".into()))?;
                native::stream(&mut adapter, &rsd, service).await
            })
        }))
    }

    fn film(&self) -> Option<Film> {
        Some(self.film.clone())
    }
}

/// Tailscale hands out addresses from 100.64.0.0/10. Carriers use that range
/// too, so this computer has to have an address from it on the way there.
fn only_tailscale(host: IpAddr, ours: Option<IpAddr>) -> Result<(), Fault> {
    let first = u32::from(Ipv4Addr::new(100, 64, 0, 0));
    let in_range = |ip: IpAddr| match ip {
        IpAddr::V4(ip) => u32::from(ip) >> 22 == first >> 22,
        IpAddr::V6(_) => false,
    };
    if !in_range(host) {
        return Err(Fault::Failed(
            "give the iPhone's Tailscale IPv4 address, which starts with 100".into(),
        ));
    }
    if !ours.is_some_and(in_range) {
        return Err(Fault::Failed("Tailscale is not running here".into()));
    }
    Ok(())
}

/// The address this computer would use. Connecting a UDP socket sends nothing.
fn route_to(host: IpAddr, port: u16) -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((host, port)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct Bench {
    pub delay: Duration,
    pub ax: usize,
    pub turns: Arc<std::sync::atomic::AtomicUsize>,
    pub confirms: usize,
    pub scene: Option<watch::Sender<Scene>>,
}

pub struct IPhone {
    #[cfg(test)]
    pub(super) bench: Option<Box<Bench>>,
    adapter: AdapterHandle,
    rsd: RsdHandshake,
    system_screens: Vec<String>,
    front: FrontState,
    /// Asks for the battery, apart from what inputs depend on.
    power: Arc<Mutex<Option<LockdownClient>>>,
    /// A release must not queue behind a process list or a battery reading.
    release_check: Option<LockdownClient>,
    /// Apart from the rest, because reading the list of apps is not cut off.
    apps: Arc<Mutex<Option<AppServiceClient<Socket>>>>,
    turns: tree::Turns,
    accessibility: tree::Service,
    // Reuse the SpringBoard connection, never a previous reply. iOS
    // does not reliably notify us of a half turn.
    orientation: Arc<Mutex<Option<SpringBoardServicesClient>>>,
    // Services stay open between calls. Each is taken out while in use, so one
    // that was interrupted halfway is never used again.
    images: Option<ScreenCaptureServiceClient<Socket>>,
    touches: Option<UniversalHidServiceClient<Socket>>,
    buttons: Option<IndigoHidClient<Socket>>,
    keyboard: Option<Keyboard>,
    stream: Option<LiveStream>,
    keep_out: Arc<[String]>,
    idle: Option<Arc<super::watching::Start>>,
    // A dropped wait may still be switching monitoring off on this connection.
    monitoring: Arc<Mutex<()>>,
    emoji: Arc<EmojiKeyboard>,
    film: Film,
    quiet: watch::Sender<Quiet>,
}

/// A keyboard that iOS believes is plugged in. Keys sent without one ignore the
/// selected language: on a phone, Korean came out as English letters.
struct Keyboard {
    client: UniversalHidServiceClient<Socket>,
    service: MainKeyboardService,
    /// What was connected right after this keyboard, which the library does not
    /// tell apart.
    listed: Vec<u64>,
    /// Overwritten when they are dropped, because they may be a password.
    held: Zeroizing<Vec<u8>>,
}

/// The app service without the library's parsing, which drops unknown fields.
struct RawAppService(CoreDeviceServiceClient<Socket>);

impl RsdService for RawAppService {
    fn rsd_service_name() -> Cow<'static, str> {
        AppServiceClient::<Socket>::rsd_service_name()
    }

    async fn from_stream(stream: Socket) -> Result<Self, IdeviceError> {
        CoreDeviceServiceClient::new(stream).await.map(Self)
    }
}

/// What the phone says about running processes, for checking on a real phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessReport {
    /// Field names of the Instruments process list, which [`Device::front`] uses.
    /// The values may be private.
    pub fields: Vec<String>,
    /// Field names of the other process list iOS offers, from its app service.
    pub app_service_fields: Vec<String>,
    /// Processes reported as in front.
    pub in_front: Vec<String>,
}

impl IPhone {
    fn read_ax(
        &mut self,
        quick: bool,
        stamp: Option<Arc<std::sync::OnceLock<Instant>>>,
    ) -> TreeReading {
        // Text-only commands need app and layout invalidations too. Never
        // open video for them or compete with a pending passive app wait.
        self.listen_for_screen();
        #[cfg(test)]
        if let Some(b) = &mut self.bench {
            b.ax += 1;
            let (send, ready) = oneshot::channel();
            let turn = self.ask_orientation(ready);
            return Box::pin(async move {
                let _ = send.send(());
                let orientation = turn.await;
                if let Some(stamp) = stamp {
                    let _ = stamp.set(Instant::now());
                }
                Ok(RawTree {
                    orientation,
                    app_name: Some("Calculator".into()),
                    has_ended: true,
                    size: Some((420., 912.)),
                    elements: vec![super::tree::RawElement {
                        name: Some("42".into()),
                        traits: Some(1),
                        ..Default::default()
                    }],
                    ..Default::default()
                })
            });
        }
        match self.rsd.services.get(tree::SERVICE) {
            Some(service) => {
                let reading =
                    self.accessibility
                        .read(&self.adapter, service.port, &self.turns, quick);
                // AX starts immediately, but the caller can be getting the
                // keyboard ready before polling the returned future. Open the
                // orientation service during that wait. The question itself
                // still has to follow preparation.
                let (ready, prepared) = oneshot::channel();
                let mut turning = tokio::task::JoinSet::new();
                let turn = self.ask_orientation(prepared);
                turning.spawn(async move {
                    let answer = turn.await;
                    if let Some(stamp) = stamp {
                        let _ = stamp.set(Instant::now());
                    }
                    answer
                });
                Box::pin(async move {
                    let _ = ready.send(());
                    let (tree, turned) = tokio::join!(reading, turning.join_next());
                    let orientation = turned.and_then(Result::ok).flatten();
                    tree.map(|tree| RawTree {
                        orientation,
                        ..tree
                    })
                })
            }
            // Seen with Developer Mode off.
            None => Box::pin(async { Err(Unread::ServiceMissing) }),
        }
    }

    fn new(
        adapter: AdapterHandle,
        rsd: RsdHandshake,
        system_screens: Vec<String>,
        turns: tree::Turns,
        film: Film,
    ) -> Self {
        let questions = Questions {
            adapter: adapter.clone(),
            rsd: rsd.clone(),
            system_screens: system_screens.clone(),
            processes: None,
            settings: None,
            emoji: Arc::default(),
            last_list: Arc::default(),
        };
        let mut phone = Self {
            #[cfg(test)]
            bench: None,
            film,
            quiet: watch::Sender::new(Quiet::new(Instant::now())),
            emoji: questions.emoji.clone(),
            adapter,
            rsd,
            system_screens,
            front: FrontState::new(questions),
            power: Arc::default(),
            release_check: None,
            turns,
            accessibility: tree::Service::default(),
            orientation: Arc::default(),
            apps: Arc::default(),
            images: None,
            touches: None,
            buttons: None,
            keyboard: None,
            stream: None,
            keep_out: Arc::default(),
            idle: None,
            monitoring: Arc::default(),
        };
        phone.offer_events();
        phone
    }

    // The connection owns this capability. Keeping Film alive cannot keep it open.
    fn offer_events(&mut self) {
        #[cfg(test)]
        let Some(service) = synthetic::endpoint(&self.rsd) else {
            return;
        };
        #[cfg(not(test))]
        let Some(service) = self.rsd.services.get(listen::SERVICE) else {
            return;
        };
        let port = service.port;
        let (adapter, rsd) = (self.adapter.clone(), self.rsd.clone());
        let (questions, screens) = (self.front.questions.clone(), self.system_screens.clone());
        let monitoring = self.monitoring.clone();
        let start: Arc<super::watching::Start> = Arc::new(move || {
            if questions.is_resting() {
                return None;
            }
            let mut opener = adapter.clone();
            #[cfg(test)]
            let open = {
                let peer = service.peer.clone();
                async move { synthetic::open(&mut opener, port, peer).await }
            };
            #[cfg(not(test))]
            let open = async move { opener.connect(port).await.map_err(std::io::Error::other) };
            Some(Listener::begin(
                open,
                Sidelines {
                    questions: questions.clone(),
                    adapter: adapter.clone(),
                    rsd: rsd.clone(),
                    system_screens: screens.clone(),
                    settings: Mutex::default(),
                    emoji: Arc::default(),
                    last_list: Arc::default(),
                },
                true,
                monitoring.clone(),
                Arc::default(),
            ))
        });
        self.film.offer(&start);
        self.idle = Some(start);
    }

    async fn end_events(&mut self) {
        self.idle = None;
        self.film.end_events().await;
    }

    /// Start to hear about the app in front, unless that is under way already.
    fn listen(&mut self) {
        // It needs the list of processes first. Until it runs, every input asks.
        if self.front.listener.as_ref().is_some_and(Listener::is_live)
            || self.front.questions.is_resting()
        {
            return;
        }
        #[cfg(test)]
        let Some(service) = synthetic::endpoint(&self.rsd) else {
            return;
        };
        #[cfg(not(test))]
        let Some(service) = self.rsd.services.get(listen::SERVICE) else {
            return;
        };
        let (mut opener, port) = (self.adapter.clone(), service.port);
        #[cfg(test)]
        let open = {
            let peer = service.peer.clone();
            async move { synthetic::open(&mut opener, port, peer).await }
        };
        #[cfg(not(test))]
        let open = async move { opener.connect(port).await.map_err(std::io::Error::other) };
        let pending = self.accessibility.wait_for_open();
        // A question issued without this listener cannot cover its events.
        // Keep completed list timing for the listener's startup backoff.
        self.front.new_generation();
        self.front.listener = Some(Listener::begin(
            async move {
                pending.await?;
                open.await
            },
            Sidelines {
                questions: self.front.questions.clone(),
                adapter: self.adapter.clone(),
                rsd: self.rsd.clone(),
                system_screens: self.system_screens.clone(),
                settings: Mutex::default(),
                emoji: self.emoji.clone(),
                last_list: self.front.last_list.clone(),
            },
            false,
            self.monitoring.clone(),
            self.keep_out.clone(),
        ));
        self.film
            .hears(self.front.listener.as_ref().and_then(Listener::heard));
    }

    /// For one look over a connection that the caller made.
    pub(crate) fn over(native: Native) -> Self {
        let system_screens = SYSTEM_SCREENS.map(String::from).to_vec();
        Self::new(
            native.adapter,
            native.rsd,
            system_screens,
            tree::Turns::default(),
            Film::default(),
        )
    }

    async fn connect<S: RsdService + Send + 'static>(&mut self) -> Result<S, IdeviceError> {
        media::open_service(&mut self.adapter, &self.rsd).await
    }

    /// Show the field names and the processes in front, and nothing else.
    pub async fn describe_processes(&mut self) -> Result<ProcessReport, Fault> {
        let list = self
            .front
            .questions
            .ask(|q| Box::pin(q.process_list::<false>()))
            .await?;
        let other = match self.try_app_service_list().await {
            Ok(other) => other,
            Err(e) => return Err(fault(&self.adapter, e).await),
        };
        Ok(ProcessReport {
            fields: field_names(&list),
            app_service_fields: field_names(&other),
            in_front: processes_in_front(&list)
                .unwrap_or_default()
                .into_iter()
                .filter(|p| !p.is_page)
                .map(|p| p.name)
                .collect(),
        })
    }

    async fn try_app_service_list(&mut self) -> Result<Vec<Dictionary>, IdeviceError> {
        let mut client: RawAppService = self.connect().await?;
        let reply = client
            .0
            .invoke("com.apple.coredevice.feature.listprocesses", None)
            .await?;
        Ok(reply
            .into_dictionary()
            .and_then(|mut d| d.remove("processTokens"))
            .and_then(Value::into_array)
            .unwrap_or_default()
            .into_iter()
            .filter_map(Value::into_dictionary)
            .collect())
    }

    async fn try_arm(&mut self, input: Input) -> Result<(), IdeviceError> {
        match input {
            Input::Touch => {
                // Being asked and answering shows that this service still works.
                if let Some(mut client) = self.touches.take()
                    && client.list_connected_services().await.is_ok()
                {
                    self.touches = Some(client);
                }
                if self.touches.is_none() {
                    self.touches = Some(self.connect().await?);
                }
            }
            Input::Buttons => self.buttons = Some(self.connect().await?),
            Input::Keys => {
                // Being asked and still listed shows that the keyboard works.
                if let Some(k) = &mut self.keyboard
                    && k.held.is_empty()
                    && let Ok(now) = k.client.list_connected_services().await
                    && k.listed
                        .iter()
                        .all(|s| now.iter().any(|n| n.service_id == *s))
                {
                    return Ok(());
                }
                self.unplug().await;
                let mut client: UniversalHidServiceClient<Socket> = self.connect().await?;
                let service = client
                    .create_main_keyboard()
                    .await
                    .map_err(keyboard_error)?;
                let listed = client.list_connected_services().await?;
                self.keyboard = Some(Keyboard {
                    client,
                    service,
                    listed: listed.iter().map(|s| s.service_id).collect(),
                    held: Zeroizing::default(),
                });
                sleep(KEYBOARD_READY).await;
            }
        }
        Ok(())
    }

    async fn try_touch(&mut self, touch: Touch) -> Result<(), IdeviceError> {
        let (state, at) = match touch {
            Touch::Down(at) | Touch::Move(at) => (TOUCHSCREEN_STATE_CONTACT, at),
            Touch::Up(at) => (TOUCHSCREEN_STATE_RELEASE, at),
            Touch::Several(fingers) => return self.try_fingers(fingers).await,
        };
        let (x, y) = to_hid(at);
        let mut client = match self.touches.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        client.send_touchscreen(state, x, y, None).await?;
        self.touches = Some(client);
        Ok(())
    }

    async fn try_fingers(&mut self, fingers: Fingers) -> Result<(), IdeviceError> {
        let contacts: Vec<_> = (0..)
            .zip(fingers.at())
            .map(|(identity, at)| {
                let (x, y) = to_hid(*at);
                TouchscreenContact {
                    identity,
                    touching: fingers.are_down,
                    x,
                    y,
                }
            })
            .collect();
        let mut client = match self.touches.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        client.send_multitouch(&contacts, None).await?;
        self.touches = Some(client);
        Ok(())
    }

    async fn try_button(&mut self, button: Button, down: bool) -> Result<(), IdeviceError> {
        // From the consumer page of the USB HID usage tables.
        let usage = match button {
            Button::Lock => 0x30,
            Button::Home => 0x40,
            Button::VolumeUp => 0xE9,
            Button::VolumeDown => 0xEA,
        };
        let state = if down {
            ButtonState::Down
        } else {
            ButtonState::Up
        };
        let mut client: IndigoHidClient<Socket> = match self.buttons.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        client.send_button(CONSUMER_PAGE, usage, state).await?;
        self.buttons = Some(client);
        Ok(())
    }

    async fn try_key(&mut self, usage: u8, down: bool) -> Result<(), IdeviceError> {
        let Some(k) = self.keyboard.as_mut() else {
            return Err(IdeviceError::UnexpectedResponse("no keyboard".into()));
        };
        k.held.retain(|held| *held != usage);
        if down {
            k.held.push(usage);
        }
        self.report_keys().await
    }

    async fn report_keys(&mut self) -> Result<(), IdeviceError> {
        let Some(k) = self.keyboard.as_mut() else {
            return Err(IdeviceError::UnexpectedResponse("no keyboard".into()));
        };
        // Every report names all keys that are down, so letting go also works
        // for a key whose own report was cut off.
        let held: Vec<KeyboardUsage> = k
            .held
            .iter()
            .map(|&usage| KeyboardUsage::new(usage.into()))
            .collect::<Result<_, _>>()
            .map_err(keyboard_error)?;
        k.client
            .set_main_keyboard_usages(&mut k.service, held)
            .await
            .map_err(keyboard_error)
    }

    /// iOS hides its own keyboard until this one is gone. If removing it fails,
    /// closing the connection has to do, and this is false.
    async fn unplug(&mut self) -> bool {
        let Some(mut k) = self.keyboard.take() else {
            return true;
        };
        let removing = k.client.remove_main_keyboard(&mut k.service);
        matches!(timeout(Duration::from_secs(3), removing).await, Ok(Ok(_)))
    }

    async fn try_capture(&mut self) -> Result<Vec<u8>, IdeviceError> {
        let mut client: ScreenCaptureServiceClient<Socket> = match self.images.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        let image = client.take_screenshot(None, ImageFormat::Png).await?;
        self.images = Some(client);
        Ok(image)
    }

    async fn try_launch(&mut self, app: &Launch) -> Result<(), IdeviceError> {
        // A new service, so that a stale one cannot leave the result in doubt.
        if let Ok(mut old) = self.apps.try_lock() {
            *old = None;
        }
        if let Some(link) = &app.link {
            return self.connect::<Apps>().await?.open(&app.app, link).await;
        }
        let mut client: AppServiceClient<Socket> = self.connect().await?;
        let arguments: Vec<&str> = app.arguments.iter().map(String::as_str).collect();
        let environment = app
            .environment
            .iter()
            .map(|(k, v)| (k.clone(), Value::from(v.as_str())))
            .collect();
        client
            .launch_application(
                app.app.as_str(),
                &arguments,
                app.restarts(),
                false,
                Some(environment),
                None,
                None,
            )
            .await?;
        // Unless a list of apps is still arriving over another one.
        if let Ok(mut apps) = self.apps.try_lock() {
            *apps = Some(client);
        }
        Ok(())
    }
}

/// Asking changes nothing, so a service that went stale is replaced once.
macro_rules! retried {
    ($ask:path, $adapter:expr, $rsd:expr, $service:expr) => {{
        let mut opener = $adapter.clone();
        let reused = $service.is_some();
        let mut answer = $ask(&mut opener, $rsd, $service).await;
        if answer.is_err() && reused {
            answer = $ask(&mut opener, $rsd, $service).await;
        }
        match answer {
            Ok(answer) => Ok(answer),
            Err(e) => Err(fault($adapter, e).await),
        }
    }};
}

mod front;

/// The services that say what is in front. They are apart from the rest, so that
/// they can be asked while touches go out.
struct Questions {
    adapter: AdapterHandle,
    rsd: RsdHandshake,
    system_screens: Vec<String>,
    processes: Option<Processes>,
    settings: Option<LockdownClient>,
    /// As of the last answer.
    emoji: Arc<EmojiKeyboard>,
    last_list: LastList,
}

/// A process list can arrive after a more recent list or keyboard notification.
#[derive(Default)]
struct EmojiKeyboard(std::sync::Mutex<KeyboardPids>);

#[derive(Default)]
struct KeyboardPids {
    /// When the newest list we have received was requested.
    listed: KeyboardOrder,
    /// A picker without a process number still blocks keys until the next list.
    by_pid: HashMap<Option<i64>, PickerState>,
}

struct PickerState {
    at: KeyboardOrder,
    open: bool,
}

impl EmojiKeyboard {
    fn record_input(&self, asked: KeyboardOrder, list: &[Dictionary]) {
        // The app list can be missing a process number. Still count that keyboard.
        let pids = list
            .iter()
            .filter(|p| is_in_front(p) == Some(true) && shown_from(p).is_emoji_keyboard())
            .map(|p| p.get("pid").and_then(Value::as_signed_integer))
            .collect();
        self.record(asked, EmojiUpdate::List(pids));
    }

    fn record(&self, at: KeyboardOrder, update: EmojiUpdate) {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if at < last.listed {
            return;
        }
        match update {
            EmojiUpdate::List(pids) => {
                // The list supersedes earlier observations. A process that changed
                // while we waited already has a newer answer, but only for itself.
                last.by_pid.retain(|_, state| state.at > at);
                for pid in pids {
                    last.by_pid
                        .entry(pid)
                        .or_insert(PickerState { at, open: true });
                }
                last.listed = at;
            }
            EmojiUpdate::Opened(pid) | EmojiUpdate::Left(pid) => {
                // Even an unseen process can be in a list still on the way. Remember
                // its departure until a list requested after it arrives.
                let pid = Some(pid);
                if last.by_pid.get(&pid).is_none_or(|state| state.at <= at) {
                    let open = matches!(update, EmojiUpdate::Opened(_));
                    last.by_pid.insert(pid, PickerState { at, open });
                }
            }
        }
    }

    fn is_open(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_pid
            .values()
            .any(|state| state.open)
    }
}

/// The last list that an input got.
type LastList = Arc<std::sync::Mutex<Option<Got>>>;

struct Got {
    asked: Instant,
    answered: Instant,
    shown: HashMap<i64, Shown>,
}

/// After an answer, an input often asks again within this time. Another question in
/// between would make it wait for both.
const NEXT_QUESTION: Duration = Duration::from_secs(2);

impl Questions {
    async fn front(&mut self, epoch: &front::Epoch) -> Result<Front, Fault> {
        // A previous question may have occupied this slot across a change.
        // Check inside the serialized service before sending either RPC.
        epoch.check()?;
        let asked = Instant::now();
        let keyboard_asked = KeyboardOrder::next();
        let service = Processes::rsd_service_name();
        let has_list = self.rsd.services.contains_key(&*service);
        #[cfg(test)]
        let has_list = has_list || synthetic::find(&self.rsd).is_some();
        // Both at once, because each takes a trip to the iPhone and back.
        let (list, locked) = tokio::join!(
            async {
                if !has_list {
                    return Ok(None);
                }
                retried!(
                    try_processes::<true>,
                    &self.adapter,
                    &self.rsd,
                    &mut self.processes
                )
                .map(Some)
            },
            async { retried!(try_locked, &self.adapter, &self.rsd, &mut self.settings) },
        );
        let (list, locked) = (list?, locked?);
        if locked.is_none() {
            // Not `Unclear`, because an app may still be opened over that.
            return Err(Fault::Failed(
                "the iPhone did not say if it is locked".into(),
            ));
        }
        // Reject stale replies before updating either shared process cache.
        epoch.check()?;
        let Some(list) = list else {
            return Ok(front_without_list(locked));
        };
        self.emoji.record_input(keyboard_asked, &list);
        if let Some(shown) = shown_in(&list) {
            *self.last_list.lock().unwrap_or_else(|e| e.into_inner()) = Some(Got {
                asked,
                answered: Instant::now(),
                shown,
            });
        }
        Ok(front_of(&list, locked, &self.system_screens))
    }

    async fn process_list<const ONLY_FRONT: bool>(&mut self) -> Result<Vec<Dictionary>, Fault> {
        retried!(
            try_processes::<ONLY_FRONT>,
            &self.adapter,
            &self.rsd,
            &mut self.processes
        )
    }
}

/// How long the listener leaves the phone alone after a list that took too long. It
/// doubles up to the second.
const LIST_AGAIN: Duration = Duration::from_secs(5);
const LIST_AGAIN_MOST: Duration = Duration::from_secs(60);

/// What the listener has to ask for. The lock has a connection of its own here, so
/// that it never waits for the list.
struct Sidelines {
    questions: OneByOne<Questions>,
    adapter: AdapterHandle,
    rsd: RsdHandshake,
    system_screens: Vec<String>,
    settings: Mutex<Option<LockdownClient>>,
    emoji: Arc<EmojiKeyboard>,
    last_list: LastList,
}

/// The processes in front, by their number.
fn shown_in(list: &[Dictionary]) -> Option<HashMap<i64, Shown>> {
    let shown = list.iter().filter(|p| is_in_front(p) == Some(true));
    shown
        .map(|p| {
            let number = p.get("pid").and_then(Value::as_signed_integer)?;
            Some((number, shown_from(p)))
        })
        .collect()
}

impl listen::Ask for Sidelines {
    async fn list(&self) -> Option<HashMap<i64, Shown>> {
        let list = self
            .questions
            .ask(|q| Box::pin(q.process_list::<true>()))
            .await;
        let list = list.ok()?;
        shown_in(&list)
    }

    fn is_busy(&self) -> bool {
        let last = self.last_list.lock().unwrap_or_else(|e| e.into_inner());
        let is_next_near = last
            .as_ref()
            .is_some_and(|got| got.answered.elapsed() < NEXT_QUESTION);
        is_next_near || self.questions.is_busy()
    }

    fn is_resting(&self) -> bool {
        self.questions.is_resting()
    }

    fn last_list(&self) -> Option<(Instant, HashMap<i64, Shown>)> {
        let last = self.last_list.lock().unwrap_or_else(|e| e.into_inner());
        last.as_ref().map(|got| (got.asked, got.shown.clone()))
    }

    async fn is_locked(&self) -> Option<bool> {
        let mut settings = self.settings.lock().await;
        retried!(try_locked, &self.adapter, &self.rsd, &mut settings).ok()?
    }

    fn emoji_keyboard(&self, at: KeyboardOrder, update: EmojiUpdate) {
        self.emoji.record(at, update);
    }

    fn front(&self, shown: &HashMap<i64, Shown>) -> Front {
        front_among(shown.values(), &self.system_screens)
    }
}

async fn try_processes<const ONLY_FRONT: bool>(
    adapter: &mut AdapterHandle,
    rsd: &RsdHandshake,
    service: &mut Option<Processes>,
) -> Result<Vec<Dictionary>, IdeviceError> {
    #[cfg(test)]
    if service.is_none()
        && let Some(peer) = synthetic::find(rsd)
    {
        *service = Some(Processes::from_stream(synthetic::processes(peer)).await?);
    }
    let mut client: Processes = match service.take() {
        Some(client) => client,
        None => media::open_service(adapter, rsd).await?,
    };
    let list = client.list(ONLY_FRONT).await?;
    *service = Some(client);
    Ok(list)
}

async fn try_locked(
    adapter: &mut AdapterHandle,
    rsd: &RsdHandshake,
    service: &mut Option<LockdownClient>,
) -> Result<Option<bool>, IdeviceError> {
    #[cfg(test)]
    if service.is_none()
        && let Some(peer) = synthetic::find(rsd)
    {
        *service = Some(synthetic::lockdown(peer));
    }
    let mut client: LockdownClient = match service.take() {
        Some(client) => client,
        None => media::open_service(adapter, rsd).await?,
    };
    // Despite its name, this follows the lock and not whether a passcode is
    // set: on a phone it changed with every lock and unlock.
    let locked = client.get_value(Some("PasswordProtected"), None).await?;
    *service = Some(client);
    Ok(locked.as_boolean())
}

async fn try_apps(
    adapter: &mut AdapterHandle,
    rsd: &RsdHandshake,
    service: &mut Option<AppServiceClient<Socket>>,
) -> Result<Vec<App>, IdeviceError> {
    let mut client: AppServiceClient<Socket> = match service.take() {
        Some(client) => client,
        None => media::open_service(adapter, rsd).await?,
    };
    // On a phone, this came in 0.07 seconds while the list in one piece never did. It has
    // to be read to its end before the service can be used again.
    let apps: Vec<_> = client
        .stream_apps(false, true, false, false, true)
        .try_collect()
        .await?;
    *service = Some(client);
    Ok(apps
        .into_iter()
        .map(|a| App {
            name: a.name,
            bundle_id: a.bundle_identifier,
            version: match (a.version, a.bundle_version) {
                (Some(version), Some(build)) => Some(format!("{version} ({build})")),
                (version, build) => version.or(build),
            },
        })
        .collect())
}

/// Nothing depends on the battery, so it gives up after this.
const POWER: Duration = Duration::from_secs(5);
const BATTERY: &str = "com.apple.mobile.battery";

async fn try_power(
    adapter: &mut AdapterHandle,
    rsd: &RsdHandshake,
    service: &mut Option<LockdownClient>,
) -> Result<Power, IdeviceError> {
    let mut client: LockdownClient = match service.take() {
        Some(client) => client,
        None => media::open_service(adapter, rsd).await?,
    };
    // Everything about the battery in one question.
    let all = client.get_value(None, Some(BATTERY)).await?;
    *service = Some(client);
    Ok(power_of(&all))
}

fn power_of(all: &Value) -> Power {
    let get = |key| all.as_dictionary().and_then(|all| all.get(key));
    let percent = get("BatteryCurrentCapacity").and_then(Value::as_unsigned_integer);
    Power {
        percent: percent
            .and_then(|percent| u8::try_from(percent).ok())
            .filter(|percent| *percent <= 100),
        charging: get("BatteryIsCharging").and_then(Value::as_boolean),
    }
}

/// The adapter can allocate the port after the caller stops waiting. Let
/// the bind finish in its own task and drop the handle there to close it.
async fn wait_for_port<T>(
    wait: Duration,
    bind: impl Future<Output = std::io::Result<T>> + Send + 'static,
) -> Option<bool> {
    let probe = tokio::spawn(async move { bind.await.is_ok() });
    timeout(wait, probe).await.ok()?.ok()
}

/// Asking for a local port does not involve the phone; it only fails when the
/// tunnel's own task has ended.
async fn probe_tunnel(adapter: AdapterHandle, wait: Duration) -> Option<bool> {
    wait_for_port(wait, async move { adapter.bind_udp(0).await }).await
}

async fn fault(adapter: &AdapterHandle, error: IdeviceError) -> Fault {
    let live = probe_tunnel(adapter.clone(), Duration::from_secs(1)).await;
    fault_from(&error, live != Some(false))
}

/// Which way the screen is turned. `None` when the phone does not say.
async fn orientation(
    mut adapter: AdapterHandle,
    rsd: RsdHandshake,
    ready: oneshot::Receiver<()>,
    pending: impl Future<Output = std::io::Result<()>>,
    service: Arc<Mutex<Option<SpringBoardServicesClient>>>,
) -> Option<Orientation> {
    let began = Instant::now();
    let cached = service.lock().await.take();
    let reused = cached.is_some();
    let open = async {
        pending.await?;
        media::open_service::<SpringBoardServicesClient>(&mut adapter, &rsd).await
    };
    tokio::pin!(open);
    let mut client = match cached {
        Some(client) => client,
        None => timeout(TURNED, &mut open).await.ok()?.ok()?,
    };
    // Only the time spent opening and asking counts against the service timeout.
    let left = TURNED.saturating_sub(began.elapsed());
    ready.await.ok()?;
    let answer = timeout(left, async {
        match client.get_interface_orientation().await {
            Err(_) if reused => {
                client = open.await?;
                client.get_interface_orientation().await
            }
            other => other,
        }
    })
    .await
    .ok()?
    .ok()?;
    *service.lock().await = Some(client);
    match answer {
        InterfaceOrientation::Portrait => Some(Orientation::Portrait),
        InterfaceOrientation::LandscapeLeft => Some(Orientation::LandscapeLeft),
        InterfaceOrientation::LandscapeRight => Some(Orientation::LandscapeRight),
        InterfaceOrientation::PortraitUpsideDown => Some(Orientation::UpsideDown),
        InterfaceOrientation::Unknown => None,
    }
}

/// The only format in which folders say what is in them.
const WITH_FOLDERS: &str = "2";

/// Leaves without a word when anything is wrong, also because the text of an error could
/// have a name in it.
async fn home_names(mut adapter: AdapterHandle, rsd: RsdHandshake) -> Vec<AtHome> {
    let asking = async {
        let mut client: SpringBoardServicesClient =
            media::open_service(&mut adapter, &rsd).await.ok()?;
        client.get_icon_state(Some(WITH_FOLDERS)).await.ok()
    };
    let mut names = Vec::new();
    if let Some(icons) = asking.await {
        add_names(&icons, 0, &mut names);
    }
    names
}

/// Only what has an ID and a name of its own. Not where it is, nor what a folder is
/// called.
fn add_names(icons: &Value, depth: usize, names: &mut Vec<AtHome>) {
    /// Pages, icons, and the same in a folder.
    const DEEPEST: usize = 8;
    if depth > DEEPEST {
        return;
    }
    if let Some(all) = icons.as_array() {
        for one in all {
            add_names(one, depth + 1, names);
        }
    }
    let Some(icon) = icons.as_dictionary() else {
        return;
    };
    if let Some(inside) = icon.get("iconLists") {
        add_names(inside, depth + 1, names);
        return;
    }
    let is_widget = ["elementType", "containerBundleIdentifier"];
    if is_widget.iter().any(|field| icon.contains_key(field)) {
        return;
    }
    let text = |field| icon.get(field).and_then(Value::as_string);
    let id = text("bundleIdentifier").or_else(|| text("displayIdentifier"));
    if let (Some(id), Some(name)) = (id, text("displayName")) {
        names.push(AtHome {
            bundle_id: id.into(),
            name: name.into(),
        });
    }
}

impl IPhone {
    /// iOS drops input from a computer unless a screen stream is running.
    async fn open_stream(&mut self) -> Result<(), Fault> {
        #[cfg(test)]
        if let Some(peer) = synthetic::find(&self.rsd) {
            peer.count(|c| c.stream += 1);
        }
        if !self.stream.as_ref().is_some_and(LiveStream::is_live) {
            // Input services have to be opened after the stream they rely on.
            self.end_events().await;
            self.touches = None;
            self.buttons = None;
            self.unplug().await;
            if self.stream.is_some() {
                self.front.invalidate();
                end(self.stream.take(), self.front.listener.take()).await;
            }
            self.listen();
            #[cfg(test)]
            if let Some(peer) = synthetic::find(&self.rsd)
                // A missing display must enter media::start below. The peer
                // advertises no services, so opening fails before any I/O.
                && !peer.missing_display().await
            {
                self.stream = Some(synthetic::video(peer));
                return Ok(());
            }
            // The first sender report for this session can already be queued
            // when wait_for_video returns.
            let requested = Instant::now();
            match Box::pin(media::start(&mut self.adapter, &self.rsd)).await {
                Ok(mut stream) => {
                    stream.wait_for_video().await;
                    self.stream = Some(LiveStream::keep(
                        stream,
                        requested,
                        self.film.clone(),
                        self.quiet.subscribe(),
                    ));
                    // Drain and decode during the existing warm-up. Otherwise
                    // the first key frame sits behind a burst of queued video.
                    sleep(media::INPUT_DELAY).await;
                }
                Err(e) => {
                    #[cfg(test)]
                    if let Some(peer) = synthetic::find(&self.rsd) {
                        assert!(
                            matches!(&e, crate::phone::Error::Device(why) if why.contains("display service"))
                        );
                        peer.count(|c| c.display_errors += 1);
                    }
                    end(None, self.front.listener.take()).await;
                    self.offer_events();
                    let error = IdeviceError::UnexpectedResponse(e.to_string());
                    return Err(fault(&self.adapter, error).await);
                }
            }
        }
        self.listen();
        Ok(())
    }

    /// Begin reconciling while the launch confirmation is in flight.
    /// Never open video or compete with an active passive app wait.
    fn listen_for_screen(&mut self) {
        if !self.film.is_paused() && self.film.withdraw_idle_offer() {
            self.idle = None;
            self.listen();
        }
    }

    fn acts(&self, is_down: bool) {
        self.quiet
            .send_modify(|quiet| quiet.acts(is_down, Instant::now()));
    }
}

impl Device for IPhone {
    fn works(&mut self, is_busy: bool) {
        self.quiet
            .send_modify(|quiet| quiet.works(is_busy, Instant::now()));
    }

    fn ask_front(&mut self) -> Asking {
        #[cfg(test)]
        if let Some(peer) = synthetic::find(&self.rsd) {
            peer.count(|c| c.asks += 1);
        }
        self.front.direct()
    }

    fn recent_front(&self, since: Instant) -> Option<Front> {
        self.front.recent(since)
    }

    async fn ask_lock(&mut self) -> Result<bool, Fault> {
        self.front.locked().await
    }

    fn confirm_front(&mut self) -> Asking {
        #[cfg(test)]
        if let Some(b) = &mut self.bench {
            b.confirms += 1;
            let delay = b.delay;
            return Box::pin(async move {
                if delay.is_zero() {
                    tokio::task::yield_now().await;
                } else {
                    sleep(delay).await;
                }
                Ok(Front::App(synthetic::CALC.into()))
            });
        }
        self.front.confirm()
    }

    async fn confirm_release(&mut self) -> Result<(), Fault> {
        // Reuse only the service. Either lock state is a fresh reply.
        retried!(
            try_locked,
            &self.adapter,
            &self.rsd,
            &mut self.release_check
        )
        .map(|_| ())
    }

    /// Goes on when nobody waits any more, so that the service is open the next
    /// time.
    fn ask_power(&mut self) -> Powering {
        let (power, mut adapter) = (self.power.clone(), self.adapter.clone());
        let rsd = self.rsd.clone();
        let asked = tokio::spawn(async move {
            let asking = async {
                let mut service = power.lock().await;
                let is_reused = service.is_some();
                match try_power(&mut adapter, &rsd, &mut service).await {
                    Err(_) if is_reused => try_power(&mut adapter, &rsd, &mut service).await,
                    answer => answer,
                }
            };
            timeout(POWER, asking).await
        });
        Box::pin(async move {
            match asked.await {
                Ok(Ok(Ok(power))) => power,
                _ => Power::default(),
            }
        })
    }

    fn home_names(&mut self) -> Naming {
        Box::pin(home_names(self.adapter.clone(), self.rsd.clone()))
    }

    fn is_reading_stuck(&self) -> bool {
        self.accessibility.needs_new_tunnel() || self.turns.are_stuck()
    }

    fn has_emoji_keyboard(&self) -> bool {
        self.emoji.is_open()
    }

    fn ask_orientation(&mut self, ready: oneshot::Receiver<()>) -> Turning {
        #[cfg(test)]
        if let Some(b) = &mut self.bench {
            b.turns.fetch_add(1, Ordering::Relaxed);
            let delay = b.delay;
            return Box::pin(async move {
                let _ = ready.await;
                if delay.is_zero() {
                    tokio::task::yield_now().await;
                } else {
                    sleep(delay).await;
                }
                Some(super::tree::Orientation::Portrait)
            });
        }
        Box::pin(orientation(
            self.adapter.clone(),
            self.rsd.clone(),
            ready,
            self.accessibility.wait_for_open(),
            self.orientation.clone(),
        ))
    }

    async fn element_identifier(&mut self, handle: &[u8]) -> Option<String> {
        self.front.listener.as_ref()?.identifier(handle).await
    }

    fn read_tree(&mut self, quick: bool) -> TreeReading {
        self.read_ax(quick, None)
    }

    fn refresh_tree(&mut self, turned: Arc<std::sync::OnceLock<Instant>>) -> TreeReading {
        self.read_ax(true, Some(turned))
    }

    async fn clear(&mut self) {
        self.accessibility.clear();
        self.orientation = Arc::default();
        self.end_events().await;
        (self.touches, self.buttons, self.images) = (None, None, None);
        let (stream, listener) = (self.stream.take(), self.front.listener.take());
        tokio::join!(self.unplug(), end(stream, listener));
        // Unless they are in use. Then they end with that.
        if let Ok(mut apps) = self.apps.try_lock() {
            *apps = None;
        }
        if let Ok(mut power) = self.power.try_lock() {
            *power = None;
        }
        self.front.invalidate();
        let mut questions = self.front.questions.end().await;
        (questions.processes, questions.settings) = (None, None);
    }

    async fn finish(&mut self) {
        self.clear().await;
        self.turns.close().await;
        // Everything above was only told to the task that sends it. That does one thing
        // after the other, so its next answer shows that all of it has gone out.
        let _ = probe_tunnel(self.adapter.clone(), GONE_OUT).await;
    }

    /// Inputs do not use the elements of a real screen yet. [`Device::read_tree`]
    /// gives them to a caller.
    fn read(&mut self) -> Reading {
        Box::pin(async { Err(Fault::Unsupported) })
    }

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        #[cfg(test)]
        if let Some(peer) = synthetic::find(&self.rsd) {
            peer.count(|c| c.pictures += 1);
        }
        let reused = self.images.is_some();
        let mut image = self.try_capture().await;
        if image.is_err() && reused {
            image = self.try_capture().await;
        }
        match image {
            Ok(image) => Ok(image),
            Err(e) => Err(fault(&self.adapter, e).await),
        }
    }

    fn apps(&mut self) -> Listing {
        let (apps, adapter) = (self.apps.clone(), self.adapter.clone());
        let rsd = self.rsd.clone();
        Box::pin(async move {
            let mut service = apps.lock().await;
            retried!(try_apps, &adapter, &rsd, &mut *service)
        })
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        self.acts(false);
        match self.try_launch(app).await {
            Ok(()) => {
                self.listen_for_screen();
                Ok(())
            }
            Err(IdeviceError::CoreDevice(CoreDeviceError::DeviceError(_))) => Err(Fault::Failed(
                "the iPhone refused to open the app. Check the bundle ID, and unlock the iPhone if it is locked".into(),
            )),
            Err(e) => Err(match fault(&self.adapter, e).await {
                Fault::Failed(_) => Fault::Slow,
                lost => lost,
            }),
        }
    }

    async fn show(&mut self) -> Result<(), Fault> {
        self.touches = None;
        self.buttons = None;
        self.unplug().await;
        Box::pin(self.open_stream()).await
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        #[cfg(test)]
        if let Some(peer) = synthetic::find(&self.rsd) {
            peer.count(|c| c.input += 1);
        }
        Box::pin(self.open_stream()).await?;
        match self.try_arm(input).await {
            Ok(()) => Ok(()),
            Err(e) => Err(fault(&self.adapter, e).await),
        }
    }

    async fn release(&mut self) {
        self.touches = None;
        self.buttons = None;
        self.unplug().await;
        self.front.invalidate();
        end(self.stream.take(), self.front.listener.take()).await;
        if self.idle.is_none() {
            self.offer_events();
        }
    }

    async fn focus(&mut self, handle: &[u8]) -> Result<(), Fault> {
        let service = self.rsd.services.get(listen::SERVICE);
        let port = service.ok_or(Fault::Unsupported)?.port;
        let mut opener = self.adapter.clone();
        let open = async move { opener.connect(port).await.map_err(std::io::Error::other) };
        focus::on(open, handle).await
    }

    async fn unplug_keys(&mut self) -> bool {
        self.unplug().await
    }

    fn resume_screen_events(&mut self) {
        self.listen_for_screen();
    }

    fn protect_apps(&mut self, apps: &[String]) {
        if self.keep_out.as_ref() != apps {
            self.front.invalidate();
            self.keep_out = apps.into();
            if let Some(listener) = &self.front.listener {
                listener.log.protect_apps(self.keep_out.clone());
            }
        }
    }

    fn front_revision(&self) -> Option<crate::control::FrontRevision> {
        self.front.listener.as_ref().map(Listener::revision)
    }

    fn fronts(&mut self) -> Option<Fronts> {
        self.front.listener.as_ref()?.heard()
    }

    fn stationary_frame(&self, came: Instant) -> bool {
        self.stream.as_ref().is_some_and(|stream| {
            let seen = *stream.reception.borrow();
            stream.is_live()
                && !self.film.is_paused()
                && seen.marked.is_some_and(|marker| marker.proves(came))
        })
    }

    fn video_span(&self) -> Option<(Instant, Instant)> {
        self.stream.as_ref()?.video_span()
    }

    fn launch_frame_start(&self) -> Option<Instant> {
        let stream = self.stream.as_ref()?;
        let began = stream.reception.borrow().launch_frame_start?;
        (stream.is_live() && !self.film.is_paused()).then_some(began)
    }

    fn video_skip(&self) -> super::VideoSkip {
        use super::VideoSkip;
        let Some(stream) = &self.stream else {
            return VideoSkip::NoPackets;
        };
        if let Some(reason) = stream.reception.borrow().skip {
            return reason;
        }
        if !stream.is_live() {
            return VideoSkip::StaleAge;
        }
        match stream.frames.borrow().as_ref() {
            Some(frames) if frames.has_changed().is_err() => VideoSkip::DecodeError,
            Some(_) => VideoSkip::Decoding,
            None => VideoSkip::NoKeyframe,
        }
    }

    fn tap_frame(&self) -> super::TapFrame {
        let sample = || {
            let stream = self.stream.as_ref()?;
            if !stream.is_live() || self.film.is_paused() {
                return None;
            }
            let current = stream.frames.borrow();
            let frames = current.as_ref()?;
            frames.has_changed().ok()?;
            Some(frames.borrow().clone())
        };
        sample().unwrap_or(super::TapFrame::Missing)
    }

    fn tap_observer(&self) -> Option<super::TapObserver> {
        let stream = self.stream.as_ref()?;
        let current = stream.frames.clone();
        let frames = current.borrow().clone()?;
        let log = self.front.listener.as_ref()?.log.clone();
        let film = self.film.clone();
        Some(Box::new(move || {
            // Fragment assembly may briefly hide this decoder. A real
            // reset always creates a different channel, even on an IDR.
            current.has_changed().ok()?;
            if film.is_paused() || !current.borrow().as_ref()?.same_channel(&frames) {
                return None;
            }
            frames.has_changed().ok()?;
            Some((frames.borrow().clone(), log.revision()))
        }))
    }

    fn needs_tap_frame(&self) -> bool {
        !self.film.is_paused()
            && self.stream.as_ref().is_some_and(|stream| {
                // A running decoder may be working on its first picture
                // or briefly hidden while assembling a fragmented one.
                stream.is_live()
                    && stream.reception.borrow().skip.is_some()
                    && stream.frames.borrow().is_none()
            })
    }

    fn request_tap_frame(&mut self, until: Instant) {
        if self.needs_tap_frame() {
            if let Some(stream) = &self.stream {
                stream.keys.for_tap.store(true, Ordering::Release);
            }
            self.film.wants_key();
            self.quiet
                .send_modify(|quiet| quiet.prepare_reference(until));
        }
    }

    fn changes(&mut self) -> Option<Changes> {
        #[cfg(test)]
        if let Some(b) = &self.bench {
            return b.scene.as_ref().map(watch::Sender::subscribe);
        }
        self.stream.as_ref().map(|s| s.changes.subscribe())
    }

    fn key_asked(&self) -> Option<(Instant, crate::control::KeyBy)> {
        self.stream.as_ref()?.keys.last()
    }

    fn is_flickering(&mut self) -> bool {
        self.stream
            .as_ref()
            .is_some_and(|s| s.is_flickering.load(Ordering::Acquire))
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        self.acts(!matches!(touch, Touch::Up(_)));
        match self.try_touch(touch).await {
            Ok(()) => Ok(()),
            Err(e) => Err(fault(&self.adapter, e).await),
        }
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        self.acts(down);
        match self.try_key(usage, down).await {
            Ok(()) => Ok(()),
            Err(e) => Err(fault(&self.adapter, e).await),
        }
    }

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        self.acts(!down.is_empty());
        if let Some(k) = self.keyboard.as_mut() {
            k.held = Zeroizing::new(down.to_vec());
        }
        match self.report_keys().await {
            Ok(()) => Ok(()),
            Err(e) => Err(fault(&self.adapter, e).await),
        }
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        self.acts(down);
        match self.try_button(button, down).await {
            Ok(()) => Ok(()),
            Err(e) => Err(fault(&self.adapter, e).await),
        }
    }

    async fn set_clipboard(&mut self, text: &str) -> Result<(), Fault> {
        let set = async {
            let mut client: PasteboardServiceClient<Socket> = self.connect().await?;
            client.set_text(text, CLIPBOARD).await
        }
        .await;
        match set {
            Ok(_) => Ok(()),
            Err(e) => Err(fault(&self.adapter, e).await),
        }
    }
}

/// The connection is closed even while something else still has a hold of it.
impl Drop for IPhone {
    fn drop(&mut self) {
        // It is told at once, and only the answer would have to be waited for.
        let mut adapter = self.adapter.clone();
        let mut closing = std::pin::pin!(adapter.close());
        let _ = closing
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
    }
}

/// How long the last words may take to leave this computer.
const GONE_OUT: Duration = Duration::from_secs(1);

async fn end(stream: Option<LiveStream>, listener: Option<Listener>) {
    tokio::join!(
        async {
            if let Some(stream) = stream {
                stream.stop().await;
            }
        },
        async {
            if let Some(listener) = listener {
                listener.stop().await;
            }
        },
    );
}

/// How long the phone may take to confirm the end of the stream. After that, its service
/// is closed without that.
const STREAM_ENDS: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
struct Reception {
    skip: Option<super::VideoSkip>,
    // Grace from opening the stream, renewed only by actual video RTP.
    video_packet: Instant,
    marked: Option<video::Marker>,
    launch_frame_start: Option<Instant>,
    video: Option<(Instant, Instant)>,
    dated: Option<(Instant, Instant)>,
}

/// When a key frame was last asked for, and whether a tap needed it.
#[derive(Default)]
struct KeyLog {
    for_tap: AtomicBool,
    last: std::sync::Mutex<Option<(Instant, crate::control::KeyBy)>>,
}

impl KeyLog {
    fn asked(&self, now: Instant) {
        use crate::control::KeyBy;
        let by = match self.for_tap.swap(false, Ordering::AcqRel) {
            true => KeyBy::Tap,
            false => KeyBy::Video,
        };
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, by));
    }

    fn last(&self) -> Option<(Instant, crate::control::KeyBy)> {
        *self.last.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Keeps the one screen stream open. It notes when its packets come, and hands the
/// frames to whoever watches.
struct LiveStream {
    stop: oneshot::Sender<()>,
    frames: video::Current,
    reception: Arc<watch::Sender<Reception>>,
    is_flickering: Arc<AtomicBool>,
    changes: Arc<watch::Sender<Scene>>,
    keys: Arc<KeyLog>,
    task: tokio::task::JoinHandle<()>,
}

impl LiveStream {
    fn keep(
        mut stream: media::Stream,
        requested: Instant,
        film: Film,
        quiet: watch::Receiver<Quiet>,
    ) -> Self {
        let (stop, mut stopped) = oneshot::channel();
        let reception = Arc::new(watch::Sender::new(Reception {
            skip: Some(crate::control::VideoSkip::NoPackets),
            video_packet: Instant::now(),
            marked: None,
            launch_frame_start: None,
            video: None,
            dated: None,
        }));
        let seen = reception.clone();
        let changes = Arc::new(watch::Sender::new(Scene::default()));
        let changed = changes.clone();
        let is_flickering = Arc::new(AtomicBool::new(false));
        let flickers = is_flickering.clone();
        let keys = Arc::new(KeyLog::default());
        let key_log = keys.clone();
        let mut reel = Reel::new(film, stream.id);
        let frames = reel.for_taps();
        let task = tokio::spawn(async move {
            let mut motion = Motion::default();
            reel.requested = Some(requested);
            let mut video_port = None;
            let mut tick = tokio::time::interval(video::OVERTAKEN / 4);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let packet = tokio::select! {
                    _ = &mut stopped => break,
                    packet = stream.next() => match packet {
                        None => return,
                        Some(media::Packet::Audio) => continue,
                        Some(media::Packet::Video { data, port }) => Some((data, port)),
                    },
                    _ = tick.tick() => None,
                };
                let now = Instant::now();
                let may_ask = quiet.borrow().may_ask(now);
                let request = if let Some((data, port)) = packet {
                    let scene = motion.take(&data, now);
                    // Before the scene, which counts for less then.
                    flickers.store(motion.is_flickering(), Ordering::Release);
                    if let Some(scene) = scene {
                        changed.send_replace(scene);
                    }
                    let before = reel.last_rtp;
                    let request = reel.take(&data, now, may_ask);
                    if reel.last_rtp != before {
                        video_port = Some(port);
                    }
                    request
                } else {
                    reel.tick(now, may_ask)
                };
                let request = request.or_else(|| reel.recover_queue(now, &quiet.borrow()));
                if let (Some(request), Some(port)) = (request, video_port) {
                    key_log.asked(now);
                    if let Some(scene) = motion.asks_for_key(now) {
                        changed.send_replace(scene);
                    }
                    stream.answer(port, request);
                }
                if let Some(scene) = motion.silent_since(reel.silent_since(now), now) {
                    changed.send_replace(scene);
                }
                let mut reception = *seen.borrow();
                if let Some(last) = reel.last_rtp {
                    reception.video_packet = last;
                }
                reception.skip = reel.skip;
                reception.marked = reel.marker();
                reception.launch_frame_start = reel.launch_frame_start();
                reception.video = motion.video_span;
                reception.dated = reel.dated;
                seen.send_replace(reception);
            }
            let _ = timeout(STREAM_ENDS, stream.stop()).await;
        });
        Self {
            stop,
            frames,
            reception,
            changes,
            is_flickering,
            keys,
            task,
        }
    }

    fn is_live(&self) -> bool {
        !self.task.is_finished() && self.reception.borrow().video_packet.elapsed() < STREAM_TIMEOUT
    }

    fn video_span(&self) -> Option<(Instant, Instant)> {
        let seen = *self.reception.borrow();
        let (began, received) = seen.video?;
        let (known, made) = seen.dated?;
        let (since, through) = (began.max(known), received.min(made));
        (self.is_live() && received.elapsed() < motion::VIDEO_GAP && through > since)
            .then_some((since, through))
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        // Ends by itself, so that no other stream starts next to it.
        let _ = self.task.await;
    }
}

/// A service that broke off inside an open tunnel says nothing about the phone,
/// so it counts as no answer. Only an actual reply is a failure.
fn fault_from(error: &IdeviceError, tunnel_is_open: bool) -> Fault {
    match error {
        _ if !tunnel_is_open => Fault::Lost(error.to_string()),
        IdeviceError::CoreDevice(_)
        | IdeviceError::UnexpectedResponse(_)
        | IdeviceError::ServiceNotFound => Fault::Failed(error.to_string()),
        _ => Fault::Slow,
    }
}

fn to_hid(at: Point) -> (u16, u16) {
    let scale = |fraction: f64| (fraction * f64::from(u16::MAX)).round() as u16;
    (scale(at.x()), scale(at.y()))
}

/// The lock state is known even where the list of processes is not offered.
fn front_without_list(locked: Option<bool>) -> Front {
    match locked {
        Some(false) => Front::Hidden,
        Some(true) => Front::Locked,
        None => Front::Unclear("the iPhone did not say if it is locked".into()),
    }
}

/// Anything that does not clearly name one app or the Home Screen is unclear.
fn front_of(list: &[Dictionary], locked: Option<bool>, system_screens: &[String]) -> Front {
    // The process list calls the lock screen the Home Screen.
    match locked {
        Some(false) => {}
        Some(true) => return Front::Locked,
        None => return Front::Unclear("the iPhone did not say if it is locked".into()),
    }
    let Some(in_front) = processes_in_front(list) else {
        return Front::Unclear("the iPhone did not say".into());
    };
    front_among(&in_front, system_screens)
}

pub(super) const MULTI_NONAPP: &str = "multiple processes including a non-app";
pub(super) const MULTI_UNKNOWN_KIND: &str = "multiple processes of unknown kind";

fn front_among<'a>(
    in_front: impl IntoIterator<Item = &'a Shown>,
    system_screens: &[String],
) -> Front {
    let (home, others): (Vec<_>, Vec<_>) = in_front.into_iter().partition(|p| p.is_home());
    if home.is_empty() {
        return Front::Unclear("the Home Screen is not running".into());
    }
    let (pages, mut apps): (Vec<_>, Vec<_>) = others.into_iter().partition(|p| p.is_page);
    apps.retain(|p| {
        let extra = !SYSTEM_SCREENS.contains(&p.name.as_str()) && system_screens.contains(&p.name);
        !extra && !p.is_system_ui() && !p.is_keyboard_ui() && !p.is_emoji_keyboard()
    });
    // The app under it is in front as well.
    if let Some(asks) = apps.iter().find_map(|p| p.asks()) {
        return Front::asked(asks);
    }
    match apps.as_slice() {
        // Some app shows that page, and the iPhone did not say which.
        [] if !pages.is_empty() => Front::Unclear("a web page without its app".into()),
        [] => Front::Home,
        // A process list can contain several rows for the same app. Keep
        // prompt detection above this check and never merge missing IDs.
        [one, rest @ ..]
            if rest.is_empty()
                || one.bundle_id.is_some() && rest.iter().all(|p| p.bundle_id == one.bundle_id) =>
        {
            match &one.bundle_id {
                Some(id) => Front::App(id.clone()),
                None => Front::Unclear(format!("{}, which is not an app", one.name)),
            }
        }
        // Classify only the processes left after filtering. These flags
        // are diagnostic and never decide whether an app is in front.
        several => Front::Unclear(if several.iter().any(|p| p.is_application.is_none()) {
            MULTI_UNKNOWN_KIND.into()
        } else if several.iter().any(|p| p.is_application == Some(false)) {
            MULTI_NONAPP.into()
        } else {
            format!("{} processes at once", several.len())
        }),
    }
}

/// Seen as in front on a Home Screen with a widget, along with what is really there.
pub(super) fn is_system_service(id: &str) -> bool {
    id.eq_ignore_ascii_case("com.apple.AccessibilityUIServer")
        || id
            .split_once('-')
            .map_or(id, |(base, _)| base)
            .eq_ignore_ascii_case(WIDGETS)
}

pub(super) const WEB_CONTENT: &str = "com.apple.WebKit.WebContent";

pub(super) fn is_web_service(id: &str) -> bool {
    [
        WEB_CONTENT,
        "com.apple.WebKit.Networking",
        "com.apple.WebKit.GPU",
    ]
    .iter()
    .any(|service| id.eq_ignore_ascii_case(service))
}

/// iOS draws web pages in processes of its own, which it marks along with the app
/// that shows the page. Anything else without a bundle ID stays unclear.
fn shows_web_pages(p: &Dictionary) -> bool {
    let text = |key| p.get(key).and_then(Value::as_string);
    if p.get("isApplication").and_then(Value::as_boolean) != Some(false) {
        return false;
    }
    match text("bundleIdentifier").filter(|id| !id.is_empty()) {
        Some(id) => is_web_service(id),
        None => {
            text("name")
                .is_some_and(|name| name.starts_with("com.apple.WebKit.") || is_web_service(name))
                && text("realAppName").is_some_and(|path| path.starts_with(SYSTEM_EXTENSIONS))
        }
    }
}

pub(super) fn is_keyboard_service(id: &str) -> bool {
    id.eq_ignore_ascii_case("com.apple.InputUI") || id.eq_ignore_ascii_case(STICKER_PICKER)
}

impl Shown {
    // A list may omit SpringBoard's ID. A notification may omit its
    // executable name. Never let a namesake override a different bundle.
    fn is_home(&self) -> bool {
        match &self.bundle_id {
            Some(id) => id.eq_ignore_ascii_case(listen::HOME_SCREEN),
            None => self.name == HOME_SCREEN,
        }
    }

    fn is_keyboard_ui(&self) -> bool {
        match self.bundle_id.as_deref() {
            Some(id) => is_keyboard_service(id),
            None => self.name == "InputUI",
        }
    }

    fn is_system_ui(&self) -> bool {
        // Bundle IDs, including the ones in displayID notifications, are
        // case insensitive. A different bundle always wins over the name.
        match self.bundle_id.as_deref() {
            Some(id) => is_system_service(id),
            None => self.name == "AccessibilityUIServer",
        }
    }

    /// Only what the name makes certain. The process of a question whether an app may use
    /// the location was seen on iOS 27.2.1.
    fn asks(&self) -> Option<Asks> {
        if !self.name.contains("AuthPromptPlugin") {
            None
        } else if self.name.starts_with("CoreLocation") {
            Some(Asks::Location)
        } else {
            Some(Asks::Something)
        }
    }

    /// An app could have the same name, but it has a bundle ID too.
    fn is_emoji_keyboard(&self) -> bool {
        match self.bundle_id.as_deref() {
            Some(id) => id.eq_ignore_ascii_case(STICKER_PICKER),
            None => self.name == EMOJI_KEYBOARD,
        }
    }
}

/// Processes marked as in front, or `None` when no process carries the mark.
fn processes_in_front(list: &[Dictionary]) -> Option<Vec<Shown>> {
    let shown = list.iter().filter(|p| is_in_front(p) == Some(true));
    let is_marked = list.iter().any(|p| is_in_front(p).is_some());
    is_marked.then(|| shown.map(shown_from).collect())
}

fn shown_from(process: &Dictionary) -> Shown {
    let text = |key| {
        let text = process.get(key).and_then(Value::as_string)?;
        (!text.is_empty()).then(|| text.to_owned())
    };
    Shown {
        name: text("name").unwrap_or_default(),
        bundle_id: text("bundleIdentifier"),
        is_application: process.get("isApplication").and_then(Value::as_boolean),
        is_page: shows_web_pages(process),
    }
}

fn is_in_front(process: &Dictionary) -> Option<bool> {
    process.get("foregroundRunning").and_then(Value::as_boolean)
}

fn keyboard_error(error: MainKeyboardError) -> IdeviceError {
    match error {
        MainKeyboardError::Transport => {
            IdeviceError::Socket(std::io::ErrorKind::NotConnected.into())
        }
        other => IdeviceError::UnexpectedResponse(other.to_string()),
    }
}

fn field_names(list: &[Dictionary]) -> Vec<String> {
    let mut names: Vec<String> = list.iter().flat_map(|p| p.keys().cloned()).collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use idevice::tcp::{
        adapter::Adapter,
        packets::{Ipv6Packet, ProtocolNumber, TcpFlags, TcpPacket},
    };
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, duplex};

    use super::*;

    pub(super) const HERE: Ipv6Addr = Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1);
    pub(super) const THERE: Ipv6Addr = Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2);

    pub(super) async fn packet(tunnel: &mut (impl AsyncRead + Unpin)) -> TcpPacket {
        let mut packet = vec![0; 40];
        tunnel.read_exact(&mut packet).await.unwrap();
        let length = u16::from_be_bytes([packet[4], packet[5]]);
        packet = vec![0; length.into()];
        tunnel.read_exact(&mut packet).await.unwrap();
        TcpPacket::parse(&packet).unwrap()
    }

    #[test]
    fn only_apps_are_taken_from_the_home_screen() {
        let dictionary = |fields: Vec<(&str, Value)>| {
            let fields = fields.into_iter().map(|(k, v)| (k.to_owned(), v));
            Value::Dictionary(fields.collect())
        };
        let app = |field: &str, id: &str, name: &str| {
            dictionary(vec![(field, id.into()), ("displayName", name.into())])
        };
        let folder = dictionary(vec![
            ("displayName", "Private".into()),
            ("displayIdentifier", "folder".into()),
            (
                "iconLists",
                Value::Array(vec![Value::Array(vec![app(
                    "displayIdentifier",
                    "b",
                    "둘",
                )])]),
            ),
        ]);
        let widget = dictionary(vec![
            ("containerBundleIdentifier", "c".into()),
            ("bundleIdentifier", "c.widget".into()),
            ("displayName", "Widget".into()),
        ]);
        let nameless = dictionary(vec![("bundleIdentifier", "d".into())]);
        let mut icons = Value::Array(vec![
            Value::Array(vec![app("bundleIdentifier", "a", "하나"), widget]),
            Value::Array(vec![folder, nameless, "text".into()]),
        ]);
        let found = |icons: &Value| {
            let mut names = Vec::new();
            add_names(icons, 0, &mut names);
            let pairs = names.into_iter().map(|one| (one.bundle_id, one.name));
            pairs.collect::<Vec<_>>()
        };
        let pair = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        assert_eq!(found(&icons), [pair("a", "하나"), pair("b", "둘")]);
        for _ in 0..20 {
            icons = Value::Array(vec![icons]);
        }
        assert_eq!(found(&icons), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_tunnel_probe_releases_its_port_while_the_tunnel_stays_open() {
        // Stall the adapter in a write until after the probe's deadline.
        let (ours, mut theirs) = duplex(1);
        let adapter = Adapter::new(Box::new(ours), HERE.into(), THERE.into()).to_async_handle();
        let sender = adapter.bind_udp(1234).await.unwrap();
        let send = tokio::spawn(async move { sender.send_to(1235, vec![0]).await });
        let mut packet = [0; 40 + 8 + 1];
        theirs.read_exact(&mut packet[..1]).await.unwrap();
        let (claimed, received) = oneshot::channel();
        let owner = adapter.clone();
        let bind = async move {
            let port = Arc::new(owner.bind_udp(0).await?);
            claimed.send(Arc::downgrade(&port)).unwrap();
            Ok(port)
        };
        let wait = Duration::from_millis(100);
        let began = Instant::now();
        assert_eq!(wait_for_port(wait, bind).await, None);
        assert_eq!(began.elapsed(), wait);
        theirs.read_exact(&mut packet[1..]).await.unwrap();
        send.await.unwrap().unwrap();
        let port = timeout(wait, received)
            .await
            .unwrap()
            .expect("late port was abandoned");
        assert!(port.upgrade().is_none());
        assert_eq!(probe_tunnel(adapter, wait).await, Some(true));
    }

    #[tokio::test]
    async fn at_the_end_every_service_is_closed_before_the_tunnel() {
        let (ours, mut theirs) = duplex(1 << 16);
        let adapter = Adapter::new(Box::new(ours), HERE.into(), THERE.into()).to_async_handle();
        let mut opener = adapter.clone();
        let (service, ()) = tokio::join!(opener.connect(1234), async {
            let hello = packet(&mut theirs).await;
            let flags = TcpFlags {
                syn: true,
                ack: true,
                ..TcpFlags::default()
            };
            let (from, to) = (THERE.into(), HERE.into());
            let (port, next) = (hello.source_port, hello.sequence_number.wrapping_add(1));
            let answer = TcpPacket::create(from, to, 1234, port, 7, next, flags, 60_000, &[], &[]);
            let answer = Ipv6Packet::create(THERE, HERE, ProtocolNumber::Tcp, 64, &answer);
            theirs.write_all(&answer).await.unwrap();
        });
        let service: Socket = Box::new(service.unwrap());
        assert!(!packet(&mut theirs).await.flags.fin);

        let rsd = RsdHandshake {
            services: HashMap::new(),
            protocol_version: 0,
            properties: HashMap::new(),
            uuid: String::new(),
        };
        let mut phone = IPhone::new(
            adapter,
            rsd,
            vec![],
            tree::Turns::default(),
            Film::default(),
        );
        *phone.power.try_lock().unwrap() =
            Some(LockdownClient::new(idevice::Idevice::new(service, "test")));
        phone.finish().await;
        // Without any wait: it has already gone out.
        let mut sent = vec![0; 40];
        let read = std::pin::pin!(theirs.read_exact(&mut sent));
        assert!(right_now(read).is_some(), "the service was still open");
        let length = usize::from(u16::from_be_bytes([sent[4], sent[5]]));
        let mut last = vec![0; length];
        theirs.read_exact(&mut last).await.unwrap();
        assert!(TcpPacket::parse(&last).unwrap().flags.fin);

        // Something else still holds on to the tunnel, and it ends all the same.
        drop(phone);
        let ends = timeout(Duration::from_secs(5), theirs.read(&mut sent)).await;
        assert_eq!(ends.unwrap().unwrap(), 0);
        assert!(opener.connect(1234).await.is_err());
    }

    fn right_now<T>(it: std::pin::Pin<&mut impl Future<Output = T>>) -> Option<T> {
        let mut now = std::task::Context::from_waker(std::task::Waker::noop());
        match it.poll(&mut now) {
            std::task::Poll::Ready(it) => Some(it),
            std::task::Poll::Pending => None,
        }
    }

    fn process(name: &str, id: &str, front: Option<bool>) -> Dictionary {
        let mut p = Dictionary::new();
        p.insert("name".into(), name.into());
        p.insert("bundleIdentifier".into(), id.into());
        if let Some(front) = front {
            p.insert("foregroundRunning".into(), front.into());
        }
        p
    }

    #[test]
    fn a_keyboard_without_a_pid_stays_until_a_new_list() {
        let keyboard = EmojiKeyboard::default();
        let picker = process(EMOJI_KEYBOARD, "", Some(true));
        let mut numbered = picker.clone();
        numbered.insert("pid".into(), 9.into());
        keyboard.record_input(KeyboardOrder::next(), &[picker, numbered]);
        keyboard.record(KeyboardOrder::next(), EmojiUpdate::Left(9));
        assert!(keyboard.is_open());
        keyboard.record_input(
            KeyboardOrder::next(),
            &[process(EMOJI_KEYBOARD, "com.example.app", Some(true))],
        );
        assert!(!keyboard.is_open());
    }

    #[test]
    fn device548_multiple_processes_disclose_only_their_application_kind() {
        for (first, second, code) in [
            (Some(true), Some(true), "multi_app"),
            (Some(true), Some(false), "multi_nonapp"),
            (Some(false), Some(true), "multi_nonapp"),
            (None, Some(true), "multi_unknown_kind"),
            (Some(false), None, "multi_unknown_kind"),
        ] {
            let mut list = vec![process("SpringBoard", "com.apple.springboard", Some(true))];
            for (id, kind) in [("private.one", first), ("private.two", second)] {
                let mut p = process("Private", id, Some(true));
                if let Some(value) = kind {
                    p.insert("isApplication".into(), value.into());
                }
                list.push(p);
            }
            let front = front_of(&list, Some(false), &[]);
            assert!(matches!(front, Front::Unclear(_)));
            assert!(!front.retry_observation());
            assert_eq!(serde_json::json!(front.unclear_kind()), code);
        }
    }

    #[test]
    fn only_marked_processes_are_in_front() {
        let list = [
            process("InputUI", "", Some(true)),
            process("Calculator", "com.apple.calculator", Some(true)),
            process("Clock", "com.apple.mobiletimer", Some(false)),
            process("launchd", "", None),
        ];
        let found = |name: &str, id: Option<&str>| Shown {
            name: name.into(),
            bundle_id: id.map(Into::into),
            is_application: None,
            is_page: false,
        };
        assert_eq!(
            processes_in_front(&list).unwrap(),
            [
                found("InputUI", None),
                found("Calculator", Some("com.apple.calculator")),
            ]
        );
        assert_eq!(processes_in_front(&[process("a", "", None)]), None);
    }

    #[test]
    fn the_home_process_can_have_only_a_name_or_only_a_bundle_id() {
        let app = process("Calculator", "com.apple.calculator", Some(true));
        for home in [
            process("SpringBoard", "", Some(true)),
            process("", "com.apple.springboard", Some(true)),
        ] {
            assert_eq!(
                front_of(std::slice::from_ref(&home), Some(false), &[]),
                Front::Home
            );
            assert_eq!(
                front_of(&[home.clone(), app.clone()], Some(false), &[]),
                Front::App("com.apple.calculator".into())
            );
            for name in [
                "SpringBoard",
                "InputUI",
                "AccessibilityUIServer",
                EMOJI_KEYBOARD,
            ] {
                let other = process(name, "example.bank", Some(true));
                assert_eq!(
                    front_of(
                        &[home.clone(), other],
                        Some(false),
                        &SYSTEM_SCREENS.map(String::from)
                    ),
                    Front::App("example.bank".into())
                );
            }
        }
    }

    #[test]
    fn device27_only_identical_bundle_rows_count_as_one_app() {
        let home = process("SpringBoard", "", Some(true));
        let app = process("Canvas", "example.canvas", Some(true));
        let front = |other| front_of(&[home.clone(), app.clone(), other], Some(false), &[]);
        assert_eq!(front(app.clone()), Front::App("example.canvas".into()));
        for id in ["example.bank", "example.Canvas", ""] {
            assert!(matches!(
                front(process("Canvas", id, Some(true))),
                Front::Unclear(_)
            ));
        }
        assert!(
            front(process(
                "OtherAuthPromptPlugin",
                "example.canvas",
                Some(true)
            ))
            .asks()
            .is_some()
        );
    }

    #[test]
    fn the_app_in_front_counts_only_on_an_unlocked_phone() {
        let app = "com.apple.calculator";
        let home = || {
            ["SpringBoard", "AccessibilityUIServer", "InputUI"]
                .map(|name| process(name, "", Some(true)))
                .to_vec()
        };
        let with = |name, id| [home(), vec![process(name, id, Some(true))]].concat();
        let front =
            |list: &[Dictionary], locked| front_of(list, locked, &SYSTEM_SCREENS.map(String::from));
        assert_eq!(front(&home(), Some(false)), Front::Home);
        let calculator = with("Calculator", app);
        assert_eq!(front(&calculator, Some(false)), Front::App(app.into()));
        // What a phone answered when it asked about the location, over an app and over the
        // Home Screen.
        let asks = "CoreLocationVanillaWhenInUseAuthPromptPlugin";
        for under in [home(), calculator.clone()] {
            for id in ["", "com.example.prompt"] {
                let list = [under.clone(), vec![process(asks, id, Some(true))]].concat();
                let front = front(&list, Some(false));
                assert_eq!(front.asks(), Some(Asks::Location), "{front:?}");
            }
        }
        let other = front(&with("OtherAuthPromptPlugin", ""), Some(false));
        assert_eq!(other.asks(), Some(Asks::Something));
        let two = [calculator.clone(), with("Clock", "com.apple.mobiletimer")].concat();
        assert_eq!(front(&two, Some(false)).asks(), None);
        // What a phone answered with a widget on its Home Screen, and with the
        // emoji keyboard open.
        for (name, id) in [
            (
                "WidgetRenderer_Default",
                "com.apple.chrono.WidgetRenderer-Default",
            ),
            (EMOJI_KEYBOARD, ""),
            ("", "com.apple.stickerkit.stickerpickerservice"),
        ] {
            let with_it =
                |list: Vec<Dictionary>| [list, vec![process(name, id, Some(true))]].concat();
            assert_eq!(front(&with_it(home()), Some(false)), Front::Home);
            let over = with_it(calculator.clone());
            assert_eq!(front(&over, Some(false)), Front::App(app.into()));
        }
        // An app that only has the name of the emoji keyboard.
        let same_name = vec![process(EMOJI_KEYBOARD, "com.example.bank", Some(true))];
        let bank = Front::App("com.example.bank".into());
        assert_eq!(front(&[home(), same_name].concat(), Some(false)), bank);
        // What a phone answered while locked.
        assert_eq!(front(&home(), Some(true)), Front::Locked);
        assert_eq!(front(&calculator, Some(true)), Front::Locked);

        assert_eq!(front_without_list(Some(false)), Front::Hidden);
        assert_eq!(front_without_list(Some(true)), Front::Locked);
        assert!(matches!(front_without_list(None), Front::Unclear(_)));

        let two = [calculator.clone(), vec![process("Clock", "c", Some(true))]].concat();
        for (list, locked) in [
            (&home()[..], None),
            (&with("Unknown", ""), Some(false)),
            (&two, Some(false)),
            (&calculator[1..], Some(false)),
            (&[], Some(false)),
        ] {
            let front = front(list, locked);
            assert!(matches!(front, Front::Unclear(_)), "{front:?}");
        }
    }

    #[test]
    fn an_app_that_shows_a_web_page_is_still_one_app() {
        let web = |name: &str, path: &str, is_app: bool| {
            let mut p = process(name, "", Some(true));
            p.insert("realAppName".into(), format!("{path}/{name}").into());
            p.insert("isApplication".into(), is_app.into());
            p
        };
        let system = "/System/Library/ExtensionKit/Extensions/WebContentExtension.appex";
        let page = web("com.apple.WebKit.WebContent", system, false);
        let front = |more: &[Dictionary]| {
            let mut list = vec![
                process("SpringBoard", "com.apple.springboard", Some(true)),
                process("MobileSafari", "com.apple.mobilesafari", Some(true)),
            ];
            list.extend_from_slice(more);
            front_of(&list, Some(false), &SYSTEM_SCREENS.map(String::from))
        };
        let safari = Front::App("com.apple.mobilesafari".into());
        assert_eq!(front(&[]), safari);
        let gpu = web("com.apple.WebKit.GPU", system, false);
        assert_eq!(front(&[page.clone(), page.clone(), gpu]), safari);
        let mut network = web("Networking", system, false);
        network.insert(
            "bundleIdentifier".into(),
            "COM.APPLE.WEBKIT.NETWORKING".into(),
        );
        assert_eq!(front(&[network.clone()]), safari);
        network.insert("isApplication".into(), true.into());
        assert!(matches!(front(&[network]), Front::Unclear(_)));
        let home = process("SpringBoard", "com.apple.springboard", Some(true));
        let nobody = front_of(&[home, page.clone()], Some(false), &[]);
        assert!(matches!(nobody, Front::Unclear(_)), "{nobody:?}");
        for other in [
            web("com.apple.WebKit.WebContent", system, true),
            web(
                "com.apple.WebKit.WebContent",
                "/var/containers/Bundle",
                false,
            ),
            web("com.apple.Other", system, false),
            process("com.apple.WebKit.GPU", "", Some(true)),
        ] {
            let front = front(&[page.clone(), other]);
            assert!(matches!(front, Front::Unclear(_)), "{front:?}");
        }
    }

    #[test]
    fn the_battery_is_only_what_the_iphone_said() {
        let said = |percent: i64| {
            let mut all = Dictionary::new();
            all.insert("BatteryCurrentCapacity".into(), percent.into());
            all.insert("BatteryIsCharging".into(), true.into());
            power_of(&all.into())
        };
        let charging = Some(true);
        let percent = Some(83);
        assert_eq!(said(83), Power { percent, charging });
        for odd in [-1, 101, 300] {
            assert_eq!(said(odd).percent, None);
        }
        assert_eq!(power_of(&Value::from("x")), Power::default());
    }

    #[test]
    fn only_a_reply_counts_as_a_failure() {
        let broken = || {
            let kind = std::io::ErrorKind::TimedOut;
            IdeviceError::Socket(kind.into())
        };
        let refused = IdeviceError::CoreDevice(CoreDeviceError::DeviceError("no".into()));
        assert_eq!(fault_from(&broken(), true), Fault::Slow);
        assert!(matches!(fault_from(&broken(), false), Fault::Lost(_)));
        assert!(matches!(fault_from(&refused, true), Fault::Failed(_)));
    }

    #[test]
    fn refuses_every_way_that_is_not_tailscale() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        // Both ends of 100.64.0.0/10, not anyone's address.
        let (a, b) = (ip("100.64.0.0"), ip("100.127.255.255"));
        assert!(only_tailscale(a, Some(b)).is_ok());
        for host in ["192.0.2.1", "100.63.255.255", "100.128.0.0", "2001:db8::1"] {
            assert!(only_tailscale(ip(host), Some(b)).is_err(), "{host}");
        }
        assert!(only_tailscale(a, Some(ip("192.0.2.1"))).is_err());
        assert!(only_tailscale(a, None).is_err());
    }

    #[test]
    fn points_cover_the_whole_touch_range() {
        let hid = |x, y| to_hid(Point::new(x, y).unwrap());
        assert_eq!(hid(0.0, 1.0), (0, 65535));
        assert_eq!(hid(0.5, 0.5), (32768, 32768));
    }
}
