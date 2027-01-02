//! A pretend iPhone, for trying and testing the server. It only remembers what
//! it was asked to do.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use base64::{Engine, prelude::BASE64_STANDARD};
use tokio::sync::watch;

use crate::{
    control::{
        App, Asking, AtHome, Button, Changes, Connect, Device, Fault, Front, Fronts, Heard, Input,
        Launch, Listing, Naming, Power, Powering, Reading, Say, Scene, Touch, TreeReading, Turning,
        tree::{Orientation, RawElement, RawTree, Unread},
        watching::{Film, VideoFrame, Viewer},
    },
    phone::Point,
    serve::view::Screen,
};

const ONE_PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
/// Left Control. The keys from here on are Control, Shift and the like.
const FIRST_MODIFIER: u8 = 0xE0;

/// Between two frames.
const FRAME: Duration = Duration::from_millis(100);

/// Each is one HEVC key frame, and the same as a PNG.
const LIGHT: (&[u8], &[u8]) = (
    include_bytes!("serve/view/pretend-light.h265"),
    include_bytes!("serve/view/pretend-light.png"),
);
const DARK: (&[u8], &[u8]) = (
    include_bytes!("serve/view/pretend-dark.h265"),
    include_bytes!("serve/view/pretend-dark.png"),
);

/// How long an action takes with [`Trouble::Slow`].
pub const SLOW: Duration = Duration::from_millis(600);

/// What goes wrong, and when.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Trouble {
    #[default]
    None,
    /// The iPhone cannot be found.
    Unreachable,
    /// The connection is lost right before an action is sent.
    BeforeAction,
    /// The connection is lost after an action was sent, before the answer.
    AfterAction,
    /// An action is sent and no answer ever comes.
    Silence,
    /// The same, but only from the second action on.
    LaterSilence,
    /// An action takes a while before it is done.
    Slow,
    /// Getting ready for an input takes a while.
    SlowStart,
    /// Lifting a finger is never confirmed.
    Lift,
    /// A picture fails, with an error that quotes the screen.
    Look,
    /// Nothing on the screen ever changes.
    Frozen,
    /// The screen can be seen, but not read as text.
    NoText,
    /// What is opened keeps moving, like a film.
    Playing,
    /// Listing and opening apps gets no answer, and nothing opens.
    Apps,
}

/// How long a real iPhone takes for each thing. Without it, everything is done at
/// once and a picture has one pixel.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// One question about the app in front. It gets one at a time.
    pub front: Duration,
    /// Starting to stream the screen. Once that runs, it takes no time.
    pub ready: Duration,
    /// Sending a touch, or a key.
    pub touch: Duration,
    pub launch: Duration,
    pub picture: Duration,
    /// From an input until the screen changes, and then until it is still.
    pub change: Duration,
    pub settle: Duration,
}

#[cfg(test)]
mod layout;

type Then = Box<dyn FnOnce() + Send>;

struct State {
    pace: Option<Pace>,
    /// Questions about the app in front.
    questions: usize,
    /// Those of them that it was asked while it got ready.
    asked_meanwhile: usize,
    asking: Arc<tokio::sync::Mutex<()>>,
    trouble: Trouble,
    front: Front,
    next_front: Option<Front>,
    #[cfg(test)]
    after_lift: Option<Front>,
    /// What reading the screen gives, instead of [`elements`].
    tree: Option<RawTree>,
    /// Something shows for a moment during the next picture.
    flashes: bool,
    actions: Vec<String>,
    /// When the last key or touch went down.
    acted: Option<std::time::Instant>,
    /// When the Home button went down.
    homes: Vec<std::time::Instant>,
    /// See [`Fake::has_an_app_with_a_dot`].
    dotted: bool,
    /// Of every app.
    version: Option<String>,
    /// How often it was asked for its apps.
    listings: usize,
    /// What the Home Screen calls some apps, by bundle ID. `None`: it does not say.
    at_home: Option<Vec<(&'static str, &'static str)>>,
    asked_at_home: usize,
    connections: usize,
    power: Power,
    looks: usize,
    /// How often it began to get ready.
    preparations: usize,
    is_preparing: bool,
    ready: bool,
    /// The screen stream is open for people who watch, and how often that was asked for.
    streams: bool,
    shown: usize,
    film: Film,
    has_keys: bool,
    finger: bool,
    keys: BTreeSet<u8>,
    /// Every tap changes between the light and the dark screen.
    is_dark: bool,
    /// It only changes at once, when something is opened.
    screen: watch::Sender<Scene>,
    #[cfg(test)]
    without_changes: bool,
    #[cfg(test)]
    needs_frame: bool,
    #[cfg(test)]
    key_asked: Option<(tokio::time::Instant, crate::control::KeyBy)>,
    #[cfg(test)]
    keypad: Option<u16>,
    #[cfg(test)]
    display_pixel: u16,
    /// More pixels, by their row and column.
    #[cfg(test)]
    pixels: Vec<(usize, usize, u16)>,
    #[cfg(test)]
    moving_keypad: bool,
    #[cfg(test)]
    no_surface: bool,
    #[cfg(test)]
    pending_keypad_list: bool,
    #[cfg(test)]
    frozen_frame: Option<tokio::time::Instant>,
    #[cfg(test)]
    stationary: bool,
    #[cfg(test)]
    pulsing: bool,
    #[cfg(test)]
    decoding_until: Option<tokio::time::Instant>,
    #[cfg(test)]
    pending_marker: Option<tokio::time::Instant>,
    #[cfg(test)]
    reel: Option<Box<crate::control::iphone::Reel>>,
    #[cfg(test)]
    burst: Option<Result<crate::control::TapFrame, crate::control::VideoSkip>>,
    #[cfg(test)]
    list_faults: std::collections::VecDeque<Fault>,
    #[cfg(test)]
    launch_samples: std::collections::VecDeque<Result<Front, Fault>>,
    #[cfg(test)]
    dated_video: Option<tokio::time::Instant>,
    #[cfg(test)]
    listener_front: Option<Front>,
    /// Tells on its own what is in front.
    heard: Option<watch::Sender<Option<Heard>>>,
    log: crate::control::FrontLog,
    /// Its video does not say when a picture was made.
    is_undated: bool,
    /// Happen once.
    before_input: Option<Then>,
    during_input: Option<Then>,
    /// Until then it tells nothing on its own.
    #[cfg(test)]
    quiet_until: Option<tokio::time::Instant>,
    at_question: Option<(usize, Then)>,
    /// How many more looks at what the iPhone told come before this.
    #[cfg(test)]
    at_look: Option<(usize, Then)>,
    after_reading: Option<Then>,
    #[cfg(test)]
    after_home_sample: Option<Then>,
}

impl State {
    fn picture(&self) -> (&'static [u8], &'static [u8]) {
        if self.is_dark { DARK } else { LIGHT }
    }

    fn frame(&self) -> VideoFrame {
        let now = tokio::time::Instant::now();
        VideoFrame {
            is_key: true,
            data: self.picture().0.into(),
            came: now,
            made: (!self.is_undated).then_some(now),
        }
    }

    fn screen_changes(&self) {
        if self.trouble != Trouble::Frozen {
            self.screen.send_replace(Scene {
                is_still: self.trouble != Trouble::Playing,
                changed: Some(tokio::time::Instant::now()),
                ..Scene::default()
            });
        }
    }
}

