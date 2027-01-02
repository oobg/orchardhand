//! What a command asks for and what comes back. Both can be sent to another
//! process as they are.

use serde::{Deserialize, Serialize};

use super::{calls::Call, reason::Code, zones::Zone};
use crate::{
    check::{Language, Refusal},
    control::{self, Asks, Front, Outcome, Reason, tree::Unread},
    elements::{
        self, Bounds, Choice, Kind, List, Named, NoPick, Part, Row, Spot, Unclear, Unfit, Wanted,
    },
    phone,
};

const ON_THE_IPHONE: &str = "Answer it on the iPhone. Until then nothing can be shown or pressed";
const ONLY_NAMED_INSIDE: &str =
    "--in needs --name or a place such as @calc.7, because a point is in one place already";

/// `capture` names the picture the caller has just looked at. Without it, the
/// last picture that was handed out counts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    Apps,
    /// Check that a complete reading came back, without passing it on.
    CheckScreen,
    /// One press in an already empty Calculator, with a check of the display.
    TrySeven,
    Screen,
    /// The elements on the screen as text, one per line, or as `ohand.tree` JSON.
    Read {
        json: bool,
        /// Wait for the identifiers, which some apps never send.
        ids: bool,
        /// Only as text.
        part: Part,
    },
    /// A short list of what can be tapped.
    Choices {
        goal: String,
    },
    /// Taps what has this number in such a list.
    Pick {
        screen: String,
        number: usize,
        press: Press,
        /// Come back with the next list.
        look: bool,
        /// For the next list. Without it, the goal of this one.
        goal: Option<String>,
    },
    /// What one element says now. For whoever waits until that changes.
    Glance {
        named: Named,
    },
    /// Only a known switch under Settings guide access.
    GuideSwitch {
        name: String,
    },
    TrackedSwitch {
        name: String,
    },
    /// Focus only while the observed Settings switch still matches.
    GuideFocus {
        lease: super::rules::GuideLease,
        name: String,
        before: Box<GuideSwitch>,
    },
    /// Accessibility problems on the screen, without the names on it.
    Check {
        json: bool,
    },
    /// Reads the screen right before it, so it needs no picture.
    TapNamed {
        named: Named,
        press: Press,
        wait: Wait,
        show: bool,
    },
    /// What would find this again later. Nothing is tapped.
    Spot {
        named: Named,
    },
    /// Like [`Request::TapNamed`], for what [`Request::Spot`] found.
    TapSpot {
        spot: Spot,
        press: Press,
        wait: Wait,
        show: bool,
    },
    /// The same for either, only inside of a zone.
    TapInside {
        wanted: Wanted,
        press: Press,
        wait: Wait,
        show: bool,
    },
    /// Like [`Request::Tap`], at a point this far to the right of a saved place and below it.
    TapBeside {
        spot: Spot,
        by: (f64, f64),
        press: Press,
        wait: Wait,
        capture: Option<String>,
        show: bool,
    },
    Tap {
        x: f64,
        y: f64,
        press: Press,
        wait: Wait,
        capture: Option<String>,
        show: bool,
    },
    /// Moves the accessibility focus there, and presses nothing.
    Focus {
        named: Named,
    },
    /// Moves a slider and reads its value again.
    Slide {
        named: Named,
        /// In percent.
        to: u8,
    },
    /// Without a picture, on the screen that was read under this number.
    SwipeRead {
        way: Way,
        screen: String,
        show: bool,
        /// Read the screen afterwards.
        read: bool,
    },
    /// The same for a text. Only into the field that had the cursor there.
    TypeRead {
        text: String,
        screen: String,
        keep_words: bool,
        show: bool,
    },
    Swipe {
        path: Path,
        capture: Option<String>,
        show: bool,
    },
    Key {
        key: Key,
        capture: Option<String>,
        show: bool,
    },
    Type {
        text: String,
        keyboard: Option<Keyboard>,
        keep_words: bool,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        paste: bool,
        capture: Option<String>,
        show: bool,
    },
    /// Types the password of an entry that the owner allowed. There is never a password in
    /// here, only the name.
    Login {
        entry: String,
        /// Press Return after it.
        submit: bool,
    },
    /// A bundle ID, or the name of an app.
    Open {
        app: String,
        show: bool,
    },
    /// The same with a web address for the app, which has to be a bundle ID.
    Link {
        app: String,
        url: String,
        show: bool,
    },
    /// The same with a link, as an agent may give one. See [`crate::app_link`].
    Follow {
        app: String,
        link: String,
        show: bool,
    },
    Go {
        to: Go,
        show: bool,
    },
    /// Presses keys of a calculator one after the other, with one reading before the first
    /// and one after the last.
    Keys {
        row: Row,
        show: bool,
    },
    /// An optional launch followed by names on one screen.
    Taps {
        steps: Vec<Move>,
        show: bool,
        read: bool,
    },
    /// Several steps without coming back in between.
    Batch {
        steps: Vec<Move>,
        capture: Option<String>,
        show: bool,
        /// A fresh, protected text reading after a successful run.
        #[serde(default)]
        read: bool,
    },
    /// What a [`Request::Batch`] with these would say before its first step. Nothing is sent.
    CheckRun {
        steps: Vec<Move>,
        capture: Option<String>,
    },
    /// Whether a [`Request::Login`] could begin now. The vault is never asked.
    CheckLogin {
        entry: String,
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
    /// What has this name on the screen right before it.
    TapNamed {
        name: String,
        kind: Option<Kind>,
        press: Press,
    },
    /// The same for a saved place.
    TapSpot {
        spot: Spot,
        press: Press,
    },
    /// The same for either, only inside of a zone.
    TapInside {
        wanted: Wanted,
        press: Press,
    },
    /// Not inside of a zone.
    Swipe {
        path: Path,
    },
    Type {
        text: String,
        keyboard: Option<Keyboard>,
        /// Only into the field with this name.
        into: Option<Named>,
    },
    /// Behind a text, in the same field.
    Key {
        key: Key,
    },
    Open {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
    Go {
        to: Go,
    },
    Wait {
        seconds: f64,
    },
}

impl Request {
    pub fn is_input(&self) -> bool {
        !matches!(
            self,
            Self::Apps
                | Self::CheckScreen
                | Self::Screen
                | Self::Read { .. }
                | Self::Choices { .. }
                | Self::Spot { .. }
                | Self::Glance { .. }
                | Self::GuideSwitch { .. }
                | Self::TrackedSwitch { .. }
                | Self::Check { .. }
                | Self::CheckRun { .. }
                | Self::CheckLogin { .. }
        )
    }

    /// Whether it is a tap that comes back once the screen changed, without a
    /// picture that would show it.
    pub fn watches(&self) -> bool {
        let (Self::TapNamed { wait, show, .. }
        | Self::TapSpot { wait, show, .. }
        | Self::TapInside { wait, show, .. }
        | Self::TapBeside { wait, show, .. }
        | Self::Tap { wait, show, .. }) = self
        else {
            return false;
        };
        *wait == Wait::Seen && !show
    }

    /// What can be refused before it waits for the iPhone.
    pub fn check_size(&self) -> Result<(), Why> {
        let goal = match self {
            Self::Choices { goal } => goal,
            Self::Pick {
                goal: Some(goal), ..
            } => goal,
            _ => return Ok(()),
        };
        elements::check_goal(goal).map_err(|why| Why::new(Code::Invalid, why))
    }

    /// Turning the screen off shows and sends nothing, so the owner can always do
    /// it, also after `ohand take`.
    pub fn only_locks(&self) -> bool {
        matches!(self, Self::Key { key: Key::Lock, .. })
    }
}

impl Move {
    /// The same tap, only inside of these.
    pub fn inside(self, zones: Vec<Bounds>) -> phone::Result<Self> {
        let (wanted, press) = match self {
            Self::TapNamed { name, kind, press } => (Wanted::Named(Named::only(name, kind)), press),
            Self::TapSpot { spot, press } => (Wanted::Spot(spot), press),
            _ => return Err(phone::Error::Invalid(ONLY_NAMED_INSIDE.into())),
        };
        let wanted = Wanted::Inside(Box::new(wanted), zones);
        Ok(Self::TapInside { wanted, press })
    }
}

impl Request {
    /// The same tap, only inside of these.
    pub fn inside(self, zones: Vec<Bounds>) -> phone::Result<Self> {
        let (wanted, press, wait, show) = match self {
            Self::TapNamed {
                named,
                press,
                wait,
                show,
            } => (Wanted::Named(named), press, wait, show),
            Self::TapSpot {
                spot,
                press,
                wait,
                show,
            } => (Wanted::Spot(spot), press, wait, show),
            _ => return Err(phone::Error::Invalid(ONLY_NAMED_INSIDE.into())),
        };
        Ok(Self::TapInside {
            wanted: Wanted::Inside(Box::new(wanted), zones),
            press,
            wait,
            show,
        })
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Go {
    Home,
    /// To the app that was in front before.
    Back,
    /// To the app switcher.
    Recents,
}

impl From<Go> for control::Go {
    fn from(go: Go) -> Self {
        match go {
            Go::Home => Self::Home,
            Go::Back => Self::Back,
            Go::Recents => Self::Recents,
        }
    }
}

/// Where the finger moves.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Shows what is further down
    Up,
    /// Shows what is further up
    Down,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    /// About a third of the screen.
    Way(Way),
    /// Inside of the zone of the app in front. These are all with the name that was given.
    In { way: Way, zones: Vec<Zone> },
    /// Two points as fractions of the screen.
    Points {
        from: (f64, f64),
        to: (f64, f64),
        seconds: f64,
        /// How many seconds the finger rests before it moves.
        #[serde(default)]
        hold: f64,
    },
    /// Two fingers on opposite sides of a point.
    Two {
        around: (f64, f64),
        /// How far they are apart, as parts of the width of the screen.
        from: f64,
        to: f64,
        /// In degrees and clockwise.
        turn: f64,
        seconds: f64,
    },
}

/// One key of a keyboard, or a button on the side of the iPhone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Home,
    /// Turns the screen off. Only the owner can unlock it again
    Lock,
    VolumeUp,
    VolumeDown,
    Return,
    /// Deletes what is before the cursor
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
}

impl Key {
    /// Buttons do not depend on what is on the screen.
    pub fn is_button(self) -> bool {
        matches!(control::Key::from(self), control::Key::Button(_))
    }
}

impl From<Key> for control::Key {
    fn from(key: Key) -> Self {
        use control::Button;
        match key {
            Key::Home => Self::Button(Button::Home),
            Key::Lock => Self::Button(Button::Lock),
            Key::VolumeUp => Self::Button(Button::VolumeUp),
            Key::VolumeDown => Self::Button(Button::VolumeDown),
            Key::Return => Self::Return,
            Key::Backspace => Self::Backspace,
            Key::Tab => Self::Tab,
            Key::Up => Self::Up,
            Key::Down => Self::Down,
            Key::Left => Self::Left,
            Key::Right => Self::Right,
        }
    }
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
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code: code.as_str().into(),
            message: message.into(),
        }
    }
}

