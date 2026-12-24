//! A real iPhone, reached over Tailscale through the developer services of iOS 27.
//!
//! Two connections are nested here. The tunnel is one TCP connection over
//! Tailscale, and every service is a small TCP connection inside it. A service
//! gives up after about 13 seconds without an answer, while the tunnel can go
//! quiet for a minute and come back. So a failed service is opened again inside
//! the same tunnel, and only a closed tunnel counts as a lost connection.

use std::{
    borrow::Cow,
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use idevice::{
    IdeviceError, ReadWrite, RsdService,
    core_device::{
        AppServiceClient, CoreDeviceError, CoreDeviceServiceClient, ImageFormat,
        PasteboardServiceClient, ScreenCaptureServiceClient,
        hid::{
            ButtonState, IndigoHidClient, TOUCHSCREEN_STATE_CONTACT, TOUCHSCREEN_STATE_RELEASE,
            UniversalHidServiceClient,
        },
    },
    dvt::remote_server::RemoteServerClient,
    rsd::RsdHandshake,
    tcp::handle::AdapterHandle,
};
use plist::{Dictionary, Value};
use tokio::{
    sync::{oneshot, watch},
    time::{Instant, timeout},
};

use super::{App, Connect, Device, Fault, Front, Input, Launch, Reading, Touch};
use crate::{
    media,
    native::{Native, REMOTE_PAIRING_PORT},
    phone::Point,
};

type Socket = Box<dyn ReadWrite>;

const CLIPBOARD: &str = "general";
const DEVICE_INFO: &str = "com.apple.instruments.server.services.deviceinfo";
/// The library numbers channels from 1, and this connection only opens one.
const DEVICE_INFO_CHANNEL: i32 = 1;
const HOME_SCREEN: &str = "SpringBoard";
/// Without video for this long, the stream that input depends on may have ended.
const STREAM_TIMEOUT: Duration = Duration::from_secs(10);

/// Connects to one paired iPhone over Tailscale and never any other way.
pub struct Tailscale {
    host: IpAddr,
    port: u16,
    pairing_file: PathBuf,
    system_screens: Vec<String>,
}

impl Tailscale {
    /// `pairing_file` is made once over the cable with `ohand pair`.
    pub fn new(host: IpAddr, pairing_file: PathBuf) -> Self {
        Self {
            host,
            port: REMOTE_PAIRING_PORT,
            pairing_file,
            system_screens: Vec::new(),
        }
    }

    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Processes besides the Home Screen that iOS always reports as in front.
    /// Until they are named, the app in front stays unclear and nothing is sent.
    pub fn system_screens(mut self, names: Vec<String>) -> Self {
        self.system_screens = names;
        self
    }

    async fn open(&self) -> Result<IPhone, Fault> {
        only_tailscale(self.host, route_to(self.host, self.port))?;
        let native = Native::over_network(self.host, self.port, &self.pairing_file)
            .await
            .map_err(|e| {
                Fault::Failed(format!(
                    "{e}. iOS refuses new connections on cellular data, so the iPhone may need Wi-Fi"
                ))
            })?;
        let phone = IPhone::new(native.adapter, native.rsd, self.system_screens.clone());
        if !phone.is_ready() {
            return Err(Fault::Failed(
                "Apple's developer services are not running; run `ohand status` to start them"
                    .into(),
            ));
        }
        Ok(phone)
    }
}

impl Connect for Tailscale {
    type Device = IPhone;

    async fn connect(&mut self) -> Result<IPhone, Fault> {
        self.open().await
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

pub struct IPhone {
    adapter: AdapterHandle,
    rsd: RsdHandshake,
    system_screens: Vec<String>,
    // Services stay open between calls. Each is taken out while in use, so one
    // that was interrupted halfway is never used again.
    apps: Option<AppServiceClient<Socket>>,
    processes: Option<RemoteServerClient<Socket>>,
    images: Option<ScreenCaptureServiceClient<Socket>>,
    touches: Option<UniversalHidServiceClient<Socket>>,
    keys: Option<IndigoHidClient<Socket>>,
    stream: Option<LiveStream>,
    /// Bundle IDs of processes seen so far, by process ID and name.
    known: HashMap<(u64, String), String>,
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
    fn new(adapter: AdapterHandle, rsd: RsdHandshake, system_screens: Vec<String>) -> Self {
        Self {
            adapter,
            rsd,
            system_screens,
            apps: None,
            processes: None,
            images: None,
            touches: None,
            keys: None,
            stream: None,
            known: HashMap::new(),
        }
    }

    fn is_ready(&self) -> bool {
        [
            ScreenCaptureServiceClient::<Socket>::rsd_service_name(),
            UniversalHidServiceClient::<Socket>::rsd_service_name(),
            IndigoHidClient::<Socket>::rsd_service_name(),
            RemoteServerClient::<Socket>::rsd_service_name(),
        ]
        .iter()
        .all(|name| self.rsd.services.contains_key(&**name))
    }

    async fn connect<S: RsdService + Send + 'static>(&mut self) -> Result<S, IdeviceError> {
        media::open_service(&mut self.adapter, &self.rsd).await
    }

    /// Asking for a local port does not involve the phone; it only fails when the
    /// tunnel's own task has ended.
    async fn fault(&self, error: IdeviceError) -> Fault {
        let port = timeout(Duration::from_secs(1), self.adapter.bind_udp(0)).await;
        fault_from(&error, !matches!(port, Ok(Err(_))))
    }

    async fn try_processes(&mut self) -> Result<Vec<Dictionary>, IdeviceError> {
        let mut client = match self.processes.take() {
            Some(client) => client,
            None => {
                let mut client: RemoteServerClient<Socket> = self.connect().await?;
                client.make_channel(DEVICE_INFO).await?;
                client
            }
        };
        client
            .call_method(
                DEVICE_INFO_CHANNEL,
                Some(Value::from("runningProcesses")),
                None,
                true,
            )
            .await?;
        let reply = client.read_message(DEVICE_INFO_CHANNEL).await?;
        self.processes = Some(client);
        reply
            .data
            .and_then(Value::into_array)
            .map(|all| {
                all.into_iter()
                    .filter_map(Value::into_dictionary)
                    .collect::<Vec<_>>()
            })
            .ok_or_else(|| IdeviceError::UnexpectedResponse("no process list".into()))
    }

    /// Asking changes nothing, so a service that went stale is replaced once.
    async fn process_list(&mut self) -> Result<Vec<Dictionary>, Fault> {
        let reused = self.processes.is_some();
        match self.try_processes().await {
            Err(_) if reused => match self.try_processes().await {
                Err(e) => Err(self.fault(e).await),
                Ok(list) => Ok(list),
            },
            Err(e) => Err(self.fault(e).await),
            Ok(list) => Ok(list),
        }
    }

    /// Show the field names and the processes in front, and nothing else.
    pub async fn describe_processes(&mut self) -> Result<ProcessReport, Fault> {
        let list = self.process_list().await?;
        let other = match self.try_app_service_list().await {
            Ok(other) => other,
            Err(e) => return Err(self.fault(e).await),
        };
        Ok(ProcessReport {
            fields: field_names(&list),
            app_service_fields: field_names(&other),
            in_front: processes_in_front(&list)
                .unwrap_or_default()
                .into_iter()
                .map(|(_, name)| name)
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

    async fn try_bundle_id(&mut self, pid: u64) -> Result<Option<String>, IdeviceError> {
        let mut client = match self.apps.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        let running = client.list_processes().await?;
        let apps = client.list_apps(false, true, true, true, true).await?;
        self.apps = Some(client);
        let Some(program) = running
            .into_iter()
            .find(|p| u64::from(p.pid) == pid)
            .and_then(|p| p.executable_url)
        else {
            return Ok(None);
        };
        let program = plain_path(&program.relative);
        Ok(apps
            .into_iter()
            .find(|a| is_inside(&program, &plain_path(&a.path)))
            .map(|a| a.bundle_identifier))
    }

    async fn bundle_id(&mut self, process: &(u64, String)) -> Result<Option<String>, Fault> {
        if let Some(id) = self.known.get(process) {
            return Ok(Some(id.clone()));
        }
        let reused = self.apps.is_some();
        let mut found = self.try_bundle_id(process.0).await;
        if found.is_err() && reused {
            found = self.try_bundle_id(process.0).await;
        }
        match found {
            Ok(id) => {
                if let Some(id) = &id {
                    self.known.insert(process.clone(), id.clone());
                }
                Ok(id)
            }
            Err(e) => Err(self.fault(e).await),
        }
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
            // Nothing can be asked here, so start with a new one.
            Input::Keys => {
                self.keys = None;
                self.keys = Some(self.connect().await?);
            }
        }
        Ok(())
    }

    async fn try_touch(&mut self, touch: Touch) -> Result<(), IdeviceError> {
        let (state, at) = match touch {
            Touch::Down(at) | Touch::Move(at) => (TOUCHSCREEN_STATE_CONTACT, at),
            Touch::Up(at) => (TOUCHSCREEN_STATE_RELEASE, at),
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

    async fn try_key(&mut self, usage: u8, down: bool) -> Result<(), IdeviceError> {
        let mut client = match self.keys.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        let state = if down {
            ButtonState::Down
        } else {
            ButtonState::Up
        };
        client.send_keyboard(u64::from(usage), state).await?;
        self.keys = Some(client);
        Ok(())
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

    async fn try_apps(&mut self) -> Result<Vec<App>, IdeviceError> {
        let mut client: AppServiceClient<Socket> = match self.apps.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        let apps = client.list_apps(false, true, false, false, true).await?;
        self.apps = Some(client);
        Ok(apps
            .into_iter()
            .map(|a| App {
                name: a.name,
                bundle_id: a.bundle_identifier,
            })
            .collect())
    }

    async fn try_launch(&mut self, app: &Launch) -> Result<(), IdeviceError> {
        // A new service, so that a stale one cannot leave the result in doubt.
        self.apps = None;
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
            .await
            .map(|started| {
                let program = plain_path(&started.executable_url.relative);
                let name = program.rsplit('/').next().unwrap_or_default().to_owned();
                self.known
                    .insert((u64::from(started.pid), name), app.app.clone());
            })?;
        self.apps = Some(client);
        Ok(())
    }
}

impl Device for IPhone {
    async fn front(&mut self) -> Result<Front, Fault> {
        let list = self.process_list().await?;
        let Some(mut in_front) = processes_in_front(&list) else {
            return Ok(Front::Unclear("the iPhone did not say".into()));
        };
        let all = in_front.len();
        in_front.retain(|(_, name)| name != HOME_SCREEN);
        if in_front.len() == all {
            return Ok(Front::Unclear("the Home Screen is not running".into()));
        }
        in_front.retain(|(_, name)| !self.system_screens.contains(name));
        match in_front.as_slice() {
            [] => Ok(Front::Home),
            [one] => Ok(match self.bundle_id(one).await? {
                Some(id) => Front::App(id),
                None => Front::Unclear("an app that is not in the list".into()),
            }),
            several => Ok(Front::Unclear(format!(
                "{} processes at once",
                several.len()
            ))),
        }
    }

    /// Not possible yet: no service we may build on returns the screen as text.
    fn read(&mut self) -> Reading {
        Box::pin(async { Err(Fault::Unsupported) })
    }

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        let reused = self.images.is_some();
        let mut image = self.try_capture().await;
        if image.is_err() && reused {
            image = self.try_capture().await;
        }
        match image {
            Ok(image) => Ok(image),
            Err(e) => Err(self.fault(e).await),
        }
    }

    async fn apps(&mut self) -> Result<Vec<App>, Fault> {
        let reused = self.apps.is_some();
        let mut apps = self.try_apps().await;
        if apps.is_err() && reused {
            apps = self.try_apps().await;
        }
        match apps {
            Ok(apps) => Ok(apps),
            Err(e) => Err(self.fault(e).await),
        }
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        match self.try_launch(app).await {
            Ok(()) => Ok(()),
            Err(IdeviceError::CoreDevice(CoreDeviceError::DeviceError(_))) => Err(Fault::Failed(
                "the iPhone refused to open the app. Check the bundle ID, and unlock the iPhone if it is locked".into(),
            )),
            Err(e) => Err(match self.fault(e).await {
                Fault::Failed(_) => Fault::Slow,
                lost => lost,
            }),
        }
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        // iOS drops input from a computer unless a screen stream is running.
        if !self.stream.as_ref().is_some_and(LiveStream::is_live) {
            // Input services have to be opened after the stream they rely on.
            self.release().await;
            match media::start(&mut self.adapter, &self.rsd).await {
                Ok(mut stream) => {
                    stream.wait_until_live().await;
                    self.stream = Some(LiveStream::keep(stream));
                }
                Err(e) => {
                    let error = IdeviceError::UnexpectedResponse(e.to_string());
                    return Err(self.fault(error).await);
                }
            }
        }
        match self.try_arm(input).await {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fault(e).await),
        }
    }

    async fn release(&mut self) {
        self.touches = None;
        self.keys = None;
        if let Some(stream) = self.stream.take() {
            stream.stop().await;
        }
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        match self.try_touch(touch).await {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fault(e).await),
        }
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        match self.try_key(usage, down).await {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fault(e).await),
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
            Err(e) => Err(self.fault(e).await),
        }
    }
}

/// Keeps a screen stream open and throws its packets away as they come.
struct LiveStream {
    stop: oneshot::Sender<()>,
    last_packet: Arc<watch::Sender<Instant>>,
    task: tokio::task::JoinHandle<()>,
}

impl LiveStream {
    fn keep(stream: media::Stream) -> Self {
        let (stop, mut stopped) = oneshot::channel();
        let last_packet = Arc::new(watch::Sender::new(Instant::now()));
        let seen = last_packet.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    // Also ends when the phone that owns this is dropped.
                    _ = &mut stopped => break,
                    open = stream.discard_one() => {
                        if !open {
                            return;
                        }
                        seen.send_replace(Instant::now());
                    }
                }
            }
            stream.stop().await;
        });
        Self {
            stop,
            last_packet,
            task,
        }
    }

    fn is_live(&self) -> bool {
        !self.task.is_finished() && self.last_packet.borrow().elapsed() < STREAM_TIMEOUT
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        let _ = timeout(Duration::from_secs(3), self.task).await;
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

/// Processes marked as in front, or `None` when no process carries such a mark.
/// The exact name of the field has not been confirmed on a phone, so any yes-or-no
/// field about the foreground is taken, and none at all means unclear.
fn processes_in_front(list: &[Dictionary]) -> Option<Vec<(u64, String)>> {
    let mark = |p: &Dictionary| {
        p.iter()
            .find(|(key, _)| key.to_lowercase().contains("foreground"))
            .and_then(|(_, value)| value.as_boolean())
    };
    list.iter().any(|p| mark(p).is_some()).then(|| {
        list.iter()
            .filter(|p| mark(p) == Some(true))
            .map(|p| {
                let pid = p.get("pid").and_then(Value::as_unsigned_integer);
                let name = p.get("name").and_then(Value::as_string);
                (pid.unwrap_or(0), name.unwrap_or("").to_owned())
            })
            .collect()
    })
}

fn field_names(list: &[Dictionary]) -> Vec<String> {
    let mut names: Vec<String> = list.iter().flat_map(|p| p.keys().cloned()).collect();
    names.sort();
    names.dedup();
    names
}

/// Turn a file URL or a path into a path that can be compared.
fn plain_path(url: &str) -> String {
    let path = url.strip_prefix("file://").unwrap_or(url).as_bytes();
    let mut out = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        let hex = path
            .get(i + 1..i + 3)
            .filter(|_| path[i] == b'%')
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(path[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    let path = String::from_utf8_lossy(&out);
    let path = path.trim_end_matches('/');
    path.strip_prefix("/private").unwrap_or(path).to_owned()
}

fn is_inside(program: &str, app: &str) -> bool {
    !app.is_empty()
        && program
            .strip_prefix(app)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u64, name: &str, front: Option<bool>) -> Dictionary {
        let mut p = Dictionary::new();
        p.insert("pid".into(), pid.into());
        p.insert("name".into(), name.into());
        if let Some(front) = front {
            p.insert("isForeground".into(), front.into());
        }
        p
    }

    #[test]
    fn only_marked_processes_are_in_front() {
        let list = [
            process(1, "SpringBoard", Some(true)),
            process(2, "Calculator", Some(true)),
            process(3, "Clock", Some(false)),
            process(4, "launchd", None),
        ];
        let names: Vec<String> = processes_in_front(&list)
            .unwrap()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(names, ["SpringBoard", "Calculator"]);
        assert_eq!(processes_in_front(&[process(1, "a", None)]), None);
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
    fn a_program_belongs_to_the_app_around_it() {
        let app = plain_path("/private/var/containers/Bundle/Application/X/My App.app/");
        let program = "file:///private/var/containers/Bundle/Application/X/My%20App.app/My%20App";
        assert!(is_inside(&plain_path(program), &app));
        assert!(!is_inside(
            "/Applications/Clock.appendix/x",
            "/Applications/Clock.app"
        ));
        assert_eq!(plain_path("/a%"), "/a%");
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