/// Clones are the same iPhone.
#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>);

impl Default for Fake {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            pace: None,
            questions: 0,
            asked_meanwhile: 0,
            asking: Arc::default(),
            trouble: Trouble::None,
            front: Front::App("com.example.orchard".into()),
            next_front: None,
            #[cfg(test)]
            after_lift: None,
            tree: None,
            flashes: false,
            actions: Vec::new(),
            acted: None,
            homes: Vec::new(),
            dotted: false,
            version: None,
            listings: 0,
            at_home: Some(Vec::new()),
            asked_at_home: 0,
            connections: 0,
            power: Power::default(),
            looks: 0,
            preparations: 0,
            is_preparing: false,
            ready: false,
            streams: false,
            shown: 0,
            film: Film::default(),
            has_keys: false,
            finger: false,
            keys: BTreeSet::new(),
            is_dark: false,
            #[cfg(test)]
            without_changes: false,
            #[cfg(test)]
            needs_frame: false,
            #[cfg(test)]
            key_asked: None,
            #[cfg(test)]
            keypad: None,
            #[cfg(test)]
            display_pixel: 0,
            #[cfg(test)]
            pixels: vec![],
            #[cfg(test)]
            moving_keypad: false,
            #[cfg(test)]
            no_surface: false,
            #[cfg(test)]
            pending_keypad_list: false,
            #[cfg(test)]
            frozen_frame: None,
            #[cfg(test)]
            stationary: false,
            #[cfg(test)]
            pulsing: false,
            #[cfg(test)]
            decoding_until: None,
            #[cfg(test)]
            pending_marker: None,
            #[cfg(test)]
            reel: None,
            #[cfg(test)]
            burst: None,
            #[cfg(test)]
            list_faults: Default::default(),
            #[cfg(test)]
            launch_samples: Default::default(),
            #[cfg(test)]
            dated_video: None,
            #[cfg(test)]
            listener_front: None,
            screen: watch::Sender::new(Scene {
                is_still: true,
                changed: None,
                ..Scene::default()
            }),
            heard: None,
            log: Default::default(),
            is_undated: false,
            before_input: None,
            during_input: None,
            #[cfg(test)]
            quiet_until: None,
            at_question: None,
            #[cfg(test)]
            at_look: None,
            after_reading: None,
            #[cfg(test)]
            after_home_sample: None,
        })))
    }
}

impl Fake {
    pub fn with(trouble: Trouble) -> Self {
        let fake = Self::default();
        fake.trouble(trouble);
        fake
    }

    /// From now on.
    pub fn trouble(&self, trouble: Trouble) {
        self.state().trouble = trouble;
    }

    /// As slow as a real one.
    pub fn at_pace(pace: Pace) -> Self {
        let fake = Self::default();
        fake.state().pace = Some(pace);
        fake
    }

    #[cfg(test)]
    pub fn set_pace(&self, pace: Pace) {
        self.state().pace = Some(pace);
    }

    /// How often it was asked what is in front.
    pub fn questions(&self) -> usize {
        self.state().questions
    }

    /// How many of these questions did not wait until it was ready for an input.
    #[cfg(test)]
    pub fn asked_while_getting_ready(&self) -> usize {
        self.state().asked_meanwhile
    }

    /// How often it had to get ready for an input.
    #[cfg(test)]
    pub fn preparations(&self) -> usize {
        self.state().preparations
    }

    async fn takes(&self, time: impl FnOnce(Pace) -> Duration) {
        let pace = self.state().pace;
        if let Some(pace) = pace {
            tokio::time::sleep(time(pace)).await;
        }
    }

    /// What an input does to the screen, a moment later.
    fn moves(&self) {
        let (pace, screen) = {
            let state = self.state();
            let moves = state.trouble != Trouble::Frozen;
            (state.pace.filter(|_| moves), state.screen.clone())
        };
        let Some(pace) = pace else { return };
        tokio::spawn(async move {
            tokio::time::sleep(pace.change).await;
            let at = tokio::time::Instant::now();
            screen.send_replace(Scene {
                is_still: false,
                changed: Some(at),
                ..Scene::default()
            });
            tokio::time::sleep(pace.settle).await;
            screen.send_if_modified(|scene| {
                let is_last = scene.changed == Some(at);
                scene.is_still |= is_last;
                is_last
            });
        });
    }

    /// How many pictures it was asked for.
    pub fn looks(&self) -> usize {
        self.state().looks
    }

    /// Whether it was made ready for touches or keys and not released since.
    pub fn is_ready(&self) -> bool {
        self.state().ready
    }

    /// Whether its screen stream is open for people who watch.
    pub fn streams(&self) -> bool {
        self.state().streams
    }

    /// How often it was asked to open that or to leave it open.
    pub fn shown(&self) -> usize {
        self.state().shown
    }

    /// Whether our keyboard is connected, which hides the one on the screen.
    pub fn has_keys(&self) -> bool {
        self.state().has_keys
    }

    /// Of every app, in the next list that is asked for.
    pub fn has_apps_of_version(&self, version: &str) {
        self.state().version = Some(version.into());
    }

    /// The app `Example.com`, which has the ID `com.example.dotted`. The name is no ID, so
    /// the iPhone refuses to open that.
    pub fn has_an_app_with_a_dot(&self) {
        self.state().dotted = true;
    }

    /// What the Home Screen calls some apps, by bundle ID. `None`: it never answers that.
    pub fn calls_at_home(&self, names: Option<Vec<(&'static str, &'static str)>>) {
        self.state().at_home = names;
    }

    /// How often it was asked for that.
    pub fn asked_at_home(&self) -> usize {
        self.state().asked_at_home
    }

    /// How often it was asked for its apps.
    pub fn listings(&self) -> usize {
        self.state().listings
    }

    /// When the last of [`Self::actions`] began.
    pub fn acted(&self) -> Option<std::time::Instant> {
        self.state().acted
    }

    /// When each press of the Home button arrived.
    pub fn homes(&self) -> Vec<std::time::Instant> {
        self.state().homes.clone()
    }

    /// Every action that arrived, in order. A key counts when it goes down.
    pub fn actions(&self) -> Vec<String> {
        self.state().actions.clone()
    }

    /// How often something tried to connect.
    pub fn connections(&self) -> usize {
        self.state().connections
    }

    /// Whether a finger or a key is still down.
    pub fn is_held(&self) -> bool {
        let state = self.state();
        state.finger || !state.keys.is_empty()
    }

    #[cfg(test)]
    pub fn front_now(&self) -> Front {
        self.state().front.clone()
    }

    pub fn power(&self, power: Power) {
        self.state().power = power;
    }

    pub fn show(&self, front: Front) {
        self.state().front = front;
    }

