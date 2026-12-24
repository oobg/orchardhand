//! A pretend iPhone, for trying and testing the server. It only remembers what
//! it was asked to do.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use base64::{Engine, prelude::BASE64_STANDARD};
use tokio::sync::{broadcast, watch};

use crate::{
    control::{
        App, Asking, Button, Changes, Connect, Device, Fault, Front, Input, Launch, Reading, Say,
        Scene, Touch, TreeReading,
        tree::{RawElement, RawTree, Unread},
    },
    phone::Point,
    serve::view::{Frame, Screen},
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
}

struct State {
    trouble: Trouble,
    front: Front,
    next_front: Option<Front>,
    tree: Option<RawTree>,
    actions: Vec<String>,
    connections: usize,
    looks: usize,
    ready: bool,
    finger: bool,
    keys: BTreeSet<u8>,
    /// Every tap changes between the light and the dark screen.
    is_dark: bool,
    /// It only changes at once, when something is opened.
    screen: watch::Sender<Scene>,
}

impl State {
    fn picture(&self) -> (&'static [u8], &'static [u8]) {
        if self.is_dark { DARK } else { LIGHT }
    }

    fn frame(&self) -> Frame {
        Frame {
            is_key: true,
            data: self.picture().0.into(),
        }
    }

    fn screen_changes(&self) {
        if self.trouble != Trouble::Frozen {
            self.screen.send_replace(Scene {
                is_still: self.trouble != Trouble::Playing,
                changed: Some(tokio::time::Instant::now()),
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
            trouble: Trouble::None,
            front: Front::App("com.example.orchard".into()),
            next_front: None,
            tree: None,
            actions: Vec::new(),
            connections: 0,
            looks: 0,
            ready: false,
            finger: false,
            keys: BTreeSet::new(),
            is_dark: false,
            screen: watch::Sender::new(Scene {
                is_still: true,
                changed: None,
            }),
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

    /// How many pictures it was asked for.
    pub fn looks(&self) -> usize {
        self.state().looks
    }

    /// Whether it was made ready for touches or keys and not released since.
    pub fn is_ready(&self) -> bool {
        self.state().ready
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

    pub fn show(&self, front: Front) {
        self.state().front = front;
    }

    #[cfg(test)]
    pub fn stops_moving(&self) {
        self.state().screen_changes();
    }

    /// Changes what is in front as soon as the next picture is taken.
    pub fn show_during_look(&self, front: Front) {
        self.state().next_front = Some(front);
    }

    /// What reading its screen gives from now on.
    pub fn shows(&self, tree: RawTree) {
        self.state().tree = Some(tree);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn act(&self, action: String) -> Result<(), Fault> {
        let trouble = {
            let mut state = self.state();
            state.actions.push(action);
            match state.trouble {
                Trouble::LaterSilence if state.actions.len() > 1 => Trouble::Silence,
                trouble => trouble,
            }
        };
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
    fn watch(&self) -> broadcast::Receiver<Frame> {
        let (frames, watching) = broadcast::channel(4);
        let fake = self.clone();
        tokio::spawn(async move {
            loop {
                let frame = fake.state().frame();
                if frames.send(frame).is_err() {
                    break; // nobody watches any more
                }
                tokio::time::sleep(FRAME).await;
            }
        });
        watching
    }

    fn still(&self) -> Option<Vec<u8>> {
        Some(self.state().picture().1.into())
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
}

impl Device for Fake {
    fn ask_front(&mut self) -> Asking {
        let front = self.state().front.clone();
        Box::pin(async { Ok(front) })
    }

    fn read(&mut self) -> Reading {
        Box::pin(async { Err(Fault::Unsupported) })
    }

    fn read_tree(&mut self, quick: bool) -> TreeReading {
        let mut state = self.state();
        if let Some(next) = state.next_front.take() {
            state.front = next;
        }
        let trouble = state.trouble;
        let tree = state.tree.clone();
        Box::pin(async move {
            match trouble {
                Trouble::NoText => return Err(Unread::ServiceMissing),
                Trouble::Slow => tokio::time::sleep(SLOW).await,
                _ => {}
            }
            Ok(tree.unwrap_or_else(|| elements(quick)))
        })
    }

    async fn finish(&mut self) {}

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        let mut state = self.state();
        state.looks += 1;
        if let Some(next) = state.next_front.take() {
            state.front = next;
        }
        if state.trouble == Trouble::Look {
            return Err(Fault::Failed("no picture of \"Account 1234\"".into()));
        }
        BASE64_STANDARD
            .decode(ONE_PIXEL)
            .map_err(|e| Fault::Failed(e.to_string()))
    }

    async fn apps(&mut self) -> Result<Vec<App>, Fault> {
        let app = |name: &str, bundle_id: &str| App {
            name: name.into(),
            bundle_id: bundle_id.into(),
        };
        Ok(vec![
            app("Orchard", "com.example.orchard"),
            app("Passwords", "com.apple.Passwords"),
        ])
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        self.before_action()?;
        self.act(format!("open {}", app.app)).await?;
        let mut state = self.state();
        if state.front != Front::Hidden {
            state.front = Front::App(app.app.clone());
        }
        state.screen_changes();
        Ok(())
    }

    async fn arm(&mut self, _: Input) -> Result<(), Fault> {
        if self.state().trouble == Trouble::SlowStart {
            tokio::time::sleep(SLOW).await;
        }
        self.before_action()?;
        self.state().ready = true;
        Ok(())
    }

    async fn release(&mut self) {
        self.state().ready = false;
    }

    fn changes(&mut self) -> Option<Changes> {
        Some(self.state().screen.subscribe())
    }

    fn has_emoji_keyboard(&self) -> bool {
        false
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        if button != Button::Home {
            return Err(Fault::Unsupported);
        }
        if down {
            self.act("home".into()).await?;
            let mut state = self.state();
            state.front = Front::Home;
            state.screen_changes();
        }
        Ok(())
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        match touch {
            Touch::Down(at) => {
                self.state().finger = true;
                self.act(place("down", at)).await
            }
            Touch::Move(_) => Ok(()),
            Touch::Up(at) => {
                if self.state().trouble == Trouble::Lift {
                    std::future::pending::<()>().await;
                }
                let mut state = self.state();
                state.finger = false;
                state.actions.push(place("up", at));
                state.is_dark = !state.is_dark;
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
            self.act(format!("key {usage}")).await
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
