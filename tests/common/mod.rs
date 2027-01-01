//! A pretend iPhone for the commands. Like the real one today, it cannot read
//! its screen as text, so every input has to rely on a picture.
#![allow(dead_code)] // each test program uses another part

#[macro_use]
mod wait;
#[cfg(unix)]
pub mod program;

use std::{
    path::PathBuf,
    process::{Output, Stdio},
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::Duration,
};

use orchardhand::{
    cli::{
        keeper::{self, Claim},
        saved::{Address, write_private},
    },
    control::{
        App, Asking, AtHome, Button, Changes, Connect, Device, Fault, Front, FrontLog,
        FrontRevision, Fronts, Input, Launch, Listing, Naming, Power, Powering, Reading, Say,
        Scene, Touch, TreeReading, Turning,
        keys::{Layout, Stroke, play},
        tree::{RawElement, RawTree, Unread},
    },
};

use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};

pub const APP: &str = "com.example.notes";
pub const BANK: &str = "com.example.bank";
/// A name that tries to look like a line of its own.
pub const ODD: &str = "Odd\nok  app: home\u{1b}[2J\u{202e}";
pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n....IEND\xAE\x42\x60\x82";

type TreeEdit = Box<dyn Fn(usize, &mut RawTree) + Send>;
type ArmEdit = Box<dyn FnOnce(&mut Phone) + Send>;

pub struct Phone {
    pub edit_tree: Option<TreeEdit>,
    pub no_changes: bool,
    pub front: Front,
    /// What is in front once a picture was taken.
    pub front_after_capture: Option<Front>,
    pub launch_fronts: std::collections::VecDeque<Front>,
    pub reachable: bool,
    /// Why not.
    pub unreachable: &'static str,
    /// What the question about the app in front gets instead of an answer.
    pub no_front: Option<Fault>,
    pub power: Power,
    /// How long it takes to say that.
    pub power_time: Duration,
    /// How long it takes to say what is in front.
    pub front_time: Duration,
    pub release_checks: usize,
    /// How long each touch takes.
    pub touch_time: Duration,
    /// The connection breaks at the next touch.
    pub breaks: bool,
    /// The iPhone never says that a finger was lifted.
    pub keeps_finger: bool,
    pub connections: usize,
    /// What the next connection waits for, and what ends that.
    pub waits: Option<(&'static str, oneshot::Receiver<()>)>,
    pub captures: usize,
    /// How often its screen was read as text.
    pub trees: usize,
    pub orientation_requests: usize,
    pub missing_direction: Option<usize>,
    /// How often its apps were asked for, how long that takes, and how often it was done.
    pub lists: usize,
    pub list_time: Duration,
    /// Of [`APP`].
    pub version: Option<String>,
    pub listed: usize,
    /// How long that takes.
    pub tree_time: Duration,
    pub no_tree: Option<Unread>,
    /// What comes instead of [`elements`].
    pub tree: Option<RawTree>,
    /// Everything is a little lower at every reading.
    pub scrolls: bool,
    /// The app that comes to the front while the screen is read.
    pub front_after_tree: Option<Front>,
    /// Happens once, when the screen was read.
    pub after_tree: Option<Box<dyn FnOnce() + Send>>,
    /// Happens once while getting ready for the next input.
    pub during_arm: Option<ArmEdit>,
    pub after_capture: Option<ArmEdit>,
    pub during_front: Option<ArmEdit>,
    pub during_direction: Option<ArmEdit>,
    /// How long each picture takes.
    pub capture_time: Duration,
    pub captured: Option<Instant>,
    pub picture: Vec<u8>,
    pub next_picture: Option<Vec<u8>>,
    pub video_picture: Option<Arc<rusty_h265::Picture>>,
    pub touches: Vec<Touch>,
    /// What the accessibility focus was moved to.
    pub focused: Vec<Vec<u8>>,
    /// What the app does whenever a finger was lifted.
    pub on_lift: Option<OnLift>,
    pub keys: usize,
    /// Only a test that chooses --paste may replace the clipboard, once.
    pub expected_paste: Option<&'static str>,
    /// Those that were pressed and those that were let go.
    pub buttons: Vec<(Button, bool)>,
    pub launched: Vec<String>,
    /// Names of more apps that are installed.
    pub others: Vec<String>,
    /// What the Home Screen calls some apps, by bundle ID.
    pub at_home: Vec<(String, String)>,
    /// How often it was asked for that.
    pub asked_at_home: usize,
    pub at_home_time: Duration,
    /// It refuses to open an app that is not in the list.
    pub knows_its_apps: bool,
    /// Opening an app does nothing until the Home button is pressed.
    pub stuck: bool,
    /// The iPhone refuses to open an app.
    pub refuses: bool,
    /// It does so once the Home button was pressed.
    pub refuses_after_home: bool,
    /// The Home button does nothing.
    pub ignores_home: bool,
    /// How long after it was asked for another app covers the screen. `None` when
    /// the screen never changes.
    pub covers_after: Option<Duration>,
    /// Something small moves first, this long after it was asked for.
    pub banner_after: Option<Duration>,
    /// It goes on moving, like a film.
    pub plays: bool,
    /// When the last one did.
    pub covered: Option<Instant>,
    /// Whether the screen changes when a finger lifts.
    pub reacts: bool,
    /// Something small always moves, so another small change can go unnoticed.
    pub flickers: bool,
    changes: watch::Sender<Scene>,
    pub front_news: Option<Fronts>,
    pub front_log: Option<FrontLog>,
}

pub type OnLift = Box<dyn FnMut(&mut Phone) + Send>;

impl Phone {
    fn more_apps(&self) -> Vec<App> {
        let app = |(name, n): (&String, usize)| App {
            name: name.clone(),
            bundle_id: format!("com.example.other{n}"),
            ..App::default()
        };
        self.others.iter().zip(1..).map(app).collect()
    }