    /// From now on it tells on its own what is in front, like a real one.
    pub fn tells(&self) {
        {
            let mut s = self.state();
            s.log = Default::default();
            s.heard = Some(watch::Sender::new(None));
        }
        let phone = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            while let Some(phone) = phone.upgrade().map(Self) {
                phone.tell();
                drop(phone);
                tokio::time::sleep(FRAME / 5).await;
            }
        });
    }

    /// A live listener with an initial process list and layout.
    #[cfg(test)]
    pub fn monitors_screen(&self) {
        self.tells();
        self.tell();
        self.state().log.reconciled();
    }

    /// Only the layout changes. iOS still names the app underneath.
    #[cfg(test)]
    pub fn covers_app(&self, tree: RawTree) {
        let mut state = self.state();
        state.tree = Some(tree);
        state.log.changed(false);
    }

    fn tell(&self) {
        let state = self.state();
        #[cfg(test)]
        if { state.quiet_until }.is_some_and(|until| tokio::time::Instant::now() < until) {
            return;
        }
        let Some(heard) = &state.heard else {
            return;
        };
        let (now, front) = (tokio::time::Instant::now(), state.front.clone());
        #[cfg(test)]
        let front = state.listener_front.clone().unwrap_or(front);
        let last = heard.borrow().clone().filter(|last| last.front == front);
        heard.send_modify(|slot| {
            #[cfg(test)]
            let cached = state.pending_keypad_list && state.listener_front.is_some();
            #[cfg(not(test))]
            let cached = false;
            if cached {
                state.log.record_cached(&front);
            } else {
                state.log.record(&front);
            }
            #[cfg(test)]
            if state.keypad.is_some() && !state.pending_keypad_list {
                state.log.reconciled();
            }
            let moving_since = None;
            #[cfg(test)]
            let moving_since = if (state.moving_keypad || state.pending_keypad_list)
                && matches!(front, Front::App(_))
            {
                Some(now)
            } else {
                moving_since
            };
            *slot = Some(Heard {
                front,
                since: last.map_or(now, |last| last.since),
                asked: now,
                moving_since,
            });
        });
    }

    /// Does this once while the iPhone gets ready for the next touch or key. By then
    /// everything was checked, and nothing was sent yet.
    #[cfg(test)]
    pub fn before_input(&self, act: impl FnOnce() + Send + 'static) {
        self.state().before_input = Some(Box::new(act));
    }

    /// Does this once, when the next action has arrived and is not answered yet.
    #[cfg(test)]
    pub fn during_input(&self, act: impl FnOnce() + Send + 'static) {
        self.state().during_input = Some(Box::new(act));
    }

    /// Does this once, when it is asked for the app in front for this time, from 1.
    #[cfg(test)]
    pub fn at_question(&self, number: usize, act: impl FnOnce() + Send + 'static) {
        self.state().at_question = Some((number, Box::new(act)));
    }

    /// Does this once, right before what the iPhone told is looked at for this time, from 1.
    #[cfg(test)]
    pub fn at_look(&self, number: usize, act: impl FnOnce() + Send + 'static) {
        self.state().at_look = Some((number, Box::new(act)));
    }

    /// Does this once, when the next list of elements was read and is about to arrive.
    #[cfg(test)]
    pub fn after_reading(&self, act: impl FnOnce() + Send + 'static) {
        self.state().after_reading = Some(Box::new(act));
    }

    #[cfg(test)]
    pub fn leaves_out_times(&self, is_undated: bool) {
        self.state().is_undated = is_undated;
    }

    #[cfg(test)]
    pub fn hide_changes(&self) {
        self.state().without_changes = true;
    }

    #[cfg(test)]
    pub fn stops_moving(&self) {
        self.state().screen_changes();
    }

    /// Changes what is in front as soon as the next picture is taken.
    pub fn show_during_look(&self, front: Front) {
        self.state().next_front = Some(front);
    }

    /// Changes apps as soon as the next tap ends.
    #[cfg(test)]
    pub fn show_after_lift(&self, front: Front) {
        self.state().after_lift = Some(front);
    }

    /// What reading its screen gives from now on.
    pub fn shows(&self, tree: RawTree) {
        self.state().tree = Some(tree);
    }

    /// Another app shows for a moment while the next picture is taken. By the next
    /// question, the one from before is back.
    pub fn flash_during_look(&self) {
        self.state().flashes = true;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn act(&self, action: String) -> Result<(), Fault> {
        let trouble = {
            let mut state = self.state();
            state.actions.push(action);
            state.acted = Some(std::time::Instant::now());
            match state.trouble {
                Trouble::LaterSilence if state.actions.len() > 1 => Trouble::Silence,
                trouble => trouble,
            }
        };
        let then = self.state().during_input.take();
        if let Some(then) = then {
            then();
        }
        match trouble {
            Trouble::Slow => tokio::time::sleep(SLOW).await,
            Trouble::AfterAction => return Err(Fault::Lost("the connection was lost".into())),
            Trouble::Silence => std::future::pending().await,
            _ => {}
        }
        Ok(())
    }

    fn before_action(&self) -> Result<(), Fault> {
        match self.state().trouble {
            Trouble::BeforeAction => Err(Fault::Failed("the connection was lost".into())),
            _ => Ok(()),
        }
    }
}

/// A picture as large as one from an iPhone, with an even background, a grid of
/// round buttons, some fine detail and something like a photo.
pub fn full_size() -> Vec<u8> {
    static PICTURE: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
        const WIDTH: usize = 1206;
        const HEIGHT: usize = 2622;
        const BUTTON: usize = 300;
        let mut data = Vec::with_capacity(WIDTH * HEIGHT * 4);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let from_middle = |at: usize| (at % BUTTON).abs_diff(BUTTON / 2);
                let (dx, dy) = (from_middle(x), from_middle(y));
                let is_button = y > HEIGHT / 2 && dx * dx + dy * dy < 130 * 130;
                let is_text = dx < 30 && dy < 40 && (x * x + y * 7) % 11 < 4;
                let noise = ((x * 31) ^ (y * 17)).wrapping_mul(2_654_435_761) >> 13;
                let shade = if (400..1000).contains(&y) {
                    (x / 8 + y / 16 + noise % 12) as u8
                } else if is_text {
                    255
                } else if is_button {
                    60 + (y / 40) as u8
                } else {
                    (y / 90) as u8
                };
                data.extend([shade, shade, shade.saturating_add(8), 255]);
            }
        }
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, WIDTH as u32, HEIGHT as u32);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().expect("a valid size");
        writer.write_image_data(&data).expect("enough data");
        drop(writer);
        png
    });
    PICTURE.clone()
}

