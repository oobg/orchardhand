//! Find out what a real iPhone does when it is turned: whether it tells so on its own, when
//! the video changes its size, and where a touch lands in landscape.
//!
//! ```sh
//! OHAND_HOST=<Tailscale address> OHAND_PAIRING_FILE=<file> cargo run --example turn
//! ```
//!
//! Follow the prompts. The trial opens Calculator and presses at
//! most four of its keys, each once, and only while the Calculator is in front. After a press
//! that did not surely arrive, it presses nothing more. It saves pictures of the Calculator
//! with a cross at each target. Compare the pictures before pressing Enter to delete them.
//! On error the trial deletes the pictures immediately. It never reads another
//! app, and never prints its name. Stop every other `ohand` first, with `ohand stop` and by
//! ending `ohand serve`.
//!
//! `OHAND_NOTICES=<name>,<name>` listens for more notices of iOS.

use std::{
    error::Error,
    io,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use idevice::{
    ReadWrite, RsdService,
    springboardservices::{InterfaceOrientation, SpringBoardServicesClient},
};
use orchardhand::{
    control::{
        Connect, Control, Expect, Front, Go, Launch, Limits, Outcome, Press, Services, ShotId, Tap,
        Target, Wait,
        iphone::Tailscale,
        tree::{Kind, Orientation, Read, Tree},
        watching::Viewer,
    },
    phone::Point,
};
use plist::{Dictionary, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{broadcast::error::RecvError, mpsc},
    time::{Instant, sleep, timeout, timeout_at},
};

type Failure = Box<dyn Error + Send + Sync>;

const APP: &str = "com.apple.calculator";
const MOST_TAPS: usize = 4;
const WAIT: Duration = Duration::from_secs(30);
/// How long somebody has to do what it says.
const TIME_TO_TURN: Duration = Duration::from_secs(25);
/// How long it goes on listening after the first change.
const AFTER: Duration = Duration::from_secs(4);
const NOTICES: &str = "com.apple.mobile.notification_proxy.shim.remote";
/// iOS documents none, so these are guesses.
const NAMES: [&str; 5] = [
    "com.apple.backboardd.rawOrientation",
    "com.apple.backboardd.orientation",
    "com.apple.springboard.orientation",
    "com.apple.springboard.rawOrientation",
    "com.apple.springboard.interfaceOrientation",
];
/// Shows that notices arrive at all.
const OWN_NAME: &str = "orchardhand.example.turn";
const LARGEST_NOTICE: usize = 1 << 20;

fn main() {
    // Without optimization, the default of 2 MB is too small to connect.
    let ran = tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
        .expect("cannot start")
        .block_on(start());
    if let Err(why) = ran {
        eprintln!("{why}");
        std::process::exit(1);
    }
}

async fn start() -> Result<(), Failure> {
    let (Ok(host), Ok(pairing)) = (
        std::env::var("OHAND_HOST"),
        std::env::var("OHAND_PAIRING_FILE"),
    ) else {
        return Err("Set OHAND_HOST and OHAND_PAIRING_FILE.".into());
    };
    let host: IpAddr = host
        .parse()
        .map_err(|_| "OHAND_HOST is not an IP address")?;
    let folder = std::env::temp_dir().join(format!("ohand-turn-{}", std::process::id()));
    std::fs::create_dir(&folder)?;
    let phone = Tailscale::new(host, pairing.into());
    let services = phone.services();
    let control = Control::start(phone, Limits::default());
    println!("Ctrl-C stops it at any time.");
    let ran = tokio::select! {
        ran = run(&control, services, &folder) => ran,
        _ = tokio::signal::ctrl_c() => Err("stopped".into()),
    };
    control.close().await;
    if ran.is_err() {
        eprintln!("Stopped. Return Home by hand and restore rotation lock.");
    } else if std::fs::read_dir(&folder)?.next().is_some() {
        println!(
            "Compare the pictures in {}. Press Enter to delete them.",
            folder.display()
        );
        let _ = io::stdin().read_line(&mut String::new());
    }
    std::fs::remove_dir_all(folder)?;
    ran
}

async fn run(control: &Control, services: Option<Services>, folder: &Path) -> Result<(), Failure> {
    let app = Launch {
        app: APP.into(),
        ..Launch::default()
    };
    let opened = timeout(WAIT, control.open(app))
        .await
        .map_err(|_| "the iPhone did not answer")?;
    if opened.outcome != Outcome::Sent {
        let why = opened.reason.map(|why| kind_of(&why));
        return Err(format!("the Calculator did not open: {why:?}").into());
    }

    let (tx, events) = mpsc::unbounded_channel();
    let mut log = Log::new(events);
    match services {
        Some(services) => {
            tokio::spawn(ask_orientation(services.clone(), tx.clone()));
            tokio::spawn(hear(services, tx.clone()));
        }
        None => println!("This connection has no other services."),
    }
    match control.watch() {
        Some(viewer) => drop(tokio::spawn(measure(viewer, tx.clone()))),
        None => println!("This connection has no video."),
    }
    let mut told = control.events();
    tokio::spawn(async move {
        while let Some(event) = told.next().await {
            // Only its type, because the rest may name an app.
            let event = serde_json::to_value(&event).unwrap_or_default();
            let kind = event["type"].as_str().unwrap_or("unknown").to_owned();
            if tx.send(Event::now(What::Ohand(kind))).is_err() {
                break;
            }
        }
    });

    let mut phone = Real {
        control,
        folder,
        shot: None,
        pictures: 0,
    };
    let mut taps = Taps::default();
    println!("\nHold the iPhone upright, with rotation lock off. Press C until it shows 0.");
    if !taps.starts_at_zero(&mut phone, WAIT).await? {
        println!("  It does not surely show 0, so this presses nothing.");
    }
    println!("{}", log.window(Duration::from_secs(3), AFTER).await);
    facts(&mut phone).await?;
    for side in ["LEFT", "RIGHT"] {
        println!("\nTurn the iPhone with its top to the {side}, and keep it there.");
        let turn = log.window(TIME_TO_TURN, AFTER).await;
        println!("{turn}");
        if turn.is_empty() {
            println!("  Nothing changed. Is rotation lock off? No presses here.");
        } else {
            facts(&mut phone).await?;
            taps.two(&mut phone).await?;
        }
        println!("\nTurn it upright.");
        println!("{}", log.window(TIME_TO_TURN, AFTER).await);
    }
    for (what, most) in [
        ("Turn it upside down.", 10),
        ("Turn it upright.", 10),
        (
            "Turn rotation lock on, then turn the top to the left. No value should change.",
            25,
        ),
    ] {
        println!("\n{what}");
        println!("{}", log.window(Duration::from_secs(most), AFTER).await);
    }
    println!("Hold it upright again.");
    sleep(AFTER).await;
    phone.look().await?;
    let home = timeout(WAIT, control.go(Go::Home, vec![]))
        .await
        .map_err(|_| "no answer going Home")?;
    if home.outcome != Outcome::Sent {
        return Err("could not go Home".into());
    }
    println!("Open a preselected landscape app by hand. No more input will be sent.");
    println!("{}", log.window(Duration::from_secs(30), AFTER).await);
    println!("Return Home by hand and restore rotation lock.");
    Ok(())
}

/// Only which error it was, because its text could name an app.
fn kind_of(why: &impl std::fmt::Debug) -> String {
    let why = format!("{why:?}");
    let end = why.find(|c: char| !c.is_ascii_alphanumeric());
    why[..end.unwrap_or(why.len())].into()
}

async fn facts(phone: &mut impl Phone) -> Result<(), String> {
    let look = phone.look().await?;
    println!(
        "  reading: {:?}, {} x {}",
        look.turned, look.width, look.height
    );
    if look.display.as_deref() == Some("0") {
        let (width, height) = phone.picture(None).await?;
        println!("  picture: {width} x {height}");
    }
    Ok(())
}

// What changes while it is turned.

#[derive(Debug, Clone, PartialEq)]
enum What {
    /// The number of iOS.
    Turned(u8),
    Video(u32, u32),
    /// The video says that it has to be shown turned, in 65536ths of a full turn.
    ShownTurned(u16),
    Notice(String),
    Ohand(String),
    Ended(&'static str, String),
}

#[derive(Debug, Clone)]
struct Event {
    at: Instant,
    what: What,
}

impl Event {
    fn now(what: What) -> Self {
        let at = Instant::now();
        Self { at, what }
    }
}

struct Log {
    events: mpsc::UnboundedReceiver<Event>,
    turned: Option<u8>,
    video: Option<(u32, u32)>,
}

struct Window {
    lines: Vec<String>,
    /// Whether the orientation or the size of the video became another one.
    has_turned: bool,
}

impl Window {
    fn is_empty(&self) -> bool {
        !self.has_turned
    }
}

impl std::fmt::Display for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.lines.is_empty() {
            return f.write_str("  nothing came");
        }
        f.write_str(&self.lines.join("\n"))
    }
}

