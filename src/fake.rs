//! A pretend iPhone, for trying and testing the server. It only remembers what
//! it was asked to do.

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use base64::{Engine, prelude::BASE64_STANDARD};

use crate::phone::{Error, Node, Phone, Point, Reach, Result};

const ONE_PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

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
    /// An action takes a while before it is done.
    Slow,
    /// A look fails with an error that quotes the screen.
    Look,
}

#[derive(Default)]
struct State {
    trouble: Trouble,
    front: Option<String>,
    next_front: Option<String>,
    actions: Vec<String>,
    connections: usize,
}

/// Clones are the same iPhone.
#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>);

impl Default for Fake {
    fn default() -> Self {
        let state = State {
            front: Some("com.example.orchard".into()),
            ..State::default()
        };
        Self(Arc::new(Mutex::new(state)))
    }
}

impl Fake {
    pub fn with(trouble: Trouble) -> Self {
        let fake = Self::default();
        fake.state().trouble = trouble;
        fake
    }

    /// Every action that arrived, in order.
    pub fn actions(&self) -> Vec<String> {
        self.state().actions.clone()
    }

    /// How often something connected, even without doing anything.
    pub fn connections(&self) -> usize {
        self.state().connections
    }

    /// Put an app in front. `None`: nobody can tell which.
    pub fn show(&self, bundle_id: Option<&str>) {
        self.state().front = bundle_id.map(Into::into);
    }

    /// Put an app in front as soon as the next picture is taken.
    pub fn show_during_look(&self, bundle_id: &str) {
        self.state().next_front = Some(bundle_id.into());
    }

    fn look(&self) -> Result<()> {
        let mut state = self.state();
        if let Some(next) = state.next_front.take() {
            state.front = Some(next);
        }
        if state.trouble == Trouble::Look {
            return Err(Error::Device("cannot read \"Pick an apple\"".into()));
        }
        Ok(())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn act(&self, action: String) -> Result<()> {
        if self.state().trouble == Trouble::Slow {
            tokio::time::sleep(SLOW).await;
        }
        let trouble = {
            let mut state = self.state();
            if state.trouble == Trouble::BeforeAction {
                return Err(Error::Connect("the connection was lost".into()));
            }
            state.actions.push(action);
            state.trouble
        };
        match trouble {
            Trouble::AfterAction => Err(Error::Uncertain("the connection was lost".into())),
            Trouble::Silence => std::future::pending().await,
            _ => Ok(()),
        }
    }
}

impl Reach for Fake {
    type Phone = Self;

    async fn reach(&self) -> Result<Self> {
        let mut state = self.state();
        state.connections += 1;
        if state.trouble == Trouble::Unreachable {
            return Err(Error::Connect("there is no iPhone".into()));
        }
        Ok(self.clone())
    }
}

impl Phone for Fake {
    async fn status(&mut self) -> Result<String> {
        Ok("ready (fake, no real iPhone)".into())
    }

    async fn front_app(&mut self) -> Result<String> {
        let front = self.state().front.clone();
        front.ok_or_else(|| Error::Device("nobody can tell".into()))
    }

    async fn read(&mut self) -> Result<Vec<Node>> {
        self.look()?;
        Ok(vec![Node {
            kind: "Button".into(),
            label: "Pick an apple".into(),
            center: Point::new(0.5, 0.25)?,
        }])
    }

    async fn screenshot(&mut self) -> Result<Vec<u8>> {
        self.look()?;
        BASE64_STANDARD
            .decode(ONE_PIXEL)
            .map_err(|e| Error::Device(e.to_string()))
    }

    async fn tap(&mut self, at: Point) -> Result<()> {
        self.act(format!("tap {} {}", at.x(), at.y())).await
    }

    async fn open(&mut self, bundle_id: &str) -> Result<()> {
        self.act(format!("open {bundle_id}")).await?;
        self.show(Some(bundle_id));
        Ok(())
    }

    async fn lock(&mut self) -> Result<()> {
        self.act("lock".into()).await
    }

    async fn type_text(&mut self, text: &str) -> Result<()> {
        self.act(format!("type {text}")).await
    }
}