/// Rounded, so that a calculated position reads like the intended one.
fn place(what: &str, at: Point) -> String {
    let short = |n: f64| (n * 1000.0).round() / 1000.0;
    format!("{what} {} {}", short(at.x()), short(at.y()))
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
        orientation: Some(Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements: vec![
            element("Pick", None, 100.0, 1),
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

impl Screen for Fake {
    /// Like a real one, it sends frames even when nothing changes.
    fn watch(&self) -> Viewer {
        let film = Film::default();
        let viewer = film.watch();
        let fake = self.clone();
        tokio::spawn(async move {
            while film.is_watched() {
                film.show(fake.state().frame());
                tokio::time::sleep(FRAME).await;
            }
        });
        viewer
    }

    /// Every frame is one.
    fn wants_key(&self) {}

    fn fronts(&self) -> Option<Fronts> {
        let is_telling = self.state().heard.is_some();
        if !is_telling {
            self.tells();
        }
        self.state().heard.as_ref().map(watch::Sender::subscribe)
    }
}

impl Connect for Fake {
    type Device = Self;

    async fn connect(&mut self, _: Say<'_>) -> Result<Self, Fault> {
        let mut state = self.state();
        state.connections += 1;
        if state.trouble == Trouble::Unreachable {
            return Err(Fault::Failed("there is no iPhone".into()));
        }
        Ok(self.clone())
    }

    fn film(&self) -> Option<Film> {
        Some(self.state().film.clone())
    }
}

impl Device for Fake {
    async fn confirm_release(&mut self) -> Result<(), Fault> {
        // Silence stalls the action itself. The separate lock query can
        // still answer after an interrupted action, unless the lift failed.
        let trouble = self.state().trouble;
        match trouble {
            Trouble::Unreachable => Err(Fault::Lost("the connection was lost".into())),
            Trouble::Lift => std::future::pending().await,
            _ => Ok(()),
        }
    }

    fn ask_power(&mut self) -> Powering {
        let power = self.state().power;
        Box::pin(async move { power })
    }

    fn ask_front(&mut self) -> Asking {
        let (pace, asking) = {
            let mut state = self.state();
            state.questions += 1;
            #[cfg(test)]
            if matches!(state.front, Front::App(_))
                && let Some(fault) = state.list_faults.pop_front()
            {
                return Box::pin(async { Err(fault) });
            }
            let questions = state.questions;
            let then = state.at_question.take_if(|(at, _)| *at == questions);
            let found = (state.pace, state.asking.clone());
            drop(state);
            if let Some((_, then)) = then {
                then();
            }
            found
        };
        let Some(pace) = pace else {
            let front = self.state().front.clone();
            return Box::pin(async { Ok(front) });
        };
        let phone = self.clone();
        Box::pin(async move {
            let _turn = asking.lock().await;
            let (was_preparing, before) = {
                let state = phone.state();
                (state.is_preparing, state.preparations)
            };
            // Two rounded sleeps would add a millisecond to odd list times.
            let end = tokio::time::Instant::now() + pace.front;
            tokio::time::sleep(pace.front / 2).await;
            let front = phone.state().front.clone();
            tokio::time::sleep_until(end).await;
            let mut state = phone.state();
            #[cfg(test)]
            if matches!(front, Front::App(_))
                && let Some(sample) = state.launch_samples.pop_front()
            {
                // Mirror the direct process service's history during a launch.
                if state.pending_keypad_list
                    && let Ok(front) = &sample
                {
                    state.log.answered(Some(front));
                    if *front == Front::Home
                        && let Some(then) = state.after_home_sample.take()
                    {
                        drop(state);
                        then();
                    }
                }
                return sample;
            }
            #[cfg(test)]
            if state.pending_keypad_list && state.front == front {
                state.pending_keypad_list = false;
            }
            if was_preparing || state.preparations > before {
                state.asked_meanwhile += 1;
            }
            Ok(front)
        })
    }

    #[cfg(test)]
    fn confirm_front(&mut self) -> Asking {
        let needs_list = {
            let s = self.state();
            s.dated_video.is_none() && !s.stationary
        };
        if needs_list {
            return self.ask_front();
        }
        let phone = self.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            Ok(phone.state().front.clone())
        })
    }

    fn read(&mut self) -> Reading {
        Box::pin(async { Err(Fault::Unsupported) })
    }

    fn ask_orientation(&mut self, ready: tokio::sync::oneshot::Receiver<()>) -> Turning {
        let phone = self.clone();
        Box::pin(async move {
            ready.await.ok()?;
            #[cfg(test)]
            if phone.state().no_surface {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            phone
                .state()
                .tree
                .as_ref()
                .map_or(Some(Orientation::Portrait), |tree| tree.orientation)
        })
    }

    #[cfg(test)]
    async fn element_identifier(&mut self, handle: &[u8]) -> Option<String> {
        let state = self.state();
        state
            .tree
            .as_ref()?
            .elements
            .iter()
            .find(|e| e.handle.as_deref() == Some(handle))?
            .identifier
            .clone()
    }

    #[cfg(test)]
    fn video_span(&self) -> Option<(tokio::time::Instant, tokio::time::Instant)> {
        Some((self.state().dated_video?, tokio::time::Instant::now()))
    }

    fn read_tree(&mut self, quick: bool) -> TreeReading {
        let mut state = self.state();
        if let Some(next) = state.next_front.take() {
            state.front = next;
        }
        let trouble = state.trouble;
        let tree = state.tree.clone();
        let then = state.after_reading.take();
        #[cfg(test)]
        let keypad = state
            .keypad
            .map(|_| if state.stationary { 1240 } else { 1597 });
        Box::pin(async move {
            match trouble {
                Trouble::NoText => return Err(Unread::ServiceMissing),
                Trouble::Slow => tokio::time::sleep(SLOW).await,
                _ => {}
            }
            #[cfg(test)]
            if let Some(ms) = keypad {
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            if let Some(then) = then {
                then();
            }
            Ok(tree.unwrap_or_else(|| elements(quick)))
        })
    }

    async fn clear(&mut self) {}

    async fn finish(&mut self) {}

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        self.state().looks += 1;
        self.takes(|pace| pace.picture).await;
        let mut state = self.state();
        if let Some(next) = state.next_front.take() {
            state.front = next;
        }
        if std::mem::take(&mut state.flashes) {
            state.screen_changes();
        }
        if state.trouble == Trouble::Look {
            return Err(Fault::Failed("no picture of \"Account 1234\"".into()));
        }
        if state.pace.is_some() {
            return Ok(full_size());
        }
        BASE64_STANDARD
            .decode(ONE_PIXEL)
            .map_err(|e| Fault::Failed(e.to_string()))
    }

    fn apps(&mut self) -> Listing {
        self.state().listings += 1;
        let is_silent = self.state().trouble == Trouble::Apps;
        let version = self.state().version.clone();
        let app = |name: &str, bundle_id: &str| App {
            name: name.into(),
            bundle_id: bundle_id.into(),
            version: version.clone(),
        };
        let mut apps = vec![
            app("Orchard", "com.example.orchard"),
            app("Passwords", "com.apple.Passwords"),
        ];
        #[cfg(test)]
        let cold = if self.state().keypad.is_some() {
            apps.push(app("Calculator", crate::elements::CALCULATOR));
            self.state().listings == 1
        } else {
            false
        };
        if self.state().dotted {
            apps.push(app("Example.com", "com.example.dotted"));
        }
        Box::pin(async move {
            if is_silent {
                std::future::pending::<()>().await;
            }
            #[cfg(test)]
            if cold {
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
            Ok(apps)
        })
    }

    fn home_names(&mut self) -> Naming {
        self.state().asked_at_home += 1;
        let names = self.state().at_home.clone();
        Box::pin(async move {
            let Some(names) = names else {
                return std::future::pending().await;
            };
            let named = |(id, name): (&str, &str)| AtHome {
                bundle_id: id.into(),
                name: name.into(),
            };
            names.into_iter().map(named).collect()
        })
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        self.before_action()?;
        if self.state().dotted && app.app == "Example.com" {
            return Err(Fault::Failed("the iPhone refused to open the app".into()));
        }
        if self.state().trouble == Trouble::Apps {
            std::future::pending::<()>().await;
        }
        let link = app
            .link
            .as_ref()
            .map_or(String::new(), |url| format!(" {url}"));
        self.act(format!("open {}{link}", app.app)).await?;
        self.takes(|pace| pace.launch).await;
        let mut state = self.state();
        if state.front != Front::Hidden {
            state.front = Front::App(app.app.clone());
            // Like the iPhone listener, require a post-arrival process list
            // and the next heartbeat before publishing a settled layout.
            #[cfg(test)]
            if state.no_surface && state.keypad.is_some() {
                state.pending_keypad_list = true;
            }
        }
        if state.pace.is_none() {
            state.screen_changes();
        }
        drop(state);
        self.moves();
        Ok(())
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        if self.state().trouble == Trouble::SlowStart {
            tokio::time::sleep(SLOW).await;
        }
        self.before_action()?;
        let then = self.state().before_input.take();
        if let Some(then) = then {
            then();
        }
        if !self.is_ready() {
            {
                let mut state = self.state();
                state.preparations += 1;
                state.is_preparing = true;
            }
            self.takes(|pace| pace.ready).await;
        }
        let mut state = self.state();
        state.is_preparing = false;
        state.ready = true;
        state.has_keys |= input == Input::Keys;
        Ok(())
    }

    async fn show(&mut self) -> Result<(), Fault> {
        let mut state = self.state();
        (state.ready, state.streams, state.has_keys) = (false, true, false);
        state.shown += 1;
        Ok(())
    }

    async fn release(&mut self) {
        let mut state = self.state();
        (state.ready, state.streams, state.has_keys) = (false, false, false);
    }

    async fn unplug_keys(&mut self) -> bool {
        self.state().has_keys = false;
        true
    }

    #[cfg(test)]
    fn needs_tap_frame(&self) -> bool {
        self.state().needs_frame
    }

    /// The detector knows nothing for sure until the picture is there.
    #[cfg(test)]
    fn request_tap_frame(&mut self, _until: tokio::time::Instant) {
        let now = tokio::time::Instant::now();
        let mut state = self.state();
        if !std::mem::take(&mut state.needs_frame) {
            return;
        }
        state.key_asked = Some((now, crate::control::KeyBy::Tap));
        let screen = state.screen.clone();
        drop(state);
        let scene = |is_still, at| Scene {
            is_still,
            changed: Some(at),
            settled: is_still.then_some(at),
        };
        screen.send_replace(scene(false, now));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(110)).await;
            screen.send_replace(scene(true, tokio::time::Instant::now()));
        });
    }

    #[cfg(test)]
    fn key_asked(&self) -> Option<(tokio::time::Instant, crate::control::KeyBy)> {
        self.state().key_asked
    }

    fn changes(&mut self) -> Option<Changes> {
        #[cfg(test)]
        if self.state().without_changes {
            return None;
        }
        Some(self.state().screen.subscribe())
    }

    #[cfg(test)]
    fn input_surface(&self) -> Option<(Front, crate::control::tree::Size)> {
        let state = self.state();
        state.keypad?;
        if state.no_surface {
            return None;
        }
        // The simulated display and foreground change independently of
        // video delivery and the notification queue.
        let tree = state.tree.as_ref()?;
        let (width, height) = tree.size?;
        Some((
            state.front.clone(),
            crate::control::tree::Size {
                width: Some(width),
                height: Some(height),
                orientation: Some(tree.orientation?),
            },
        ))
    }

    #[cfg(test)]
    fn stationary_frame(&self, came: tokio::time::Instant) -> bool {
        let state = self.state();
        if let Some(reel) = &state.reel {
            return !state.without_changes && reel.marker().is_some_and(|m| m.proves(came));
        }
        if state.pulsing {
            return !state.without_changes && state.frozen_frame == Some(came);
        }
        state.stationary
            && !state.without_changes
            && state.frozen_frame.is_none()
            && state
                .screen
                .borrow()
                .changed
                .is_some_and(|at| at + state.pace.unwrap().settle == came)
    }

    #[cfg(test)]
    fn launch_frame_start(&self) -> Option<tokio::time::Instant> {
        self.state().pending_marker
    }

    #[cfg(test)]
    fn video_skip(&self) -> crate::control::VideoSkip {
        self.state()
            .burst
            .as_ref()
            .and_then(|frame| frame.as_ref().err())
            .copied()
            .unwrap_or(crate::control::VideoSkip::NoKeyframe)
    }

    #[cfg(test)]
    fn tap_frame(&self) -> crate::control::TapFrame {
        let state = self.state();
        if state
            .decoding_until
            .is_some_and(|at| tokio::time::Instant::now() < at)
        {
            return crate::control::TapFrame::Missing;
        }
        let Some(pixel) = state.keypad else {
            return crate::control::TapFrame::Unsupported;
        };
        let mut came = state.frozen_frame.unwrap_or_else(tokio::time::Instant::now);
        if state.stationary && state.frozen_frame.is_none() {
            // One complete frame at settle, then no frames until the next change.
            let scene = *state.screen.borrow();
            let Some(at) = scene.changed.filter(|_| scene.is_still) else {
                return crate::control::TapFrame::Missing;
            };
            came = at + state.pace.unwrap().settle;
        }
        if let Some(burst) = &state.burst {
            // Replay the decoded pixels on the fake phone's settle clock.
            return match burst {
                Ok(crate::control::TapFrame::Current {
                    picture,
                    generation,
                    ..
                }) => crate::control::TapFrame::Current {
                    came,
                    generation: *generation,
                    picture: picture.clone(),
                },
                _ => crate::control::TapFrame::Missing,
            };
        }
        let width = match state.tree.as_ref().and_then(|t| t.size) {
            Some((428., _)) => 32,
            _ => 40,
        };
        let mut picture = rusty_h265::Picture::new(width, 64, 1, 8, 8);
        picture.planes[0].row_mut(6)[8] = state.display_pixel;
        picture.planes[0].row_mut(48)[8] = pixel;
        for (row, column, pixel) in &state.pixels {
            picture.planes[0].row_mut(*row)[*column] = *pixel;
        }
        crate::control::TapFrame::Current {
            came,
            generation: 1,
            picture: Arc::new(picture),
        }
    }

    fn is_flickering(&mut self) -> bool {
        #[cfg(test)]
        if self.state().stationary {
            // The detector can remember a previous status bar pulse.
            return true;
        }
        false
    }

    fn front_revision(&self) -> Option<crate::control::FrontRevision> {
        #[cfg(test)]
        {
            let mut state = self.state();
            if let Some((left, _)) = &mut state.at_look {
                *left -= 1;
            }
            let then = state.at_look.take_if(|(left, _)| *left == 0);
            drop(state);
            if let Some((_, then)) = then {
                then();
            }
        }
        let s = self.state();
        s.heard.as_ref().map(|_| s.log.revision())
    }

    fn fronts(&mut self) -> Option<Fronts> {
        let state = self.state();
        state.heard.as_ref().map(watch::Sender::subscribe)
    }

    fn is_reading_stuck(&self) -> bool {
        false
    }

    fn has_emoji_keyboard(&self) -> bool {
        false
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        let (name, front) = match button {
            Button::Home => ("home", Front::Home),
            Button::Lock => ("lock", Front::Locked),
            _ => return Err(Fault::Unsupported),
        };
        if down {
            if button == Button::Home {
                self.state().homes.push(std::time::Instant::now());
            }
            self.act(name.into()).await?;
            let mut state = self.state();
            state.front = front;
            state.screen_changes();
        }
        Ok(())
    }

    /// Whatever it is asked for.
    async fn focus(&mut self, _: &[u8]) -> Result<(), Fault> {
        Ok(())
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        self.takes(|pace| pace.touch).await;
        match touch {
            Touch::Down(at) => {
                self.state().finger = true;
                self.act(place("down", at)).await
            }
            Touch::Move(_) => Ok(()),
            Touch::Several(fingers) if fingers.are_down => {
                let is_down = std::mem::replace(&mut self.state().finger, true);
                if !is_down {
                    for at in fingers.at() {
                        self.act(place("down", *at)).await?;
                    }
                }
                Ok(())
            }
            Touch::Up(_) | Touch::Several(_) => {
                if self.state().trouble == Trouble::Lift {
                    std::future::pending::<()>().await;
                }
                let mut state = self.state();
                state.finger = false;
                match touch {
                    Touch::Several(fingers) => {
                        let ups = fingers.at().iter().map(|at| place("up", *at));
                        state.actions.extend(ups);
                    }
                    Touch::Down(at) | Touch::Move(at) | Touch::Up(at) => {
                        state.actions.push(place("up", at));
                    }
                }
                state.is_dark = !state.is_dark;
                #[cfg(test)]
                if let Some(front) = state.after_lift.take() {
                    state.front = front;
                }
                drop(state);
                self.moves();
                Ok(())
            }
        }
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        if down {
            self.state().keys.insert(usage);
            if usage >= FIRST_MODIFIER {
                // It writes nothing on its own.
                return Ok(());
            }
            self.takes(|pace| pace.touch).await;
            self.act(format!("key {usage}")).await?;
            self.moves();
            Ok(())
        } else {
            self.state().keys.remove(&usage);
            Ok(())
        }
    }

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        let new: Vec<u8> = {
            let mut state = self.state();
            state.keys.retain(|key| down.contains(key));
            let is_new = |key: &&u8| !state.keys.contains(key);
            down.iter().filter(is_new).copied().collect()
        };
        for key in new {
            self.key(key, true).await?;
        }
        Ok(())
    }

    async fn set_clipboard(&mut self, _: &str) -> Result<(), Fault> {
        Err(Fault::Unsupported)
    }
}