impl From<&Refusal> for Why {
    fn from(refusal: &Refusal) -> Self {
        let code = match refusal {
            Refusal::Protected => Code::Protected,
            Refusal::BadProtectedList => Code::RulesUnreadable,
            Refusal::AppUnknown => Code::AppUnclear,
            _ => Code::BadData,
        };
        Self::new(code, refusal.plain(Language::English))
    }
}

impl From<&Unread> for Why {
    fn from(unread: &Unread) -> Self {
        let code = match unread {
            Unread::Refused(reason) => return Self::from(reason),
            Unread::Locked => Code::Locked,
            Unread::Disconnected(_) => Code::NotConnected,
            Unread::ServiceMissing => Code::ServiceMissing,
            Unread::NoData(_) => Code::NoData,
            Unread::BadData(_) => Code::BadData,
            Unread::CleanupUnconfirmed => Code::CleanupUnconfirmed,
        };
        Self::new(code, unread.to_string())
    }
}

impl From<NoPick> for Why {
    fn from(none: NoPick) -> Self {
        let (code, why) = match none {
            NoPick::NoneOfThese => (
                Code::Invalid,
                "0 is none of these, so nothing was tapped; see the whole screen with `ohand screen`",
            ),
            NoPick::OldScreen => (
                Code::OldScreen,
                "no list of this screen is known any more; ask for a new one with `ohand choices`",
            ),
            NoPick::NoSuchNumber => (Code::NotFound, "that list does not have this number"),
            NoPick::NeedsName => (
                Code::NeedsName,
                "this may do something that is hard to undo, so a number is not enough",
            ),
        };
        Self::new(code, why)
    }
}