    /// From now on something on the screen always moves.
    pub fn moves(&mut self) {
        self.reacts = false;
        self.changes.send_replace(Scene {
            is_still: false,
            changed: None,
            ..Scene::default()
        });
    }

    /// Something new is on the screen, and it moves.
    pub fn plays(&mut self) {
        self.changes.send_replace(Scene {
            is_still: false,
            changed: Some(Instant::now()),
            ..Scene::default()
        });
    }

    pub fn stops_moving(&mut self) {
        self.changes.send_replace(Scene {
            is_still: true,
            changed: Some(Instant::now()),
            ..Scene::default()
        });
    }
}

#[derive(Clone)]
pub struct Fake(Arc<Mutex<Phone>>);

impl Fake {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Phone {
            front: Front::App(APP.into()),
            front_after_capture: None,
            launch_fronts: Default::default(),
            reachable: true,
            unreachable: "there is no iPhone",
            no_front: None,
            power: Power::default(),
            power_time: Duration::ZERO,
            front_time: Duration::ZERO,
            release_checks: 0,
            touch_time: Duration::ZERO,
            breaks: false,
            keeps_finger: false,
            connections: 0,
            waits: None,
            captures: 0,
            trees: 0,
            orientation_requests: 0,
            missing_direction: None,
            lists: 0,
            list_time: Duration::ZERO,
            version: None,
            listed: 0,
            tree_time: Duration::ZERO,
            no_tree: None,
            tree: None,
            scrolls: false,
            front_after_tree: None,
            after_tree: None,
            during_arm: None,
            after_capture: None,
            during_front: None,
            during_direction: None,
            edit_tree: None,
            no_changes: false,
            capture_time: Duration::ZERO,
            captured: None,
            picture: PNG.to_vec(),
            next_picture: None,
            video_picture: None,
            touches: Vec::new(),
            focused: Vec::new(),
            on_lift: None,
            keys: 0,
            expected_paste: None,
            buttons: Vec::new(),
            launched: Vec::new(),
            others: Vec::new(),
            at_home: Vec::new(),
            asked_at_home: 0,
            at_home_time: Duration::ZERO,
            knows_its_apps: false,
            stuck: false,
            refuses: false,
            refuses_after_home: false,
            ignores_home: false,
            covers_after: Some(Duration::ZERO),
            banner_after: None,
            plays: false,
            covered: None,
            reacts: true,
            flickers: false,
            front_news: None,
            front_log: None,
            changes: watch::Sender::new(Scene {
                is_still: true,
                changed: None,
                ..Scene::default()
            }),
        })))
    }

    /// Fails instead of waiting forever, for example when one statement calls it
    /// twice.
    pub fn at(&self) -> MutexGuard<'_, Phone> {
        for _ in 0..5000 {
            match self.0.try_lock() {
                Ok(phone) => return phone,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
                Err(e) => panic!("{e}"),
            }
        }
        panic!("someone keeps the pretend iPhone locked");
    }

    /// Something else covers the screen soon.
    fn cover(&self) {
        if let Some(after) = self.at().banner_after {
            let phone = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                phone.at().stops_moving();
            });
        }
        let Some(after) = self.at().covers_after else {
            return;
        };
        let phone = self.clone();
        let cover = move || {
            let mut phone = phone.at();
            phone.covered = Some(Instant::now());
            if phone.plays {
                phone.changes.send_replace(Scene {
                    is_still: false,
                    changed: Some(Instant::now()),
                    ..Scene::default()
                });
            } else if phone.changes.borrow().is_still {
                phone.stops_moving();
            }
        };
        if after.is_zero() {
            return cover();
        }
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            cover();
        });
    }

    pub fn taps(&self) -> usize {
        let touches = &self.at().touches;
        touches
            .iter()
            .filter(|t| matches!(t, Touch::Down(_)))
            .count()
    }

    /// Whether a finger is still down.
    pub fn is_held(&self) -> bool {
        self.at().touches.last().is_some_and(|touch| !touch.is_up())
    }
}