#[cfg(test)]
mod touch_boundaries {
    use super::*;
    use crate::control::{
        Batch, Control, Expect, Limits, Link, Outcome, Press, Reason, Step, Tap, Target, Wait,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::time::{Instant, timeout};

    const TARGET: &str = "com.example.target";

    async fn connected(phone: &Fake) -> Control {
        phone.show(Front::App(TARGET.into()));
        let control = Control::start(phone.clone(), Limits::default());
        timeout(Duration::from_secs(3), async {
            while !matches!(control.link(), Link::Up) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        control
    }

    fn touches(phone: &Fake) -> (usize, usize) {
        let actions = phone.actions();
        let count = |prefix: &str| actions.iter().filter(|a| a.starts_with(prefix)).count();
        (count("down "), count("up "))
    }

    #[tokio::test(start_paused = true)]
    async fn device550_stop_or_close_during_reconciliation_prevents_contact() {
        for close in [false, true] {
            let phone = Fake::default();
            let control = connected(&phone)
                .await
                .synchronizing("test", || Some(vec![]));
            phone.state().heard = Some(watch::Sender::new(None));
            phone.tell();
            let log = phone.state().log.clone();
            log.reconciled();
            phone.shows(RawTree {
                app_name: Some("Canvas".into()),
                size: Some((1., 1.)),
                orientation: Some(Orientation::Portrait),
                has_ended: true,
                ..Default::default()
            });
            let shot = control.capture().await.unwrap();
            control.accept_image(&shot);
            let decision = crate::control::PictureDecision {
                unused_watch: Some(control.picture_watch(shot.id).unwrap()),
                delivered_at: Instant::now(),
                original: shot.png.into(),
                canvas: None,
            };
            let (arrived, pending) = tokio::sync::oneshot::channel();
            phone.before_input(move || {
                log.app_state(Front::App(TARGET.into()), true, false);
                arrived.send(()).unwrap();
            });
            let tap = Tap {
                expect: Some(Expect::App(TARGET.into())),
                seen: Some(shot.id),
                target: Target::Point(Point::new(0.89, 0.265).unwrap()),
                press: Press::Once,
                wait: Wait::Sent,
            };
            let stop = async {
                pending.await.unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
                if close {
                    control.close().await
                } else {
                    control.stop().await
                }
            };
            let (report, released) = tokio::join!(control.tap_checked(tap, Some(decision)), stop);
            assert!(released);
            assert_eq!(report.outcome, Outcome::NotSent);
            assert_eq!(report.reason, Some(Reason::Interrupted));
            assert_eq!(touches(&phone), (0, 0));
        }
    }

    async fn confirm_during_permit(index: usize, change: Front) {
        let phone = Fake::default();
        let control = connected(&phone).await;
        phone.tells();
        phone.tell();
        let seen = control.capture().await.unwrap().id;
        let sent = Arc::new(AtomicUsize::new(0));
        let count = sent.clone();
        let device = phone.clone();
        let guarded = control.asking_first(move || {
            if count.fetch_add(1, Ordering::SeqCst) == index {
                // Join the publisher before allowing the worker to continue.
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            device.show(change.clone());
                            device.tell();
                        })
                        .join()
                        .unwrap();
                });
                let heard = device.state().heard.as_ref().unwrap().subscribe();
                assert_eq!(heard.borrow().as_ref().unwrap().front, change);
                assert_eq!(touches(&device), (index, index));
            }
            Ok(())
        });
        let tap = Step::Tap {
            target: Target::Point(Point::new(0.5, 0.5).unwrap()),
            press: Press::Once,
        };
        let report = guarded
            .batch(Batch {
                expect: Some(Expect::App(TARGET.into())),
                seen: Some(seen),
                steps: vec![tap; 2],
                ..Batch::default()
            })
            .await;
        let before_close = touches(&phone);
        assert!(control.close().await);
        assert_eq!(before_close, (index, index), "input after permit {index}");
        assert_eq!(sent.load(Ordering::SeqCst), index + 1);
        assert_eq!(touches(&phone), before_close);
        assert!(!phone.is_held());
        let stop = report.stopped.unwrap();
        assert_eq!(
            (stop.step, stop.more_sent, stop.report.outcome),
            (index, 0, Outcome::NotSent)
        );
    }

    #[tokio::test]
    async fn an_app_confirmed_during_permission_stops_the_first_down() {
        confirm_during_permit(0, Front::App("com.example.other".into())).await;
    }

    #[tokio::test]
    async fn an_app_confirmed_during_permission_stops_the_next_down() {
        confirm_during_permit(1, Front::App("com.example.other".into())).await;
    }

    #[tokio::test]
    async fn a_lock_confirmed_during_permission_stops_the_first_down() {
        confirm_during_permit(0, Front::Locked).await;
    }

    #[tokio::test]
    async fn unclear_news_during_permission_cannot_authorize_a_down() {
        confirm_during_permit(0, Front::Unclear("switching".into())).await;
    }

    async fn tap(control: &Control) -> crate::control::Report {
        control
            .tap(Tap {
                expect: Some(Expect::App(TARGET.into())),
                seen: Some(control.capture().await.unwrap().id),
                target: Target::Point(Point::new(0.5, 0.5).unwrap()),
                press: Press::Once,
                wait: Wait::Sent,
            })
            .await
    }

    #[derive(Clone, Copy, Debug)]
    enum DuringPermit {
        Replace,
        Remove,
        Return,
        Repeat,
    }

    async fn change_during_tap(change: DuringPermit, second: bool) {
        let phone = Fake::default();
        let control = connected(&phone).await;
        phone.state().heard = Some(watch::Sender::new(None));
        phone.tell();
        let device = phone.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let permits = calls.clone();
        let index = usize::from(second);
        let guarded = control.asking_first(move || {
            if permits.fetch_add(1, Ordering::SeqCst) == index {
                assert_eq!(touches(&device), (index, index));
                let old = device.state().heard.as_ref().unwrap().subscribe();
                match change {
                    DuringPermit::Replace | DuringPermit::Remove => {
                        let mut state = device.state();
                        state.heard = matches!(change, DuringPermit::Replace)
                            .then(|| watch::Sender::new(None));
                        state.log = Default::default();
                        assert!(old.has_changed().is_err());
                    }
                    DuringPermit::Return => {
                        device.show(Front::App("com.example.other".into()));
                        device.tell();
                        device.show(Front::App(TARGET.into()));
                        device.tell();
                    }
                    DuringPermit::Repeat => device.tell(),
                }
            }
            Ok(())
        });
        let sent = if second {
            let step = Step::Tap {
                target: Target::Point(Point::new(0.5, 0.5).unwrap()),
                press: Press::Once,
            };
            let report = guarded
                .batch(Batch {
                    expect: Some(Expect::App(TARGET.into())),
                    seen: Some(control.capture().await.unwrap().id),
                    steps: vec![step; 3],
                    ..Batch::default()
                })
                .await;
            if let Some(stop) = report.stopped {
                assert_eq!((stop.step, stop.more_sent), (index, 0));
                assert_eq!(stop.report.outcome, Outcome::NotSent);
                false
            } else {
                true
            }
        } else {
            let report = tap(&guarded).await;
            assert!(matches!(report.outcome, Outcome::Sent | Outcome::NotSent));
            report.outcome == Outcome::Sent
        };
        let count = touches(&phone);
        let allowed = matches!(change, DuringPermit::Repeat);
        let expected = if allowed && second {
            3
        } else {
            index + usize::from(allowed)
        };
        let total = calls.load(Ordering::SeqCst);
        assert!(!phone.is_held());
        assert_eq!(
            (count, sent),
            ((expected, expected), allowed),
            "{change:?} second={second} permits={total}"
        );
        assert_eq!(total, if allowed { expected } else { index + 1 });
        // A separate request can use a fresh answer after the interruption.
        if !allowed {
            tokio::time::advance(Limits::default().seen + Duration::from_secs(1)).await;
            let before = phone.questions();
            let device = phone.clone();
            let fresh = control.asking_first(move || {
                assert!(device.questions() > before);
                Ok(())
            });
            assert_eq!(tap(&fresh).await.outcome, Outcome::Sent);
            assert_eq!(touches(&phone), (expected + 1, expected + 1));
        }
        assert!(control.close().await);
        assert!(!phone.is_held());
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_single_replace() {
        change_during_tap(DuringPermit::Replace, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_batch_replace() {
        change_during_tap(DuringPermit::Replace, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_single_remove() {
        change_during_tap(DuringPermit::Remove, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_batch_remove() {
        change_during_tap(DuringPermit::Remove, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_single_return() {
        change_during_tap(DuringPermit::Return, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_batch_return() {
        change_during_tap(DuringPermit::Return, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_single_repeat() {
        change_during_tap(DuringPermit::Repeat, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn tap_permission_batch_repeat() {
        change_during_tap(DuringPermit::Repeat, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_post_tap_answer_does_not_cross_a_listener_replacement() {
        let phone = Fake::default();
        let control = connected(&phone).await;
        phone.state().heard = Some(watch::Sender::new(None));
        phone.tell();
        let old = phone.state().heard.as_ref().unwrap().subscribe();
        assert_eq!(tap(&control).await.outcome, Outcome::Sent);
        let asked = Instant::now();
        let questions = phone.questions();
        assert!(questions > 0);
        assert_eq!(touches(&phone), (1, 1));
        phone.state().heard = None;
        assert!(old.has_changed().is_err());
        let device = phone.clone();
        phone.before_input(move || {
            assert_eq!(device.questions(), questions);
            let mut state = device.state();
            state.log = Default::default();
            state.heard = Some(watch::Sender::new(None));
        });
        let next = tap(&control).await;
        let new = phone.state().heard.as_ref().unwrap().subscribe();
        assert!(!old.same_channel(&new) && new.borrow().is_none());
        assert!(asked.elapsed() < Duration::from_millis(500));
        assert_eq!(touches(&phone), (1, 1), "input before a fresh answer");
        assert_eq!(phone.questions(), questions);
        assert_eq!(
            (next.outcome, next.reason),
            (Outcome::NotSent, Some(Reason::Interrupted))
        );
        // An actual question on the new channel can authorize a new tap.
        let device = phone.clone();
        let fresh = control.asking_first(move || {
            assert!(device.questions() > questions);
            Ok(())
        });
        assert_eq!(tap(&fresh).await.outcome, Outcome::Sent);
        assert!(phone.questions() > questions);
        assert_eq!(touches(&phone), (2, 2));
        assert!(control.close().await);
        assert!(!phone.is_held());
    }

    fn pick(tree: &crate::control::tree::Tree) -> Result<String, String> {
        tree.elements
            .iter()
            .find(|item| item.name.as_deref() == Some("Pick"))
            .map(|item| item.id.clone())
            .ok_or_else(|| "missing button".into())
    }

    async fn replace_after_read(row: bool) {
        use crate::control::{TapRead, TapRow, tree::Read};
        let phone = Fake::default();
        let control = connected(&phone).await;
        phone.state().heard = Some(watch::Sender::new(None));
        phone.tell();
        assert_eq!(tap(&control).await.outcome, Outcome::Sent);
        tokio::time::advance(Limits::default().news + Duration::from_millis(1)).await;
        phone.tell();
        let old = phone.state().heard.as_ref().unwrap().subscribe();
        let scene = phone.state().screen.subscribe();
        let prior = *scene.borrow();
        let after_read = Arc::new(Mutex::new(None));
        let after = after_read.clone();
        let device = phone.clone();
        phone.after_reading(move || {
            *after.lock().unwrap() = Some((device.questions(), Instant::now()));
        });
        let device = phone.clone();
        phone.before_input(move || {
            let (at_read, at) = after_read.lock().unwrap().unwrap();
            assert_eq!(device.questions(), at_read + 1);
            assert!(at.elapsed() < Duration::from_millis(100));
            let mut state = device.state();
            assert!(prior.is_still);
            assert_eq!(*state.screen.borrow(), prior);
            state.log = Default::default();
            state.heard = Some(watch::Sender::new(None));
        });
        let how = Read {
            keep_out: vec!["com.example.excluded".into()],
            ..Read::default()
        };
        let expect = Some(Expect::App(TARGET.into()));
        let result = if row {
            let request = TapRow {
                how,
                expect,
                count: 2,
                retry_after: false,
                halt: Batch::default().halt,
            };
            let report = control
                .tap_row(request, |tree, _| Ok(vec![pick(tree)?; 2]))
                .await;
            report.taps.stopped.map(|stop| stop.report)
        } else {
            let request = TapRead {
                how,
                expect,
                seen: None,
                press: Press::Once,
                wait: Wait::Sent,
            };
            Some(control.tap_read(request, pick).await)
        };
        assert!(old.has_changed().is_err());
        assert!(scene.same_channel(&phone.state().screen.subscribe()));
        assert!(phone.state().heard.as_ref().unwrap().borrow().is_none());
        assert_eq!(touches(&phone), (1, 1), "input from a previous reading");
        let denied = result.unwrap();
        assert_eq!(
            (denied.outcome, denied.reason),
            (Outcome::NotSent, Some(Reason::Interrupted))
        );
        for _ in 0..2 {
            assert_eq!(tap(&control).await.outcome, Outcome::Sent);
        }
        assert_eq!(touches(&phone), (3, 3));
        assert!(control.close().await);
        assert!(!phone.is_held());
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_button_cannot_cross_a_listener_replacement() {
        replace_after_read(false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_row_cannot_cross_a_listener_replacement() {
        replace_after_read(true).await;
    }

    #[derive(Clone, Copy, Debug)]
    enum Video {
        StartsWhileArming,
        SettlesWhileArming,
        SettlesDuringReread,
        StartsDuringPermission,
        SettlesDuringPermission,
    }

    async fn pick_after_video_settles(video: Video) {
        use crate::{
            control::{TapRead, tree::Read},
            elements::{Lists, Wanted, with_hint},
        };
        use std::sync::atomic::AtomicBool;

        for replace in [false, true] {
            let phone = Fake::default();
            let control = connected(&phone).await;
            let mut menu = elements(true);
            menu.elements.truncate(1);
            menu.elements[0].name = Some("Recipes".into());
            phone.shows(menu.clone());
            let how = Read {
                reader: "agent".into(),
                quick: true,
                ..Read::default()
            };
            let tree = control.inspect_tree(how.clone()).await.unwrap();
            let mut lists = Lists::default();
            let list = lists.add(&tree, "").unwrap();
            tree.told.set();
            let (named, _, layout) = lists.resolve(&list.screen, 1).unwrap();
            assert_eq!(named.name, "Recipes");
            let tap = TapRead {
                how,
                seen: named.screen.clone(),
                expect: Some(Expect::App(TARGET.into())),
                press: Press::Once,
                wait: Wait::Sent,
            };

            // The first scan has no still video. The second still says Recipes.
            if matches!(
                video,
                Video::StartsWhileArming | Video::StartsDuringPermission
            ) {
                phone.hide_changes();
            } else {
                phone.state().screen.send_replace(Scene::default());
            }
            let reread = Arc::new(AtomicBool::new(false));
            let read = reread.clone();
            let device = phone.clone();
            phone.before_input(move || {
                if matches!(video, Video::StartsWhileArming | Video::SettlesWhileArming) {
                    device.state().without_changes = false;
                    device.stops_moving();
                }
                let later = device.clone();
                device.after_reading(move || {
                    if matches!(video, Video::SettlesDuringReread) {
                        // Motion began earlier. Only the end of motion is new.
                        later.state().screen.send_modify(|scene| {
                            scene.is_still = true;
                            scene.settled = Some(Instant::now());
                        });
                    }
                    read.store(true, Ordering::SeqCst);
                });
            });
            // The last permission check runs after selection, before down.
            let device = phone.clone();
            menu.elements[0].name = Some("Delete".into());
            let guarded = control.asking_first(move || {
                assert!(reread.load(Ordering::SeqCst));
                if replace {
                    device.shows(menu.clone());
                    device.state().without_changes = false;
                    device.stops_moving();
                }
                Ok(())
            });
            let (key, lookup, _) = with_hint(Wanted::Named(named));
            let report = guarded
                .tap_with_hint(tap, key, Some(layout), move |tree, hint| {
                    lookup.choose(tree, hint)
                })
                .await;
            if replace {
                assert_eq!(
                    phone.state().tree.as_ref().unwrap().elements[0]
                        .name
                        .as_deref(),
                    Some("Delete")
                );
                assert_eq!(touches(&phone), (0, 0), "{video:?}");
                assert_eq!(
                    (report.outcome, report.reason),
                    (Outcome::NotSent, Some(Reason::Interrupted))
                );
            } else {
                assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
                assert_eq!(touches(&phone), (1, 1));
            }
            assert!(control.close().await);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_numbered_tap_watches_video_that_starts_while_arming() {
        pick_after_video_settles(Video::StartsWhileArming).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_numbered_tap_watches_video_that_stops_moving_while_arming() {
        pick_after_video_settles(Video::SettlesWhileArming).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_numbered_tap_watches_video_that_settles_during_the_second_read() {
        pick_after_video_settles(Video::SettlesDuringReread).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_numbered_tap_stops_if_video_first_changes_during_permission() {
        pick_after_video_settles(Video::StartsDuringPermission).await;
        pick_after_video_settles(Video::SettlesDuringPermission).await;
    }

    async fn permit_deadline(expire: Option<usize>) {
        let phone = Fake::default();
        let control = connected(&phone).await;
        let seen = control.capture().await.unwrap().id;
        let count = Arc::new(AtomicUsize::new(0));
        let next = count.clone();
        let device = phone.clone();
        let limit = Duration::from_secs(1);
        let start = Instant::now();
        let guarded = control.asking_first(move || {
            let index = next.fetch_add(1, Ordering::SeqCst);
            assert!(start.elapsed() < limit);
            if expire == Some(index) {
                // The worker set its deadline before entering this callback.
                let entered = Instant::now();
                std::thread::sleep(limit);
                assert!(entered.elapsed() >= limit);
                assert_eq!(touches(&device), (index, index));
            }
            Ok(())
        });
        let tap = Step::Tap {
            target: Target::Point(Point::new(0.5, 0.5).unwrap()),
            press: Press::Once,
        };
        let report = guarded
            .batch(Batch {
                time: Some(limit),
                expect: Some(Expect::App(TARGET.into())),
                seen: Some(seen),
                steps: vec![tap; 2],
                ..Batch::default()
            })
            .await;
        let delivered = touches(&phone);
        assert!(control.close().await);
        assert!(!phone.is_held());
        let sent = expire.unwrap_or(2);
        assert_eq!(count.load(Ordering::SeqCst), expire.map_or(2, |i| i + 1));
        assert_eq!(delivered, (sent, sent), "input after the permit deadline");
        assert_eq!(touches(&phone), delivered);
        if let Some(i) = expire {
            let stop = report.stopped.unwrap();
            assert_eq!(
                (
                    stop.step,
                    stop.more_sent,
                    stop.report.outcome,
                    stop.report.reason
                ),
                (i, 0, Outcome::NotSent, Some(Reason::OutOfTime))
            );
        } else {
            assert!(report.stopped.is_none());
            assert_eq!(report.done.len(), 2);
        }
    }

    #[tokio::test]
    async fn a_late_permit_stops_the_first_down() {
        permit_deadline(Some(0)).await;
    }
    #[tokio::test]
    async fn a_late_permit_stops_the_next_down() {
        permit_deadline(Some(1)).await;
    }
    #[tokio::test]
    async fn timely_permits_allow_both_taps() {
        permit_deadline(None).await;
    }
}