impl From<&Unclear> for Why {
    fn from(unclear: &Unclear) -> Self {
        let code = match unclear {
            Unclear::NoName => Code::Invalid,
            Unclear::NoApp => Code::Covered,
            Unclear::Incomplete => Code::Incomplete,
            Unclear::NotFound | Unclear::NoField | Unclear::NoSuchNumber(_) => Code::NotFound,
            Unclear::Ambiguous(_) | Unclear::SeveralFields => Code::Ambiguous,
            Unclear::NotTappable => Code::NotTappable,
            Unclear::OtherDirection => Code::ScreenTurned,
            Unclear::OtherApp | Unclear::NoZone => Code::WrongApp,
            Unclear::Outside => Code::OutsideZone,
            Unclear::Risky => Code::Risky,
            Unclear::OfACode => Code::DigitKey,
        };
        Self::new(code, unclear.to_string())
    }
}

impl From<&Unfit> for Why {
    fn from(unfit: &Unfit) -> Self {
        let code = match unfit {
            Unfit::Unclear(unclear) => return Self::from(unclear),
            Unfit::NoSlider => Code::NoSlider,
            Unfit::Settings | Unfit::Question | Unfit::Risky => Code::OwnersSlider,
            Unfit::Another => Code::ScreenChanged,
        };
        Self::new(code, unfit.to_string())
    }
}