impl Log {
    fn new(events: mpsc::UnboundedReceiver<Event>) -> Self {
        Self {
            events,
            turned: None,
            video: None,
        }
    }

    /// Listens until something turned and `after` has passed, or for `most`.
    async fn window(&mut self, most: Duration, after: Duration) -> Window {
        let mut until = Instant::now() + most;
        let mut events: Vec<(Event, String)> = Vec::new();
        let mut turned_at = None;
        while let Ok(Some(event)) = timeout_at(until, self.events.recv()).await {
            let (is_turn, line) = self.line(&event.what);
            if is_turn && turned_at.is_none() {
                turned_at = Some(event.at);
                until = Instant::now() + after;
            }
            events.push((event, line));
        }
        // They come over several connections.
        events.sort_by_key(|(event, _)| event.at);
        let zero = turned_at.or(events.first().map(|(event, _)| event.at));
        let lines = events.iter().map(|(event, line)| {
            let zero = zero.unwrap_or(event.at);
            let seconds = match event.at.checked_duration_since(zero) {
                Some(later) => later.as_secs_f64(),
                None => -zero.duration_since(event.at).as_secs_f64(),
            };
            format!("  {seconds:+7.2} s  {line}")
        });
        Window {
            lines: lines.collect(),
            has_turned: turned_at.is_some(),
        }
    }

    fn line(&mut self, what: &What) -> (bool, String) {
        match what {
            What::Turned(now) => {
                let before = self.turned.replace(*now);
                let is_turn = before.is_some_and(|before| before != *now);
                (is_turn, format!("orientation {before:?} -> {now}"))
            }
            What::Video(width, height) => {
                let before = self.video.replace((*width, *height));
                let is_turn = before.is_some_and(|before| before != (*width, *height));
                (is_turn, format!("video {before:?} -> {width} x {height}"))
            }
            What::ShownTurned(by) => {
                let degrees = f64::from(*by) * 360.0 / 65536.0;
                (false, format!("video is to be shown turned by {degrees}°"))
            }
            What::Notice(name) => (false, format!("notice {name}")),
            What::Ohand(kind) => (false, format!("event of ohand: {kind}")),
            What::Ended(which, why) => (false, format!("{which} ended: {why}")),
        }
    }
}

type Events = mpsc::UnboundedSender<Event>;

/// The orientation can only be asked for. So a change is seen up to one round late.
async fn ask_orientation(services: Services, events: Events) {
    let why = match ask_again_and_again(services, &events).await {
        Ok(()) => return,
        Err(why) => kind_of(&why),
    };
    let _ = events.send(Event::now(What::Ended("orientation", why)));
}