/// A button, a password field with something in it, and a display like the one of
/// Calculator, which has its number in the identifier.
fn elements(quick: bool) -> RawTree {
    let element = |name: &str, value: Option<&str>, y, traits| RawElement {
        name: Some(name.into()),
        value: value.map(Into::into),
        frame: Some([20.0, y, 350.0, 40.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    RawTree {
        size: Some((390.0, 844.0)),
        orientation: Some(orchardhand::control::tree::Orientation::Portrait),
        app_name: Some("Notes".into()),
        elements: vec![
            element("Save", None, 100.0, 1),
            element("Password", Some("hunter2"), 200.0, 1 << 24),
            RawElement {
                identifier: (!quick).then(|| "display;value:56".into()),
                ..element("", None, 300.0, 1 << 33)
            },
        ],
        has_ids: !quick,
        has_ended: true,
        ..RawTree::default()
    }
}

impl Connect for Fake {
    type Device = Self;

    async fn connect(&mut self, say: Say<'_>) -> Result<Self, Fault> {
        let waits = self.at().waits.take();
        if let Some((what, end)) = waits {
            say(what);
            let _ = end.await;
        }
        let mut phone = self.at();
        phone.connections += 1;
        if !phone.reachable {
            return Err(Fault::Failed(phone.unreachable.into()));
        }
        drop(phone);
        Ok(self.clone())
    }
}

impl Device for Fake {
    async fn confirm_release(&mut self) -> Result<(), Fault> {
        // Like the iPhone's lock query, this never waits for the app list.
        let mut phone = self.at();
        phone.release_checks += 1;
        if !phone.reachable {
            return Err(Fault::Lost(phone.unreachable.into()));
        }
        Ok(())
    }

    fn ask_front(&mut self) -> Asking {
        let (front, time) = {
            let mut phone = self.at();
            if let Some(edit) = phone.during_front.take() {
                edit(&mut phone);
            }
            if !phone.launched.is_empty()
                && let Some(front) = phone.launch_fronts.pop_front()
            {
                phone.front = front;
            }
            let front = phone.no_front.clone().map_or(Ok(phone.front.clone()), Err);
            (front, phone.front_time)
        };
        Box::pin(async move {
            sleep(time).await;
            front
        })
    }

    fn ask_power(&mut self) -> Powering {
        let (power, time) = {
            let phone = self.at();
            (phone.power, phone.power_time)
        };
        Box::pin(async move {
            sleep(time).await;
            power
        })
    }

    fn read(&mut self) -> Reading {
        Box::pin(async { Err(Fault::Unsupported) })
    }

    fn ask_orientation(&mut self, ready: tokio::sync::oneshot::Receiver<()>) -> Turning {
        self.at().orientation_requests += 1;
        let phone = self.clone();
        Box::pin(async move {
            ready.await.ok()?;
            let mut p = phone.at();
            if let Some(edit) = p.during_direction.take() {
                edit(&mut p);
            }
            if p.missing_direction == Some(p.orientation_requests) {
                return None;
            }
            p.tree.as_ref().map_or(
                Some(orchardhand::control::tree::Orientation::Portrait),
                |tree| tree.orientation,
            )
        })
    }

    fn read_tree(&mut self, quick: bool) -> TreeReading {
        let phone = self.clone();
        Box::pin(async move {
            let time = {
                let mut phone = phone.at();
                phone.trees += 1;
                phone.tree_time
            };
            sleep(time).await;
            let mut phone = phone.at();
            if let Some(front) = phone.front_after_tree.take() {
                phone.front = front;
            }
            if let Some(then) = phone.after_tree.take() {
                then();
            }
            match (phone.no_tree.clone(), phone.tree.clone()) {
                (Some(unread), _) => Err(unread),
                (None, tree) => {
                    let mut tree = tree.unwrap_or_else(|| elements(quick));
                    if let Some(edit) = &phone.edit_tree {
                        edit(phone.trees, &mut tree);
                    }
                    if phone.scrolls {
                        phone.changes.send_replace(Scene {
                            is_still: true,
                            changed: Some(Instant::now()),
                            ..Scene::default()
                        });
                        for frame in tree.elements.iter_mut().filter_map(|e| e.frame.as_mut()) {
                            frame[1] += phone.trees as f64;
                        }
                    }
                    Ok(tree)
                }
            }
        })
    }

    async fn clear(&mut self) {}

    async fn finish(&mut self) {}

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        let time = {
            let mut phone = self.at();
            phone.captures += 1;
            phone.capture_time
        };
        tokio::time::sleep(time).await;
        let mut phone = self.at();
        phone.captured = Some(Instant::now());
        if let Some(front) = phone.front_after_capture.take() {
            phone.front = front;
        }
        let picture = phone.picture.clone();
        if let Some(next) = phone.next_picture.take() {
            phone.picture = next;
        }
        if let Some(edit) = phone.after_capture.take() {
            edit(&mut phone);
        }
        Ok(picture)
    }

    fn apps(&mut self) -> Listing {
        let app = |name: &str, id: &str| App {
            name: name.into(),
            bundle_id: id.into(),
            ..App::default()
        };
        let mut apps = self.at().more_apps();
        apps.extend([
            App {
                version: self.at().version.clone(),
                ..app("Notes", APP)
            },
            app("Bank", BANK),
            app(ODD, "com.example.odd"),
        ]);
        let phone = self.clone();
        Box::pin(async move {
            let time = {
                let mut phone = phone.at();
                phone.lists += 1;
                phone.list_time
            };
            sleep(time).await;
            phone.at().listed += 1;
            Ok(apps)
        })
    }

    fn home_names(&mut self) -> Naming {
        let mut phone = self.at();
        phone.asked_at_home += 1;
        let named = |(id, name): &(String, String)| AtHome {
            bundle_id: id.clone(),
            name: name.clone(),
        };
        let names = phone.at_home.iter().map(named).collect();
        let time = phone.at_home_time;
        Box::pin(async move {
            sleep(time).await;
            names
        })
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        let mut phone = self.at();
        let is_there = |id: &str| {
            [APP, BANK].contains(&id) || phone.more_apps().iter().any(|a| a.bundle_id == id)
        };
        if phone.refuses || phone.knows_its_apps && !is_there(&app.app) {
            return Err(Fault::Failed("refused".into()));
        }
        phone.launched.push(app.app.clone());
        if !phone.stuck {
            phone.front = Front::App(app.app.clone());
            drop(phone);
            self.cover();
        }
        Ok(())
    }

    async fn arm(&mut self, _: Input) -> Result<(), Fault> {
        let mut phone = self.at();
        if let Some(then) = phone.during_arm.take() {
            then(&mut phone);
        }
        Ok(())
    }

    async fn release(&mut self) {}

    fn changes(&mut self) -> Option<Changes> {
        let phone = self.at();
        (!phone.no_changes).then(|| phone.changes.subscribe())
    }

    fn tap_frame(&self) -> orchardhand::control::TapFrame {
        use orchardhand::control::TapFrame;
        match self.at().video_picture.clone() {
            Some(picture) => TapFrame::Current {
                came: Instant::now(),
                generation: 1,
                picture,
            },
            None => TapFrame::Unsupported,
        }
    }

    fn is_flickering(&mut self) -> bool {
        self.at().flickers
    }

    async fn focus(&mut self, handle: &[u8]) -> Result<(), Fault> {
        self.at().focused.push(handle.to_vec());
        Ok(())
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        let time = {
            let mut phone = self.at();
            if std::mem::take(&mut phone.breaks) {
                return Err(Fault::Lost("cut".into()));
            }
            if phone.keeps_finger && touch.is_up() {
                return Err(Fault::Failed("no answer".into()));
            }
            phone.touches.push(touch);
            if touch.is_up()
                && let Some(mut on_lift) = phone.on_lift.take()
            {
                on_lift(&mut phone);
                phone.on_lift = Some(on_lift);
            }
            if phone.reacts && touch.is_up() {
                let changes = phone.changes.clone();
                // As fast as a real one.
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    changes.send_replace(Scene {
                        is_still: true,
                        changed: Some(Instant::now()),
                        ..Scene::default()
                    });
                });
            }
            phone.touch_time
        };
        tokio::time::sleep(time).await;
        Ok(())
    }

    async fn key(&mut self, _: u8, down: bool) -> Result<(), Fault> {
        self.at().keys += usize::from(down);
        Ok(())
    }

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        // Shift and the like write nothing on their own.
        let (shifts, pressed): (Vec<u8>, Vec<u8>) = down.iter().partition(|key| **key >= 0xE0);
        let mut phone = self.at();
        phone.keys += pressed.len();
        let has_keyboard = |e: &&mut RawElement| e.traits.unwrap_or_default() & 1 << 21 != 0;
        let mut elements = phone.tree.iter_mut().flat_map(|tree| &mut tree.elements);
        if let Some(field) = elements.find(has_keyboard) {
            let modifier = shifts.first().copied();
            let strokes = pressed.iter().map(|&key| Stroke { modifier, key });
            let strokes: Vec<_> = strokes.collect();
            *field.value.get_or_insert_default() += &play(&strokes, Layout::English);
        }
        Ok(())
    }

    fn front_revision(&self) -> Option<FrontRevision> {
        self.at().front_log.as_ref().map(FrontLog::revision)
    }

    fn fronts(&mut self) -> Option<Fronts> {
        self.at().front_news.clone()
    }

    fn is_reading_stuck(&self) -> bool {
        false
    }

    fn has_emoji_keyboard(&self) -> bool {
        false
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        let mut phone = self.at();
        phone.buttons.push((button, down));
        match button {
            Button::Home if down && !phone.ignores_home => {
                phone.front = Front::Home;
                phone.stuck = false;
                phone.refuses |= phone.refuses_after_home;
                drop(phone);
                self.cover();
            }
            Button::Lock if down => phone.front = Front::Locked,
            _ => {}
        }
        Ok(())
    }

    async fn set_clipboard(&mut self, text: &str) -> Result<(), Fault> {
        let expected = self.at().expected_paste.take();
        assert!(expected == Some(text), "unexpected clipboard write");
        Ok(())
    }
}

