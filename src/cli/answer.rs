//! What a command asks for and what comes back. Both can be sent to another
//! process as they are.

use serde::{Deserialize, Serialize};

use crate::control::{Front, Outcome, Reason};

/// `capture` names the picture the caller has just looked at. Without it, the
/// last picture that was handed out counts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    Apps,
    Screen,
    Tap {
        x: f64,
        y: f64,
        press: Press,
        wait: Wait,
        capture: Option<String>,
        show: bool,
    },
    Swipe {
        way: Way,
        capture: Option<String>,
        show: bool,
    },
    Type {
        text: String,
        keyboard: Option<Keyboard>,
        capture: Option<String>,
        show: bool,
    },
    /// A bundle ID, or the exact name of an app.
    Open {
        app: String,
        show: bool,
    },
    /// Several steps without coming back in between.
    Batch {
        steps: Vec<Move>,
        capture: Option<String>,
        show: bool,
    },
}

/// A step of [`Request::Batch`].
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Move {
    Tap {
        x: f64,
        y: f64,
        press: Press,
    },
    Swipe {
        way: Way,
    },
    Type {
        text: String,
        keyboard: Option<Keyboard>,
    },
    Open {
        app: String,
    },
    Wait {
        seconds: f64,
    },
}

impl Request {
    pub fn is_input(&self) -> bool {
        !matches!(self, Self::Apps | Self::Screen)
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    Once,
    Twice,
    Seconds(f64),
}

impl Press {
    pub fn from_options(double: bool, hold: Option<f64>) -> Self {
        match hold {
            Some(seconds) => Self::Seconds(seconds),
            None if double => Self::Twice,
            None => Self::Once,
        }
    }
}

/// When a tap comes back. A picture of the result takes longer than both.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    /// As soon as it left this computer
    Sent,
    /// Once the screen changed, or did not within a second
    Seen,
}

/// Where the finger moves.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Shows what is further down
    Up,
    /// Shows what is further up
    Down,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Keyboard {
    Korean,
    English,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// Something was looked up, and nothing was sent.
    Ok,
    Failed,
    Sent,
    NotSent,
    Unknown,
    /// Some steps went out and the rest did not, so do not repeat all of them.
    Partial,
}

impl Ending {
    /// 2 is for wrong arguments, as in most programs.
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Ok | Self::Sent => 0,
            Self::Failed => 1,
            Self::NotSent => 3,
            Self::Unknown => 4,
            Self::Partial => 5,
        }
    }
}

impl From<Outcome> for Ending {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Sent => Self::Sent,
            Outcome::NotSent => Self::NotSent,
            Outcome::Unknown => Self::Unknown,
        }
    }
}

/// `code` is for programs and stays the same. `message` is for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Why {
    pub code: String,
    pub message: String,
}

impl Why {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// The text of these leaves out which app is in front, because it may be one
/// that the owner protects.
impl From<&Reason> for Why {
    fn from(reason: &Reason) -> Self {
        const LOOK: &str =
            "take a new picture with `ohand screen --image`, look at it, and try again";
        let code = match reason {
            Reason::NotConnected(_) => "not_connected",
            Reason::Busy | Reason::Waited => "busy",
            Reason::LookFirst => {
                return Self::new(
                    "look_first",
                    format!("an earlier input may or may not have arrived; {LOOK}"),
                );
            }
            Reason::MayBeCovered | Reason::NeedsNewCapture => {
                return Self::new(
                    "old_capture",
                    format!("the last picture is too old or was already used; {LOOK}"),
                );
            }
            Reason::WrongApp {
                actual: Front::Locked,
                ..
            } => "locked",
            Reason::WrongApp { .. } => {
                return Self::new(
                    "wrong_app",
                    format!("the app in front is not the one in that picture; {LOOK}"),
                );
            }
            Reason::AppHidden => "app_hidden",
            Reason::AppNotChecked => "app_not_checked",
            Reason::KeyboardUnknown | Reason::NoScreen(_) => "screen_unreadable",
            Reason::CannotType(_) => "cannot_type",
            Reason::Invalid(_) => "invalid",
            Reason::AppChoice(_) => {
                return Self::new(
                    "app_not_found",
                    "not exactly one app has that name; use a bundle ID from `ohand apps`",
                );
            }
            Reason::NotInFront(_) => "not_in_front",
            Reason::OutOfTime | Reason::TooSlow => "timeout",
            Reason::Interrupted | Reason::Halted => "stopped",
            Reason::Phone(_) => "iphone",
            _ => "refused",
        };
        Self::new(code, reason.to_string())
    }
}

/// The same words as in the events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Noticed {
    Seen,
    NoChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub name: String,
    pub bundle_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub step: String,
    pub ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub outcome: Ending,
    pub reason: Option<Why>,
    /// The number of this input in `ohand events`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub input: Option<u64>,
    /// What was noticed after a tap. Neither proves what the tap did.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub state: Option<Noticed>,
    /// The app in front, when the iPhone says it and the owner does not protect it.
    pub app: Option<String>,
    /// Names the picture in `png` for the next input.
    pub capture: Option<String>,
    /// For several steps: how many were done.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub done: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub apps: Option<Vec<Installed>>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub timing: Vec<Step>,
    /// Travels beside the rest.
    #[serde(skip)]
    pub png: Option<Vec<u8>>,
}

impl Answer {
    pub fn new(outcome: Ending, reason: Option<Why>) -> Self {
        Self {
            outcome,
            reason,
            input: None,
            state: None,
            app: None,
            capture: None,
            done: None,
            apps: None,
            timing: Vec::new(),
            png: None,
        }
    }

    /// Nothing was sent, for this reason.
    pub fn refused(request: &Request, why: Why) -> Self {
        let outcome = if request.is_input() {
            Ending::NotSent
        } else {
            Ending::Failed
        };
        Self::new(outcome, Some(why))
    }
}