async fn ask_again_and_again(services: Services, events: &Events) -> Result<(), io::Error> {
    let name = SpringBoardServicesClient::rsd_service_name();
    let name: &'static str = String::leak(name.into_owned());
    let late = |_| io::Error::from(io::ErrorKind::TimedOut);
    let stream = timeout(WAIT, services(name)).await.map_err(late)?;
    let stream = stream.map_err(|_| io::ErrorKind::ConnectionRefused)?;
    let client = SpringBoardServicesClient::from_stream(stream);
    let client = timeout(WAIT, client).await.map_err(late)?;
    let mut client = client.map_err(|_| io::ErrorKind::ConnectionRefused)?;
    let (mut last, mut slowest) = (None, Duration::ZERO);
    loop {
        let asked = Instant::now();
        let answer = timeout(WAIT, client.get_interface_orientation()).await;
        let now = match answer.map_err(late)?.map_err(|_| io::ErrorKind::Other)? {
            InterfaceOrientation::Portrait => 1,
            InterfaceOrientation::PortraitUpsideDown => 2,
            InterfaceOrientation::LandscapeRight => 3,
            InterfaceOrientation::LandscapeLeft => 4,
            InterfaceOrientation::Unknown => 0,
        };
        slowest = slowest.max(asked.elapsed());
        if last.replace(now) != Some(now) {
            println!("  (slowest answer about the orientation: {slowest:?})");
            slowest = Duration::ZERO;
            if events.send(Event::now(What::Turned(now))).is_err() {
                return Ok(());
            }
        }
        sleep(Duration::from_millis(100)).await;
    }
}

async fn hear(services: Services, events: Events) {
    let more = std::env::var("OHAND_NOTICES").unwrap_or_default();
    let more = more.split(',').map(str::trim).filter(|n| !n.is_empty());
    let names: Vec<String> = NAMES
        .into_iter()
        .chain(more)
        .chain([OWN_NAME])
        .map(Into::into)
        .collect();
    let heard = async {
        let opening = timeout(WAIT, services(NOTICES)).await;
        let stream = opening.map_err(|_| io::ErrorKind::TimedOut)?;
        let stream = stream.map_err(|_| io::ErrorKind::ConnectionRefused)?;
        listen(stream, &names, &events).await
    };
    if let Err(why) = heard.await {
        let why = kind_of(&why.kind());
        let _ = events.send(Event::now(What::Ended("notices", why)));
    }
}

/// Listens for `names`, and posts [`OWN_NAME`] once.
async fn listen(
    mut stream: Box<dyn ReadWrite>,
    names: &[String],
    events: &Events,
) -> io::Result<()> {
    let hello = [
        ("Label", "ohand"),
        ("ProtocolVersion", "2"),
        ("Request", "RSDCheckin"),
    ];
    send(&mut stream, &hello).await?;
    for _ in 0..2 {
        let answer = timeout(WAIT, receive(&mut stream)).await;
        if answer
            .map_err(|_| io::ErrorKind::TimedOut)??
            .contains_key("Error")
        {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
    }
    for name in names {
        let ask = [("Command", "ObserveNotification"), ("Name", name)];
        send(&mut stream, &ask).await?;
    }
    let post = [("Command", "PostNotification"), ("Name", OWN_NAME)];
    send(&mut stream, &post).await?;
    loop {
        let notice = receive(&mut stream).await?;
        let text = |key| notice.get(key).and_then(Value::as_string);
        let what = match (text("Command"), text("Name")) {
            // Nothing that was not asked for is printed.
            (Some("RelayNotification"), Some(name)) if names.iter().any(|n| n == name) => {
                What::Notice(name.into())
            }
            (Some("ProxyDeath"), _) => return Err(io::ErrorKind::ConnectionAborted.into()),
            _ => continue,
        };
        if events.send(Event::now(what)).is_err() {
            return Ok(());
        }
    }
}

async fn send(stream: &mut Box<dyn ReadWrite>, message: &[(&str, &str)]) -> io::Result<()> {
    let message = message
        .iter()
        .map(|(k, v)| (k.to_string(), Value::from(*v)));
    let message: Dictionary = message.collect();
    let mut text = Vec::new();
    plist::to_writer_xml(&mut text, &message).map_err(io::Error::other)?;
    let length = (text.len() as u32).to_be_bytes();
    stream.write_all(&[&length[..], &text].concat()).await?;
    stream.flush().await
}

async fn receive(stream: &mut Box<dyn ReadWrite>) -> io::Result<Dictionary> {
    let length = stream.read_u32().await? as usize;
    if length > LARGEST_NOTICE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut message = vec![0; length];
    stream.read_exact(&mut message).await?;
    plist::from_bytes(&message).map_err(io::Error::other)
}

/// Looks only at the sizes in the video, and never at a picture of it.
async fn measure(mut viewer: Viewer, events: Events) {
    let (mut size, mut shown) = (None, None);
    loop {
        let frame = match viewer.frames.recv().await {
            Ok(frame) => frame,
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => break,
        };
        for unit in units(&frame.data) {
            let what = match unit.first().map(|first| first >> 1 & 0x3f) {
                Some(33) => match size_of(unit) {
                    Some(now) if size.replace(now) != Some(now) => What::Video(now.0, now.1),
                    _ => continue,
                },
                Some(39) => match shown_turned(unit) {
                    Some(now) if shown.replace(now) != Some(now) => What::ShownTurned(now),
                    _ => continue,
                },
                _ => continue,
            };
            let at = frame.came;
            if events.send(Event { at, what }).is_err() {
                return;
            }
        }
    }
    let why = "closed".into();
    let _ = events.send(Event::now(What::Ended("video", why)));
}

/// The parts of an H.265 stream between its start codes.
fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts: Vec<usize> = (data.windows(3).enumerate())
        .filter(|(_, code)| code == &[0, 0, 1])
        .map(|(at, _)| at)
        .collect();
    starts.push(data.len());
    (0..starts.len() - 1).map(move |i| &data[starts[i] + 3..starts[i + 1]])
}