/// A folder with the owner's rules, removed at the end.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        // Short, because the path of a Unix socket has a limit.
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = std::env::temp_dir().join(format!("oh-{}", &id[..8]));
        orchardhand::cli::saved::secure(&dir).unwrap();
        let folder = Self(dir);
        folder.rules(false);
        folder
    }

    pub fn give(&self) {
        orchardhand::serve::handover::give_in(&self.0).unwrap();
    }

    pub fn rules(&self, paused: bool) {
        self.protect(paused, &[BANK]);
    }

    pub fn protect(&self, paused: bool, apps: &[&str]) {
        let mut state = orchardhand::serve::state::State::default();
        if paused {
            state.take();
        }
        state.protected = apps.iter().map(|id| (*id).to_owned()).collect();
        self.write(&state);
    }

    /// Agents may open this one and read a part of it.
    pub fn guide(&self, app: &str) {
        let mut state = orchardhand::serve::state::State::default();
        state.guide(app);
        self.write(&state);
    }

    fn write(&self, state: &orchardhand::serve::state::State) {
        write_state(&self.0, state);
    }
}

/// Renamed into place, as `ohand` does it. A process that runs could read half of a file
/// that is written directly.
pub fn write_state(dir: &std::path::Path, state: &orchardhand::serve::state::State) {
    let new = dir.join("state.new");
    std::fs::write(&new, serde_json::to_vec(state).unwrap()).unwrap();
    std::fs::rename(new, dir.join("state.json")).unwrap();
}