/// The text of these leaves out which app is in front, because it may be one
/// that the owner protects.
impl From<&Reason> for Why {
    fn from(reason: &Reason) -> Self {
        let code = match reason {
            Reason::NotConnected(_) => Code::NotConnected,
            Reason::Busy | Reason::Waited => Code::Busy,
            Reason::LookFirst => {
                return Self::new(
                    Code::LookFirst,
                    "an earlier input may or may not have arrived",
                );
            }
            Reason::MayBeCovered => {
                return Self::new(
                    Code::OldCapture,
                    "the last picture is too old or was already used",
                );
            }
            Reason::NotInFront(front) | Reason::WrongApp { actual: front, .. }
                if front.asks().is_some() =>
            {
                let asks = front.asks().map_or("", Asks::as_str);
                return Self::new(Code::IosAsks, format!("{asks} {ON_THE_IPHONE}"));
            }
            Reason::WrongApp {
                actual: Front::Locked,
                ..
            } => Code::Locked,
            Reason::WrongApp { .. } => {
                return Self::new(
                    Code::WrongApp,
                    "the app in front is not the one that you looked at",
                );
            }
            Reason::AppHidden => Code::AppHidden,
            Reason::AppNotChecked => Code::AppNotChecked,
            Reason::OtherApp => Code::OtherApp,
            // The caller looks for what is different.
            Reason::KeysMoved => Code::ScreenDiffers,
            Reason::NoField => Code::NoField,
            Reason::SecureField => Code::SecretField,
            Reason::NoWordsKept { .. } => Code::NoWordsKept,
            Reason::PasswordField(_) => Code::NoPasswordField,
            Reason::NoPasswordHere(_) => Code::NeverHere,
            Reason::FieldUnclear | Reason::SameFields => Code::FieldUnclear,
            Reason::KeyboardUnknown | Reason::NoScreen(_) => Code::ScreenUnreadable,
            Reason::CannotType(_) => Code::CannotType,
            Reason::Invalid(_) => Code::Invalid,
            Reason::AppChoice(_) => {
                return Self::new(
                    Code::AppNotFound,
                    "it is not clear which app that is; use a bundle ID from `ohand apps`",
                );
            }
            Reason::NotInFront(Front::Unclear(_)) => {
                return Self::new(
                    Code::AppUnclear,
                    "the app was opened, but the iPhone does not clearly say which app is in \
                     front now, so nothing can be shown or pressed. `ohand home` still works",
                );
            }
            Reason::NotInFront(_) => Code::NotInFront,
            Reason::NotConfirmed => Code::NotConfirmed,
            Reason::OtherText => Code::OtherText,
            Reason::SpacesMissing => Code::SpacesMissing,
            Reason::Restyled => Code::Restyled,
            Reason::TextAdded => Code::TextAdded,
            Reason::ChangedSince => Code::ChangedSince,
            Reason::OtherFieldText => Code::FieldTextChanged,
            Reason::WordsChanged(_) => Code::WordsChanged,
            Reason::FieldChanged => Code::FieldChanged,
            Reason::CapsHeld => Code::CapsHeld,
            Reason::NotMoved => Code::NotInFront,
            Reason::NoEarlierApp => Code::NoEarlierApp,
            Reason::OutdatedPicture(_) => {
                return Self::new(
                    Code::AppChanged,
                    "something else came to the front while the picture was taken",
                );
            }
            Reason::AppSwitcher => {
                return Self::new(
                    Code::AppSwitcher,
                    "the app switcher may be open, and it can show protected apps, so there is no \
                     picture and no input; use `ohand open` or `ohand home` first",
                );
            }
            Reason::KeptOut(_) => {
                return Self::new(Code::Protected, "the owner protects that app");
            }
            Reason::SecondTapUnsafe => {
                return Self::new(
                    Code::SecondTapUnsafe,
                    "The second tap was held back. With not_sent, neither tap went out. With \
                     unknown, only the first tap went out. Check its result on the iPhone.",
                );
            }
            Reason::StillDown => {
                return Self::new(
                    Code::StillDown,
                    "the iPhone has not confirmed that the last finger or key was lifted, so \
                     nothing new is sent. `ohand` keeps trying to lift it; try again in a moment",
                );
            }
            Reason::OutOfTime | Reason::TooLittleTime | Reason::TooSlow => Code::Timeout,
            Reason::Interrupted | Reason::StoppedBecause(_) | Reason::Halted => Code::Stopped,
            Reason::Disabled | Reason::OffScreen => Code::NotTappable,
            Reason::OrientationUnknown => Code::OrientationUnknown,
            Reason::Landscape => Code::ScreenTurned,
            Reason::CoveredBySystem => Code::Covered,
            Reason::OffLimits => Code::OffLimits,
            Reason::TopEdge => Code::TopEdge,
            Reason::BottomEdge => Code::BottomEdge,
            Reason::Covered | Reason::Overlapped(_) => Code::Overlapped,
            Reason::Moved | Reason::PictureReverted | Reason::KeptChanging => Code::ScreenChanged,
            Reason::OldMark | Reason::UsedScreen => Code::OldScreen,
            Reason::Incomplete => Code::Incomplete,
            Reason::AppsSilent => Code::AppsSilent,
            Reason::AppsUnlisted => Code::AppsUnlisted,
            Reason::Phone(_) => Code::Iphone,
            _ => Code::Refused,
        };
        Self::new(code, reason.to_string())
    }
}