struct Bits {
    data: Vec<u8>,
    at: usize,
}

impl Bits {
    /// What is in a unit, after the two bytes of its header.
    fn of(unit: &[u8]) -> Self {
        let mut data = Vec::new();
        let mut zeros = 0;
        for &byte in unit.iter().skip(2) {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            data.push(byte);
        }
        Self { data, at: 0 }
    }

    fn read(&mut self, count: usize) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8)?;
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn skip(&mut self, count: usize) {
        self.at += count;
    }

    fn golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.read(zeros)?)
    }
}

/// The size of the video in a sequence parameter set, without what is cut off.
fn size_of(unit: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::of(unit);
    bits.skip(4);
    let layers = bits.read(3)? as usize;
    bits.skip(1);
    // The profile and the level, also of every layer below.
    bits.skip(88 + 8);
    let mut below = Vec::new();
    for _ in 0..layers {
        below.push((bits.read(1)?, bits.read(1)?));
    }
    if layers > 0 {
        bits.skip(2 * (8 - layers));
    }
    for (has_profile, has_level) in below {
        bits.skip(88 * has_profile as usize + 8 * has_level as usize);
    }
    bits.golomb()?;
    let chroma = bits.golomb()?;
    if chroma == 3 {
        bits.skip(1);
    }
    let (mut width, mut height) = (bits.golomb()?, bits.golomb()?);
    if bits.read(1)? == 1 {
        let (across, down) = match chroma {
            1 => (2, 2),
            2 => (2, 1),
            _ => (1, 1),
        };
        let mut cut = || bits.golomb()?.checked_add(bits.golomb()?);
        width = width.checked_sub(cut()?.checked_mul(across)?)?;
        height = height.checked_sub(cut()?.checked_mul(down)?)?;
    }
    Some((width, height))
}

/// What a message in the video says about how to show it, if it has one.
fn shown_turned(unit: &[u8]) -> Option<u16> {
    let mut bits = Bits::of(unit);
    loop {
        let mut number = || {
            let mut sum = 0;
            loop {
                let byte = bits.read(8)?;
                sum += byte;
                if byte != 255 {
                    return Some(sum);
                }
            }
        };
        let (kind, length) = (number()?, number()?);
        if kind == 47 {
            let is_cancelled = bits.read(1)? == 1;
            if is_cancelled {
                return Some(0);
            }
            bits.skip(2);
            return u16::try_from(bits.read(16)?).ok();
        }
        bits.skip(8 * length as usize);
    }
}

// Where a touch lands.

/// Everything goes through this, so that it can be tried without an iPhone.
trait Phone {
    /// Only if the Calculator was in front before and after it.
    async fn look(&mut self) -> Result<Look, String>;
    /// Its size. With a place, a cross is there in the saved one. The next tap goes to what
    /// it shows.
    async fn picture(&mut self, cross: Option<(f64, f64)>) -> Result<(u32, u32), String>;
    /// `Err` when not all of it surely arrived.
    async fn tap(&mut self, at: (f64, f64)) -> Result<(), String>;
}

struct Real<'a> {
    control: &'a Control,
    folder: &'a Path,
    shot: Option<ShotId>,
    pictures: usize,
}

impl Phone for Real<'_> {
    async fn look(&mut self) -> Result<Look, String> {
        // Nothing of another app is even read.
        match timeout(WAIT, self.control.front()).await {
            Ok(Ok(Front::App(app))) if app == APP => {}
            Ok(Ok(_)) => return Err("the Calculator is not in front".into()),
            Ok(Err(why)) => return Err(kind_of(&why)),
            Err(_) => return Err("no answer".into()),
        }
        let tree = timeout(WAIT, self.control.read_tree(Read::default())).await;
        let tree = tree.map_err(|_| "no answer")?;
        Look::of(&tree.map_err(|why| kind_of(&why))?)
    }

    async fn picture(&mut self, cross: Option<(f64, f64)>) -> Result<(u32, u32), String> {
        self.shot = None;
        let front = Front::App(APP.into());
        match timeout(WAIT, self.control.front()).await {
            Ok(Ok(now)) if now == front => {}
            _ => return Err("the Calculator is not surely in front".into()),
        }
        let shot = timeout(WAIT, self.control.capture_of(front)).await;
        let shot = shot.map_err(|_| "no answer")?;
        let shot = shot.map_err(|why| kind_of(&why))?;
        let (png, size) = crossed(&shot.png, cross).map_err(|_| "it cannot be decoded")?;
        self.pictures += 1;
        let file: PathBuf = self.folder.join(format!("{}.png", self.pictures));
        std::fs::write(file, png).map_err(|_| "it cannot be saved")?;
        println!("  saved {}.png", self.pictures);
        self.shot = Some(shot.id);
        Ok(size)
    }

    async fn tap(&mut self, (x, y): (f64, f64)) -> Result<(), String> {
        let point = Point::new(x, y).map_err(|_| "off screen")?;
        let tap = Tap {
            expect: Some(Expect::App(APP.into())),
            seen: self.shot.take(),
            target: Target::Point(point),
            press: Press::Once,
            wait: Wait::Settled,
        };
        let report = timeout(WAIT, self.control.tap(tap)).await;
        let report = report.map_err(|_| "Unknown, no answer")?;
        match report.outcome {
            Outcome::Sent => Ok(()),
            outcome => {
                let why = report.reason.map(|why| kind_of(&why));
                Err(format!("{outcome:?}, {why:?}"))
            }
        }
    }
}