/// Writes a pairing file for an iPhone that does not exist.
pub fn pair(file: &std::path::Path) {
    use idevice::remote_pairing::RpPairingFile;
    let ours = RpPairingFile::generate("test").to_bytes();
    let mut all: plist::Dictionary = plist::from_bytes(&ours).unwrap();
    // Any key will do, because nobody gets as far as proving it.
    let iphone = RpPairingFile::generate("iPhone").public_key_bytes();
    all.insert("iphone_public_key".into(), plist::Value::Data(iphone));
    let mut bytes = Vec::new();
    plist::to_writer_xml(&mut bytes, &all).unwrap();
    orchardhand::cli::saved::write_new(file, &bytes).unwrap();
}

/// Both ends of a terminal.
#[cfg(unix)]
pub fn terminal() -> (std::fs::File, std::fs::File) {
    use std::{fs::File, os::fd::FromRawFd, ptr::null_mut};
    let (mut ours, mut theirs) = (0, 0);
    // SAFETY: Both numbers live longer than the call, and nobody else closes the files.
    unsafe {
        let made = libc::openpty(&mut ours, &mut theirs, null_mut(), null_mut(), null_mut());
        assert_eq!(made, 0, "{}", std::io::Error::last_os_error());
        // Otherwise every program that starts meanwhile keeps the terminal open.
        for end in [ours, theirs] {
            libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        (File::from_raw_fd(ours), File::from_raw_fd(theirs))
    }
}

/// Answer a single owner question at a terminal. Keep stdout separate for assertions.
#[cfg(unix)]
pub fn answer(mut command: std::process::Command, reply: &str) -> (bool, String) {
    use std::io::{Read, Write};
    let (mut ours, theirs) = terminal();
    command
        .stdin(theirs.try_clone().unwrap())
        .stderr(theirs)
        .stdout(Stdio::piped());
    let child = command.spawn().unwrap();
    drop(command);
    // End of input at a terminal is Control-D.
    ours.write_all(if reply.is_empty() {
        b"\x04"
    } else {
        reply.as_bytes()
    })
    .unwrap();
    let mut text = Vec::new();
    let mut part = [0; 4096];
    while let Ok(n @ 1..) = ours.read(&mut part) {
        text.extend_from_slice(&part[..n]);
    }
    let output = child.wait_with_output().unwrap();
    text.extend(output.stdout);
    (
        output.status.success(),
        String::from_utf8(text).unwrap().replace("\r\n", "\n"),
    )
}

/// What the program prints when somebody runs it in a terminal.
#[cfg(unix)]
pub fn in_terminal(mut command: std::process::Command) -> String {
    use std::io::Read;
    let (mut ours, theirs) = terminal();
    command
        .stdin(theirs.try_clone().unwrap())
        .stdout(theirs.try_clone().unwrap())
        .stderr(theirs);
    let mut child = command.spawn().unwrap();
    // It has the other end of the terminal too.
    drop(command);
    let mut said = Vec::new();
    let mut part = [0; 4096];
    // Linux ends with an error.
    while let Ok(n @ 1..) = ours.read(&mut part) {
        said.extend_from_slice(&part[..n]);
    }
    child.wait().unwrap();
    String::from_utf8(said).unwrap().replace("\r\n", "\n")
}

/// Runs the program with this folder and without any iPhone of this computer.
pub fn ohand(folder: &Folder) -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ohand"));
    for name in [
        "OHAND_HOST",
        "OHAND_PAIRING_FILE",
        "OHAND_PLAIN",
        "OHAND_PROXY",
        "OHAND_RUNNER",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        command.env_remove(name);
    }
    command
        .env("OHAND_STATE_DIR", &folder.0)
        // Nothing listens there, so no iPhone on a cable is found.
        .env("USBMUXD_SOCKET_ADDRESS", "127.0.0.1:1");
    command
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Saved like `ohand use` does it. The address is nobody's, and the pairing file
/// is not one, so a real connection can never begin.
pub fn save(folder: &Folder) -> Address {
    let pairing = folder.0.join("pairing.plist");
    write_private(&pairing, b"not a pairing").unwrap();
    let address = Address::new("100.64.0.0".parse().unwrap(), 1, &pairing).unwrap();
    address.save(&folder.0).unwrap();
    address
}

pub async fn keep(
    folder: &Folder,
    phone: &Fake,
    idle: Duration,
) -> JoinHandle<std::io::Result<()>> {
    let claim = keeper::claim(&folder.0).unwrap();
    keep_claimed(claim.expect("nobody else has it"), folder, phone, idle).await
}

/// Without a moment in which another process could get the iPhone.
pub async fn keep_claimed(
    claim: Claim,
    folder: &Folder,
    phone: &Fake,
    idle: Duration,
) -> JoinHandle<std::io::Result<()>> {
    let (dir, address, phone) = (folder.0.clone(), save(folder), phone.clone());
    let keeping = async move { keeper::keep_claimed(claim, &dir, address, phone, idle).await };
    has_begun(folder, tokio::spawn(keeping)).await
}

/// Until it answers commands.
pub async fn has_begun(
    folder: &Folder,
    keeping: JoinHandle<std::io::Result<()>>,
) -> JoinHandle<std::io::Result<()>> {
    wait_while!({
        assert!(!keeping.is_finished());
        keeper::describe(&folder.0).await.is_none()
    });
    keeping
}

/// Ends the command when nobody waits for it any more. Otherwise a test could wait for it
/// forever at its end.
pub async fn run(folder: &Folder, args: &[&str]) -> Output {
    let mut command = tokio::process::Command::from(ohand(folder));
    // Nobody is there to answer a question, also when the tests run in a terminal.
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    timeout(Duration::from_secs(30), command.output())
        .await
        .expect("the command hangs")
        .unwrap()
}

pub fn text(output: &[u8]) -> String {
    String::from_utf8_lossy(output).into_owned()
}

/// A gray screen that can be read as a picture.
pub fn screen(gray: u8) -> Vec<u8> {
    let (width, height) = (600, 1300);
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    let data = vec![gray; (width * height) as usize];
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
    png
}