/// A screen observation cannot confirm delivery or the effect of an input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovery {
    pub step: usize,
    pub more_uncertain: usize,
    pub delivery: Delivery,
    pub screen: Comparison,
    pub advice: String,
    /// Only on the copy prepared for terminal output.
    #[serde(skip)]
    pub(crate) korean: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Sent,
    Uncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Changed,
    NoChangeSeen,
    NotCompared,
}

impl Recovery {
    pub(crate) fn new(step: usize, more: usize, tap: Option<&control::StoppedTap>) -> Self {
        let delivery = match tap {
            Some(tap) if tap.sent => Delivery::Sent,
            _ => Delivery::Uncertain,
        };
        let screen = match tap.and_then(|tap| tap.screen.as_ref()) {
            Some((_, control::Change::Changed)) => Comparison::Changed,
            Some((_, control::Change::Same)) => Comparison::NoChangeSeen,
            _ => Comparison::NotCompared,
        };
        Self {
            step: step + 1,
            more_uncertain: more,
            delivery,
            screen,
            korean: false,
            advice: "Do not replay the steps. Check the result on the iPhone first. A screen change does not prove success.".into(),
        }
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
    /// Any text, as the app says it. `None` when the iPhone names none.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub version: Option<String>,
}

/// One element, and the app that it is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glance {
    pub app: Option<String>,
    pub kind: Kind,
    pub value: Option<String>,
    pub on: Option<bool>,
    pub enabled: Option<bool>,
}

/// Only between the keeper and the waiting command. Never part of the wait result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideSwitch {
    pub grant: [u8; 16],
    pub row: String,
    pub frame: [u64; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_mark: Option<u64>,
    pub on: bool,
}

impl Glance {
    /// `on` and `off` are for a switch, and everything else is exactly what is shown.
    pub fn says(&self, wanted: &str) -> bool {
        let is_on = self.on.map(|on| if on { "on" } else { "off" });
        // Someone could copy it from the text of the screen.
        let is_shown = |value: &str| value == wanted || elements::written(value) == wanted;
        is_on == Some(wanted) || self.value.as_deref().is_some_and(is_shown)
    }
}

/// How many cells a grid has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub step: String,
    pub ms: u64,
}