/// The same picture with a cross at a place, in fractions of it.
fn crossed(png: &[u8], cross: Option<(f64, f64)>) -> Result<(Vec<u8>, (u32, u32)), Failure> {
    let mut decoder = png::Decoder::new(io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("too large")?];
    let info = reader.next_frame(&mut pixels)?;
    let (width, height) = (info.width as usize, info.height as usize);
    let step = info.color_type.samples();
    if let Some((x, y)) = cross {
        let (x, y) = (x * width as f64, y * height as f64);
        let arm = width.min(height) as f64 / 16.0;
        for row in 0..height {
            for column in 0..width {
                let across = (column as f64 - x).abs();
                let down = (row as f64 - y).abs();
                if across.min(down) < 2.0 && across.max(down) < arm {
                    let at = row * info.line_size + column * step;
                    // Red, or white without colors.
                    pixels[at] = 255;
                    if step >= 3 {
                        pixels[at + 1..at + 3].fill(0);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, info.width, info.height);
    encoder.set_color(info.color_type);
    encoder.set_depth(info.bit_depth);
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok((out, (info.width, info.height)))
}

#[derive(Debug, Clone, PartialEq)]
struct Part {
    name: String,
    kind: Kind,
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl Part {
    fn has(&self, x: f64, y: f64) -> bool {
        let across = self.left..self.left + self.width;
        let down = self.top..self.top + self.height;
        across.contains(&x) && down.contains(&y)
    }

    fn middle(&self) -> (f64, f64) {
        (self.left + self.width / 2.0, self.top + self.height / 2.0)
    }

    fn bottom(&self) -> f64 {
        self.top + self.height
    }
}

/// What the Calculator shows.
#[derive(Debug, Clone)]
struct Look {
    turned: Option<Orientation>,
    width: f64,
    height: f64,
    /// Everything but the display and plain texts.
    parts: Vec<Part>,
    display: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Landing {
    Key(String),
    Nothing,
}

type Way = fn(f64, f64) -> (f64, f64);

/// Where a touch could land in the turned screen, by how the iPhone counts.
const WAYS: [(&str, Way); 4] = [
    ("as sent", |x, y| (x, y)),
    ("a quarter turn to the left", |x, y| (y, 1.0 - x)),
    ("a quarter turn to the right", |x, y| (1.0 - y, x)),
    ("half a turn", |x, y| (1.0 - x, 1.0 - y)),
];

#[derive(Debug, Clone, PartialEq)]
struct Aim {
    digit: String,
    at: (f64, f64),
    landings: Vec<Landing>,
}

impl Look {
    fn of(tree: &Tree) -> Result<Self, String> {
        if tree.front != Some(Front::App(APP.into())) {
            return Err("the Calculator was not in front all the time".into());
        }
        if !tree.complete {
            return Err("the reading is not complete".into());
        }
        let (Some(width), Some(height)) = (tree.screen.width, tree.screen.height) else {
            return Err("the reading has no size".into());
        };
        let mut look = Self {
            turned: tree.screen.orientation,
            width,
            height,
            parts: Vec::new(),
            display: None,
        };
        for element in &tree.elements {
            if let Some(shown) = element.identifier.as_deref().and_then(number_in) {
                look.display = Some(shown);
                continue;
            }
            if matches!(element.kind, Kind::Text | Kind::Heading) {
                continue;
            }
            let Some(frame) = element.frame else {
                return Err("something in the reading has no place".into());
            };
            // Whatever is around everything is not what a touch reaches.
            if frame.width * frame.height > width * height * 0.4 {
                continue;
            }
            look.parts.push(Part {
                name: element.name.clone().unwrap_or_default(),
                kind: element.kind,
                left: frame.x,
                top: frame.y,
                width: frame.width,
                height: frame.height,
            });
        }
        Ok(look)
    }

    fn is_landscape(&self) -> bool {
        let turned = [
            Some(Orientation::LandscapeLeft),
            Some(Orientation::LandscapeRight),
        ];
        turned.contains(&self.turned) && self.width > self.height
    }

    /// The one key with this digit.
    fn digit(&self, digit: &str) -> Option<&Part> {
        let mut same = self.parts.iter().filter(|part| part.name == digit);
        let one = same.next().filter(|part| is_key(part))?;
        same.next().is_none().then_some(one)
    }

    /// Whether pressing it only changes the number on the display. The keys for the memory,
    /// the history and the other calculators are somewhere else.
    fn is_harmless(&self, part: &Part) -> bool {
        let (Some(seven), Some(one), Some(zero)) =
            (self.digit("7"), self.digit("1"), self.digit("0"))
        else {
            return false;
        };
        let name = part.name.to_lowercase();
        let is_memory = ["mc", "mr", "m+", "m-", "m−"].contains(&name.as_str())
            || ["memory", "메모리"].iter().any(|word| name.contains(word));
        if !is_key(part) || name.trim().is_empty() || is_memory {
            return false;
        }
        let (x, y) = part.middle();
        let row_above = seven.top - 1.6 * seven.height..seven.top;
        (seven.top..one.bottom()).contains(&y)
            || row_above.contains(&y) && x >= seven.left
            || (zero.top..zero.bottom()).contains(&y) && x >= zero.left
    }

    /// `None` when a touch there could do anything else, or when it is not clear.
    fn landing(&self, (x, y): (f64, f64)) -> Option<Landing> {
        if !(0.08..=0.92).contains(&x) || !(0.15..=0.95).contains(&y) {
            return None;
        }
        let (x, y) = (x * self.width, y * self.height);
        let around = [(0.0, 0.0), (-8.0, 0.0), (8.0, 0.0), (0.0, -8.0), (0.0, 8.0)];
        let mut found = around.iter().map(|(right, down)| {
            let mut there = self.parts.iter().filter(|p| p.has(x + right, y + down));
            match (there.next(), there.next()) {
                (None, _) => Some(Landing::Nothing),
                (Some(part), None) if self.is_harmless(part) => {
                    Some(Landing::Key(part.name.clone()))
                }
                _ => None,
            }
        });
        let first = found.next()??;
        found
            .all(|other| other.as_ref() == Some(&first))
            .then_some(first)
    }

    fn aim(&self, digit: &str) -> Option<Aim> {
        let key = self.digit(digit)?;
        // The middle first.
        let steps = [0.5, 0.4, 0.6, 0.3, 0.7, 0.2, 0.8];
        let places = steps.iter().flat_map(|x| steps.iter().map(move |y| (x, y)));
        places.into_iter().find_map(|(x, y)| {
            let at = (
                (key.left + key.width * x) / self.width,
                (key.top + key.height * y) / self.height,
            );
            let landings = WAYS.iter().map(|(_, way)| self.landing(way(at.0, at.1)));
            let landings: Vec<_> = landings.collect::<Option<_>>()?;
            let own = Landing::Key(digit.into());
            let is_clear = landings[0] == own && !landings[1..].contains(&own);
            is_clear.then(|| Aim {
                digit: digit.into(),
                at,
                landings,
            })
        })
    }

    /// Up to two keys far from each other.
    fn aims(&self) -> Vec<Aim> {
        let all: Vec<Aim> = (0..10)
            .filter_map(|n: u8| self.aim(&n.to_string()))
            .collect();
        let apart = |a: &Aim, b: &Aim| {
            let across = (a.at.0 - b.at.0) * self.width;
            across.hypot((a.at.1 - b.at.1) * self.height)
        };
        let pairs = (all.iter().enumerate())
            .flat_map(|(i, a)| all[i + 1..].iter().map(move |b| [a.clone(), b.clone()]));
        let farthest = pairs.max_by(|[a, b], [c, d]| apart(a, b).total_cmp(&apart(c, d)));
        farthest.map_or(all.clone(), Vec::from)
    }

    /// Why there is nothing to press. Only counts and sizes.
    fn layout(&self) -> String {
        let digits = (0..10).filter_map(|n: u8| self.digit(&n.to_string()));
        let digits: Vec<_> = digits.collect();
        let least = |of: fn(&Part) -> f64| digits.iter().map(|p| of(p)).fold(f64::MAX, f64::min);
        let most = |of: fn(&Part) -> f64| digits.iter().map(|p| of(p)).fold(0.0, f64::max);
        format!(
            "{:?}, {} x {}, {} parts, {} digits, from ({:.0}, {:.0}) to ({:.0}, {:.0})",
            self.turned,
            self.width,
            self.height,
            self.parts.len(),
            digits.len(),
            least(|p| p.left),
            least(|p| p.top),
            most(|p| p.left + p.width),
            most(Part::bottom),
        )
    }
}

fn is_key(part: &Part) -> bool {
    matches!(part.kind, Kind::Button | Kind::Key)
}

/// The Calculator has the number on its display only in an identifier.
fn number_in(identifier: &str) -> Option<String> {
    let (_, number) = identifier.split_once("value:")?;
    let number = number.split(';').next().unwrap_or_default();
    // Without separators and marks that nobody sees.
    let is_shown = |c: &char| c.is_ascii_graphic() && *c != ',' || c.is_alphabetic();
    Some(number.chars().filter(is_shown).collect())
}

#[derive(Default)]
struct Taps {
    sent: usize,
    /// What the display has to show before the next one. `None` when nothing may be pressed
    /// any more. Never print the actual display.
    display: Option<String>,
}

impl Taps {
    async fn starts_at_zero(
        &mut self,
        phone: &mut impl Phone,
        most: Duration,
    ) -> Result<bool, String> {
        let until = Instant::now() + most;
        loop {
            let display = phone.look().await?.display;
            if display.as_deref() == Some("0") {
                self.display = display;
                return Ok(true);
            }
            if Instant::now() >= until {
                return Ok(false);
            }
            sleep(Duration::from_secs(1)).await;
        }
    }

    async fn two(&mut self, phone: &mut impl Phone) -> Result<(), String> {
        if let Some(display) = self.display.take() {
            self.display = Some(self.try_two(phone, display).await?);
        }
        Ok(())
    }

    async fn try_two(
        &mut self,
        phone: &mut impl Phone,
        mut display: String,
    ) -> Result<String, String> {
        let first = phone.look().await?;
        if !first.is_landscape() {
            return Err(format!("this is not landscape: {}", first.layout()));
        }
        let aims = first.aims();
        if aims.is_empty() {
            // Another direction may still have one.
            println!("  No key is safe to press here: {}", first.layout());
            return Ok(display);
        }
        for aim in aims {
            let now = phone.look().await?;
            if now.turned != first.turned
                || now.width != first.width
                || now.height != first.height
                || now.aim(&aim.digit).as_ref() != Some(&aim)
            {
                return Err("the keys are not the same any more".into());
            }
            match now.display {
                Some(shown) if shown == display || shown == "0" => display = shown,
                _ => return Err("the display shows something else".into()),
            }
            let (width, height) = phone.picture(Some(aim.at)).await?;
            if self.sent >= MOST_TAPS {
                return Err("that was all".into());
            }
            self.sent += 1;
            println!(
                "  press {}: the key {}, at ({:.3}, {:.3}) of a reading of {} x {}, and the same of \
                 a picture of {width} x {height}",
                self.sent, aim.digit, aim.at.0, aim.at.1, now.width, now.height
            );
            for ((way, _), landing) in WAYS.iter().zip(&aim.landings) {
                let where_to = match landing {
                    Landing::Key(key) if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() => {
                        key
                    }
                    Landing::Key(_) => "another key",
                    Landing::Nothing => "empty space",
                };
                println!("    if it lands {way}: {where_to}");
            }
            phone.tap(aim.at).await?;
            let after = phone.look().await?;
            let after = after.display.ok_or("the display cannot be read")?;
            println!("    display change: {}", aim.landed(&display, &after));
            phone.picture(None).await?;
            display = after;
        }
        Ok(display)
    }
}

impl Aim {
    fn landed(&self, before: &str, after: &str) -> String {
        let before = if before == "0" { "" } else { before };
        if before == after || before.is_empty() && after == "0" {
            return "nothing changed there".into();
        }
        let ways = WAYS.iter().zip(&self.landings);
        let mut ways = ways.filter(|(_, landing)| match landing {
            Landing::Key(key) => key.len() == 1 && after == format!("{before}{key}"),
            Landing::Nothing => false,
        });
        match ways.next() {
            Some(((way, _), _)) => format!("it landed {way}"),
            None => "it landed on another key, see the picture".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// About how the Calculator looks in landscape: ten keys in a row, digits at the right.
    fn landscape() -> Look {
        let names = [
            "( ) mc m+ m- mr AC +/- % ÷",
            "2nd x² x³ xʸ eˣ 10ˣ 7 8 9 ×",
            "1/x √ ∛ ʸ√ ln log 4 5 6 −",
            "x! sin cos tan e EE 1 2 3 +",
            "Mode Rand sinh cosh tanh π 0 0 . =",
        ];
        let mut parts: Vec<Part> = Vec::new();
        for (row, names) in names.iter().enumerate() {
            for (column, name) in names.split(' ').enumerate() {
                if let Some(zero) = parts.last_mut().filter(|p| p.name == name) {
                    zero.width += 72.0;
                    continue;
                }
                parts.push(Part {
                    name: name.into(),
                    kind: Kind::Button,
                    left: 62.0 + 72.0 * column as f64,
                    top: 112.0 + 52.0 * row as f64,
                    width: 68.0,
                    height: 48.0,
                });
            }
        }
        parts.push(Part {
            name: "History".into(),
            kind: Kind::Button,
            left: 62.0,
            top: 20.0,
            width: 44.0,
            height: 44.0,
        });
        Look {
            turned: Some(Orientation::LandscapeLeft),
            width: 844.0,
            height: 390.0,
            parts,
            display: Some("0".into()),
        }
    }

    struct Pretend {
        look: Look,
        way: Way,
        sent: usize,
        /// Which tap does not surely arrive.
        lost: Option<usize>,
        /// After how many looks another app is in front.
        leaves: Option<usize>,
    }

    impl Pretend {
        fn new(way: usize) -> Self {
            Self {
                look: landscape(),
                way: WAYS[way].1,
                sent: 0,
                lost: None,
                leaves: None,
            }
        }
    }

    impl Phone for Pretend {
        async fn look(&mut self) -> Result<Look, String> {
            match &mut self.leaves {
                Some(0) => return Err("the Calculator is not in front".into()),
                Some(left) => *left -= 1,
                None => {}
            }
            Ok(self.look.clone())
        }

        async fn picture(&mut self, _: Option<(f64, f64)>) -> Result<(u32, u32), String> {
            Ok((2532, 1170))
        }

        async fn tap(&mut self, (x, y): (f64, f64)) -> Result<(), String> {
            self.sent += 1;
            if self.lost == Some(self.sent) {
                return Err("Unknown".into());
            }
            let landing = self.look.landing((self.way)(x, y));
            let landing = landing.expect("somewhere harmless");
            if let Landing::Key(key) = landing {
                let old = self.look.display.take().filter(|old| old != "0");
                self.look.display = Some(old.unwrap_or_default() + &key);
            }
            Ok(())
        }
    }

    async fn started(phone: &mut Pretend) -> Taps {
        let mut taps = Taps::default();
        assert!(taps.starts_at_zero(phone, Duration::ZERO).await.unwrap());
        taps
    }

    #[test]
    fn aims_at_two_keys_that_are_far_apart_and_harmless_either_way() {
        let look = landscape();
        assert!(look.landing((0.5, 0.149)).is_none());
        let aims = look.aims();
        assert_eq!(aims.len(), 2, "{aims:?}");
        let (a, b) = (aims[0].at, aims[1].at);
        assert!(
            (a.0 - b.0).abs() > 0.1 && (a.1 - b.1).abs() > 0.2,
            "{aims:?}"
        );
        for landing in aims.iter().flat_map(|aim| &aim.landings) {
            if let Landing::Key(key) = landing {
                let bad = ["mc", "m+", "m-", "mr", "Mode", "History"];
                assert!(!bad.contains(&key.as_str()), "{aims:?}");
            }
        }
    }

    #[test]
    fn aims_at_nothing_without_every_digit_or_with_something_unknown_around() {
        let mut look = landscape();
        look.parts.retain(|part| part.name != "7");
        assert!(look.aims().is_empty());

        let mut look = landscape();
        let unknown = Part {
            name: String::new(),
            kind: Kind::Unknown,
            left: 0.0,
            top: 0.0,
            width: 844.0,
            height: 390.0,
        };
        look.parts.push(unknown);
        assert!(look.aims().is_empty());
    }

    #[tokio::test]
    async fn presses_at_most_four_times_in_all() {
        for way in 0..WAYS.len() {
            let mut phone = Pretend::new(way);
            let mut taps = started(&mut phone).await;
            for _ in 0..2 {
                taps.two(&mut phone).await.unwrap();
            }
            assert!(taps.two(&mut phone).await.is_err());
            assert_eq!(phone.sent, MOST_TAPS);
        }
    }

    #[tokio::test]
    async fn presses_nothing_after_one_that_did_not_surely_arrive() {
        for lost in [1, 2, 3] {
            let mut phone = Pretend::new(0);
            phone.lost = Some(lost);
            let mut taps = started(&mut phone).await;
            if lost > 2 {
                taps.two(&mut phone).await.unwrap();
            }
            assert!(taps.two(&mut phone).await.is_err());
            taps.two(&mut phone).await.unwrap();
            assert_eq!(phone.sent, lost);
        }
    }

    #[tokio::test]
    async fn presses_nothing_in_another_app_or_upright_or_with_another_number() {
        // The first look is for the 0, two more come before the first press.
        for (looks, sent) in [(1, 0), (2, 0), (3, 1)] {
            let mut phone = Pretend::new(0);
            phone.leaves = Some(looks);
            let mut taps = started(&mut phone).await;
            let _ = taps.two(&mut phone).await;
            phone.leaves = None;
            taps.two(&mut phone).await.unwrap();
            assert_eq!(phone.sent, sent, "after {looks}");
        }

        let mut phone = Pretend::new(0);
        phone.look.turned = Some(Orientation::Portrait);
        let mut taps = started(&mut phone).await;
        let _ = taps.two(&mut phone).await;
        assert_eq!(phone.sent, 0);

        let mut phone = Pretend::new(0);
        phone.look.display = Some("1234".into());
        let mut taps = Taps::default();
        assert!(
            !taps
                .starts_at_zero(&mut phone, Duration::ZERO)
                .await
                .unwrap()
        );
        let _ = taps.two(&mut phone).await;
        assert_eq!(phone.sent, 0);
    }

    #[test]
    fn says_where_it_landed() {
        let aim = &landscape().aims()[0];
        let digit = &aim.digit;
        assert_eq!(aim.landed("0", digit), "it landed as sent");
        assert_eq!(aim.landed("91", &format!("91{digit}")), "it landed as sent");
        assert_eq!(aim.landed("0", "0"), "nothing changed there");
        assert_eq!(aim.landed("91", "91"), "nothing changed there");
        assert!(aim.landed("0", "sin(").contains("another key"));
    }

    #[test]
    fn reads_the_number_on_the_display() {
        assert_eq!(number_in("display;value:56").as_deref(), Some("56"));
        assert_eq!(number_in("value:\u{200e}1,234;x").as_deref(), Some("1234"));
        assert_eq!(number_in("seven"), None);
    }

    #[test]
    fn an_error_says_only_which_one_it_was() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum Why {
            Wrong { app: &'static str },
        }
        let why = Why::Wrong {
            app: "com.example.secret",
        };
        assert_eq!(kind_of(&why), "Wrong");
    }

    #[test]
    fn finds_the_size_in_the_video() {
        let video = include_bytes!("../src/serve/view/pretend-light.h265");
        let sizes: Vec<_> = units(video)
            .filter(|unit| unit[0] >> 1 & 0x3f == 33)
            .map(size_of)
            .collect();
        assert!(!sizes.is_empty());
        assert!(
            sizes.iter().all(|size| *size == Some((590, 1278))),
            "{sizes:?}"
        );
        assert_eq!(size_of(&[0x42, 1, 1]), None);
    }

    #[test]
    fn finds_how_the_video_is_to_be_shown() {
        // Another message first, then a quarter turn.
        let unit = [0x4e, 1, 5, 1, 0xaa, 47, 3, 0b0000_1000, 0, 0, 0x80];
        assert_eq!(shown_turned(&unit), Some(0x4000));
        assert_eq!(shown_turned(&[0x4e, 1, 5, 1, 0xaa, 0x80]), None);
    }

    #[test]
    fn draws_a_cross_and_keeps_the_size() {
        let png = include_bytes!("../src/serve/view/pretend-light.png");
        let (plain, size) = crossed(png, None).unwrap();
        let (marked, same) = crossed(png, Some((0.5, 0.5))).unwrap();
        assert_eq!((size, same), ((590, 1278), (590, 1278)));
        assert_ne!(plain, marked);
    }

    #[tokio::test(start_paused = true)]
    async fn tells_the_order_from_the_first_turn_on() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut log = Log::new(rx);
        let now = Instant::now();
        let send = |ms, what| {
            let at = now + Duration::from_millis(ms);
            tx.send(Event { at, what }).unwrap();
        };
        send(0, What::Turned(1));
        send(0, What::Video(590, 1278));
        let first = log.window(AFTER, AFTER).await;
        assert!(first.is_empty());

        send(1500, What::Turned(3));
        send(1700, What::Video(1278, 590));
        send(1400, What::Notice("a".into()));
        let turn = log.window(TIME_TO_TURN, AFTER).await;
        assert!(!turn.is_empty());
        let lines: Vec<_> = turn.lines.iter().map(|line| line.trim()).collect();
        assert_eq!(
            lines,
            [
                "-0.10 s  notice a",
                "+0.00 s  orientation Some(1) -> 3",
                "+0.20 s  video Some((590, 1278)) -> 1278 x 590",
            ]
        );
    }

    #[tokio::test]
    async fn listens_and_tells_only_what_it_asked_for() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let mut theirs: Box<dyn ReadWrite> = Box::new(theirs);
        let (tx, mut events) = mpsc::unbounded_channel();
        let names = vec!["asked".to_owned(), OWN_NAME.to_owned()];
        let listening = tokio::spawn(async move { listen(Box::new(ours), &names, &tx).await });

        assert!(receive(&mut theirs).await.unwrap().contains_key("Label"));
        for request in ["RSDCheckin", "StartService"] {
            send(&mut theirs, &[("Request", request)]).await.unwrap();
        }
        for (command, name) in [
            ("ObserveNotification", "asked"),
            ("ObserveNotification", OWN_NAME),
            ("PostNotification", OWN_NAME),
        ] {
            let got = receive(&mut theirs).await.unwrap();
            assert_eq!(got["Command"].as_string(), Some(command));
            assert_eq!(got["Name"].as_string(), Some(name));
        }
        for name in ["secret", "asked"] {
            let notice = [("Command", "RelayNotification"), ("Name", name)];
            send(&mut theirs, &notice).await.unwrap();
        }
        send(&mut theirs, &[("Command", "ProxyDeath")])
            .await
            .unwrap();
        assert!(listening.await.unwrap().is_err());
        assert_eq!(
            events.recv().await.unwrap().what,
            What::Notice("asked".into())
        );
        assert!(events.recv().await.is_none());
    }
}