/// What is known before some steps or a login. It is no promise, and no permission either:
/// whatever follows is checked again from the start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    /// At most one for each step.
    pub problems: Vec<Problem>,
    pub not_checked: Vec<Unchecked>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// Counted from 1.
    pub step: usize,
    /// Of the file.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub line: Option<usize>,
    #[serde(flatten)]
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unchecked {
    /// Counted from 1. Not for a login, which has no steps.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub step: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub line: Option<usize>,
    pub message: String,
}

impl Checked {
    /// Adds where each step is in the file.
    pub fn in_lines(&mut self, lines: &[usize]) {
        let line = |step: usize| lines.get(step.checked_sub(1)?).copied();
        for problem in &mut self.problems {
            problem.line = line(problem.step);
        }
        for unchecked in &mut self.not_checked {
            unchecked.line = unchecked.step.and_then(line);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub outcome: Ending,
    pub reason: Option<Why>,
    /// The number of this input in `ohand events`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub input: Option<u64>,
    /// What was noticed after a tap. Neither proves what the tap did.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub state: Option<Noticed>,
    /// Only for TrySeven. The display changed from zero to seven on the next reading.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub calculator_changed: Option<bool>,
    /// The app in front, when the iPhone says it and the owner does not protect it.
    pub app: Option<String>,
    /// The name of the app that was opened, when only its sound fits what was
    /// asked for. It can be the wrong one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub found_by_sound: Option<String>,
    /// Names the picture in `png` for the next input.
    pub capture: Option<String>,
    /// The grid that names the cells, for `ohand grid`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub grid: Option<Size>,
    /// For several steps: how many were done.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub done: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub recovery: Option<Recovery>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub apps: Option<Vec<Installed>>,
    /// Those that have the wanted name.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub choices: Vec<Choice>,
    /// What the screen says now, when it changed before a tap by name.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub screen: Option<String>,
    /// What can be tapped now.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub list: Option<List>,
    /// What a slider says now, in percent.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub value: Option<f64>,
    /// For [`Request::Spot`].
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub spot: Option<Spot>,
    /// For [`Request::Glance`].
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub glance: Option<Glance>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub guide_switch: Option<Box<GuideSwitch>>,
    /// For [`Request::CheckRun`] and [`Request::CheckLogin`].
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub check: Option<Checked>,
    /// The names of the labs that it used.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub labs: Vec<String>,
    /// How often this task was done, when it is offered as a preset.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub repeated: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub timing: Vec<Step>,
    /// The calls to the iPhone behind these times.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub calls: Vec<Call>,
    #[serde(flatten)]
    pub skips: super::calls::Skips,
    /// Travels beside the rest.
    #[serde(skip)]
    pub png: Option<Vec<u8>>,
    /// What was read. Travels beside the rest too.
    #[serde(skip)]
    pub text: Option<String>,
}

impl Answer {
    /// It went out, and nobody could tell whether the screen changed.
    pub(crate) fn is_unseen(&self) -> bool {
        self.outcome == Ending::Sent && self.state.is_none() && self.reason.is_none()
    }

    /// Takes out what travels beside the rest: the picture or the text.
    pub(crate) fn attachment(&mut self) -> Vec<u8> {
        let text = self.text.take().map(String::into_bytes);
        self.png.take().or(text).unwrap_or_default()
    }

    pub fn new(outcome: Ending, reason: Option<Why>) -> Self {
        Self {
            outcome,
            reason,
            input: None,
            state: None,
            calculator_changed: None,
            app: None,
            capture: None,
            grid: None,
            done: None,
            recovery: None,
            apps: None,
            choices: Vec::new(),
            screen: None,
            list: None,
            value: None,
            spot: None,
            glance: None,
            guide_switch: None,
            check: None,
            labs: Vec::new(),
            repeated: None,
            timing: Vec::new(),
            calls: Vec::new(),
            skips: Default::default(),
            found_by_sound: None,
            png: None,
            text: None,
        }
    }

    /// Only a check without a problem is [`Ending::Ok`].
    pub fn checked(check: Checked) -> Self {
        let first = check.problems.first().map(|problem| problem.why.clone());
        let ending = match first {
            Some(_) => Ending::Failed,
            None => Ending::Ok,
        };
        let mut answer = Self::new(ending, first);
        answer.check = Some(check);
        answer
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
