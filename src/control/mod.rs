//! Drives one iPhone over a connection that stays open.
//!
//! [`Control`] is a cheap handle. A single worker behind it owns the connection
//! and runs one request at a time, in order. It never repeats an input: when it
//! cannot tell whether an input arrived, the outcome is [`Outcome::Unknown`] and
//! every further input is refused until the caller looks at the screen again.
//!
//! The phone is reached through [`Device`] and [`Connect`], so the rules here are
//! tested against a fake phone. [`iphone`] is the real one.

pub mod event;
pub mod iphone;
pub mod keys;
mod pace;
pub(crate) mod picture;
pub mod screen;
pub mod tree;
pub mod watching;
mod worker;

use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        Arc, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::{Mutex, mpsc, oneshot, watch},
    time::Instant,
};

/// Tells callers why connecting takes long, for example that the owner has to
/// unlock the phone.
pub use crate::image_restore::Say;
use crate::{phone::Point, vault::Secret};
use event::{Events, Hub, Kind as EventKind, Track};
use keys::{Layout, Verdict};
use screen::{Element, Frame, Kind, RawScreen, Screen, Selector};
use tree::{RawTree, Read, Tree, Unread};
use watching::{Film, Viewer};

/// How many screens each reader can still name.
const SCREENS_KEPT: usize = 8;
/// And all of them together.
const MOST_SCREENS: usize = 64;

/// What is in front on the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Front {
    /// An app, by bundle ID.
    App(String),
    Home,
    /// Nothing is ever sent here.
    Locked,
    /// This phone never says which app is in front. Seen with Developer Mode off.
    /// No touch, key or text is sent then.
    Hidden,
    /// The phone answered, but the answer does not name one app.
    Unclear(String),
}

/// What a question of iOS is about. It is over every app until somebody answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    Location,
    /// iOS does not say what.
    Something,
}

impl Asks {
    pub const ALL: [Self; 2] = [Self::Location, Self::Something];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Location => "iOS asks something about the location.",
            Self::Something => "iOS asks something.",
        }
    }
}

impl Front {
    pub(crate) fn asked(asks: Asks) -> Self {
        Self::Unclear(asks.as_str().into())
    }

    /// When the app in front is unclear because iOS asks something.
    pub fn asks(&self) -> Option<Asks> {
        let Self::Unclear(why) = self else {
            return None;
        };
        Asks::ALL.into_iter().find(|asks| asks.as_str() == why)
    }
}

impl fmt::Display for Front {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::App(id) => write!(f, "{id}"),
            Self::Home => write!(f, "the Home Screen"),
            Self::Locked => write!(f, "the lock screen"),
            Self::Hidden => write!(f, "unknown, because this iPhone does not say"),
            Self::Unclear(why) => write!(f, "something unclear ({why})"),
        }
    }
}

/// Where an input is meant to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    App(String),
    Home,
}

/// Why a call to the phone gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The connection is gone and a new one is needed.
    Lost(String),
    /// No answer in time. The connection may still recover.
    Slow,
    /// This call failed. The connection itself is fine.
    Failed(String),
    /// The foreground observation was invalidated before delivery.
    ForegroundChanged,
    /// This device cannot do that at all.
    Unsupported,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lost(why) => write!(f, "the connection was lost: {why}"),
            Self::Slow => write!(f, "the iPhone did not answer in time"),
            Self::Failed(why) => write!(f, "{why}"),
            Self::ForegroundChanged => write!(f, "the foreground changed during the question"),
            Self::Unsupported => write!(f, "this connection cannot do that"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Touch {
    Down(Point),
    Move(Point),
    Up(Point),
    /// Several fingers in the same moment.
    Several(Fingers),
}

impl Touch {
    /// Whether nothing touches the screen after it.
    pub fn is_up(&self) -> bool {
        match self {
            Self::Down(_) | Self::Move(_) => false,
            Self::Up(_) => true,
            Self::Several(fingers) => !fingers.are_down,
        }
    }

    /// Where the fingers are.
    fn places(&self) -> &[Point] {
        match self {
            Self::Down(at) | Self::Move(at) | Self::Up(at) => std::slice::from_ref(at),
            Self::Several(fingers) => fingers.at(),
        }
    }

    /// The same fingers, lifted where they are.
    fn lifted(self) -> Self {
        match self {
            Self::Down(at) | Self::Move(at) | Self::Up(at) => Self::Up(at),
            Self::Several(fingers) => Self::Several(Fingers {
                are_down: false,
                ..fingers
            }),
        }
    }
}

/// The iPhone takes no more at once.
pub const MAX_FINGERS: usize = 5;

/// Where several fingers are. They go down and up together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fingers {
    /// The unused ones are at the place of the last.
    at: [Point; MAX_FINGERS],
    count: usize,
    pub are_down: bool,
}

impl Fingers {
    /// `None` without a finger, and with more than [`MAX_FINGERS`].
    pub fn down(at: &[Point]) -> Option<Self> {
        let last = *at.last()?;
        if at.len() > MAX_FINGERS {
            return None;
        }
        let mut all = [last; MAX_FINGERS];
        all[..at.len()].copy_from_slice(at);
        Some(Self {
            at: all,
            count: at.len(),
            are_down: true,
        })
    }

    pub fn at(&self) -> &[Point] {
        &self.at[..self.count]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Touch,
    Keys,
    Buttons,
}

/// A button on the side of the iPhone, or the Home button that newer ones no
/// longer have but still understand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Home,
    Lock,
    VolumeUp,
    VolumeDown,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub bundle_id: String,
    /// Only to tell whether it is another one than before. `None` when the phone names none.
    pub version: Option<String>,
}

/// An app under the name that the Home Screen shows. No `Debug`, so that the names cannot
/// end up in a message.
#[derive(Clone)]
pub struct AtHome {
    pub bundle_id: String,
    pub name: String,
}

/// Closed vocabulary only. No identifiers, labels, paths or error strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    Version,
    Monitor,
    Frame,
    Pixels,
    Keypad,
    Storage,
    Display,
    Handle,
    Moving,
    Identifier,
    Bounds,
    NoResult,
    Recheck,
}

/// Closed timing codes. No raw service response is serialized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoSkip {
    NoPackets,
    NoKeyframe,
    RtcpPackets,
    RtcpOctets,
    DecodeError,
    Decoding,
    QueueReset,
    PacketGap,
    StaleAge,
    NotStill,
    Mismatch,
    MissingKnown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnclearKind {
    NoMarker,
    NoSpringboard,
    PagesOnly,
    NoBundle,
    MultiApp,
    MultiNonapp,
    MultiUnknownKind,
    Prompt,
    ListenerConflict,
    ReadChanged,
    Other,
}

impl Front {
    // A known pair of distinct apps can include a protected one. Only
    // retry incomplete information before starting a new observation.
    fn retry_observation(&self) -> bool {
        matches!(self, Self::Unclear(_))
            && !matches!(
                self.unclear_kind(),
                Some(
                    UnclearKind::Prompt
                        | UnclearKind::MultiApp
                        | UnclearKind::MultiNonapp
                        | UnclearKind::MultiUnknownKind
                        | UnclearKind::ListenerConflict
                        | UnclearKind::ReadChanged
                )
            )
    }

    pub(crate) fn unclear_kind(&self) -> Option<UnclearKind> {
        let Self::Unclear(why) = self else {
            return None;
        };
        Some(match why.as_str() {
            _ if self.asks().is_some() => UnclearKind::Prompt,
            "the iPhone did not say" => UnclearKind::NoMarker,
            "the Home Screen is not running" => UnclearKind::NoSpringboard,
            "a web page without its app" => UnclearKind::PagesOnly,
            "the iPhone tells of another app than it lists" => UnclearKind::ListenerConflict,
            "the app changed during the reading" => UnclearKind::ReadChanged,
            s if s.ends_with(", which is not an app") => UnclearKind::NoBundle,
            s if s.ends_with(" processes at once") => UnclearKind::MultiApp,
            iphone::MULTI_NONAPP => UnclearKind::MultiNonapp,
            iphone::MULTI_UNKNOWN_KIND => UnclearKind::MultiUnknownKind,
            _ => UnclearKind::Other,
        })
    }
}

pub enum CalculatorSkip {
    Frame(VideoSkip),
    Layout(SkipReason),
    Display(SkipReason),
    Moving(DisplayWhy),
    Permit(PermitWhy),
    Row(RowWhy),
    Ac(SkipReason),
    Taps(TapsStop),
    Launch(LaunchTrace),
    /// What came in between, and whether everything was read and checked anew.
    Again(Option<Broken>, bool),
    /// The same for a result after the last tap. Only the reading is repeated.
    ResultAgain(Option<Broken>, bool),
    /// Why the repeated one was of no use either.
    ResultUnread(ResultUnread),
    Repeat(RepeatWhy),
    /// What came between a result and the Clear that was read anew for it.
    AfterResult(Option<Broken>, AfterResult, Option<UnknownWhy>),
    /// How much the keys differed in one comparison. Only if [`Device::is_timed`],
    /// and it is for whoever gets this to count it once the answer is there.
    PadLook(PadKind, Measure),
    /// What became of the keys that were read together with a result.
    Map(MapTrace),
    Unsure(UnsureTrace),
    /// Why the saved pad was no longer gone by, and what became of its file.
    Pad(PadGone, PadFile),
}

/// Why a pad that was known or saved did not stay. Never tells where a key is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadGone {
    /// A reading has other keys, or has them somewhere else.
    Keys,
    /// Another version of the app, or none was told.
    Version,
    /// The app is one to keep out of view.
    KeptOut,
    /// The run did not get to its end.
    Unfinished,
    /// The listener was not sure of the app.
    Monitor,
    /// The file has another pad than this process knows.
    File,
    /// The arrival of the app was not seen, or something else was.
    News,
    Bounds,
    /// The pixels of the app are not the same.
    Pixels,
    /// No picture came in time to compare.
    Picture,
    /// Something spoke against everything that was known about the screen.
    Veto,
    /// The result could not be read.
    Result,
    /// A Clear key was not pressed.
    Clear,
    /// The same, because no picture came in time.
    ClearTimeout,
    /// The launch ended at Home.
    Home,
    /// Everything was read once more.
    ReadAgain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadFile {
    /// Only this process forgot it.
    Kept,
    /// The size of the screen stays in it, but no key.
    SizeOnly,
    Deleted,
}

/// Where the keys of Calculator are compared with an earlier picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadKind {
    /// With the pad of an earlier launch.
    Saved,
    /// Before the result, with the picture that the keys were read on.
    Settle,
    /// After a Clear, with the last picture before the finger.
    Clear,
}

/// Counts the differences between two pictures, which takes a moment.
pub type Measure = Box<dyn FnOnce() -> PadTrace + Send>;

/// How much two pictures differ in one part. Only counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PartDiff {
    /// The most that one sample of brightness or color differs, of 255.
    pub max: u16,
    /// So many samples differ where a comparison that allows for the compression
    /// of the video would still call the pictures the same.
    pub faint: u32,
    /// So many differ where it would not.
    pub strong: u32,
}

impl PartDiff {
    fn is_none(&self) -> bool {
        *self == Self::default()
    }

    fn points(self) -> u64 {
        u64::from(self.faint) + u64::from(self.strong)
    }
}

/// How much two pictures of the keys differ, on the keys and in the parts around
/// them. Never tells which key it was, or what it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadDiff {
    /// On so many keys.
    pub keys: u32,
    /// So many of them differ strongly.
    pub strong_keys: u32,
    #[serde(skip_serializing_if = "PartDiff::is_none")]
    pub on_keys: PartDiff,
    /// Higher than the first row of keys.
    #[serde(skip_serializing_if = "PartDiff::is_none")]
    pub above: PartDiff,
    /// In the rows of the keys, but on none of them.
    #[serde(skip_serializing_if = "PartDiff::is_none")]
    pub between: PartDiff,
    /// Lower than the last row of keys.
    #[serde(skip_serializing_if = "PartDiff::is_none")]
    pub below: PartDiff,
}

impl PadDiff {
    /// Less than before, and nowhere more.
    fn faded_from(self, old: Self) -> bool {
        let parts = |diff: Self| [diff.on_keys, diff.above, diff.between, diff.below];
        let all = |diff| parts(diff).into_iter().map(PartDiff::points).sum::<u64>();
        let pairs = parts(self).into_iter().zip(parts(old));
        all(self) < all(old) && { pairs }.all(|(now, old)| now.max <= old.max)
    }
}

/// One comparison of the keys, and how long it was waited for. Nothing is
/// decided by this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadTrace {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<PadDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<PadDiff>,
    /// From the first to the last look, whatever they were compared with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub between: Option<PadDiff>,
    /// The keys came closer to the earlier picture, as when one lights up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fades: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waited_ms: Option<u32>,
    /// Later in the launch, the keys were exactly the saved ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub later_match: Option<bool>,
    /// What the wait after a Clear ended with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<ClearEnd>,
    /// From the finger to the first motion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_ms: Option<u32>,
    /// From that motion until the app had answered, and until the screen was
    /// still.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still_ms: Option<u32>,
}

/// What ended the wait after a Clear, or was still missing when it was over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearEnd {
    /// Nothing moved at all.
    Quiet,
    /// The motion was clearly an answer to the finger.
    Seen,
    /// The screen looked as before once it was still.
    Same,
    Differs,
    /// The number changed and stayed so, however much still moved.
    Changed,
    /// The app in front was not confirmed.
    App,
    /// The screen was still moving.
    Moving,
    /// No picture of the still screen came.
    Picture,
}

impl ClearEnd {
    fn compared(is_same: bool) -> Self {
        if is_same { Self::Same } else { Self::Differs }
    }
}

/// Why a result on the screen no longer vouched for its Clear key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatWhy {
    /// An earlier input was never looked at.
    Unsure,
    /// The listener reported something, or lost a beat.
    View,
    Age,
    /// Another video stream.
    Channel,
    /// The detector saw something move.
    Scene,
    /// Single pixels differ.
    Picture,
    NoPicture,
    /// Nothing differs, but nobody can tell yet that no later picture came.
    Unproven,
    /// The size, or the controls above the keys.
    Bounds,
}

/// What is known about the time between a result that went out and its Clear,
/// if the key had to be read again. Never tells the number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterResult {
    /// Nothing was told, and the screen looks the same.
    Quiet,
    SameNumber,
    /// The Clear was refused.
    OtherNumber,
    /// The Clear was refused because of what the iPhone told.
    News,
    /// Nobody could tell, and nothing speaks against it.
    Unknown,
}

/// Why the number could not be compared with the one in the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownWhy {
    /// The result had none.
    NoResult,
    /// The new reading has no display that could be asked about.
    NoDisplay,
    /// It was asked about, and no answer came in time.
    NoAnswer,
    /// What came is not a number.
    NotANumber,
}

/// The keys that were read together with a result, and why a Clear could not
/// go by them alone. Nothing here comes from the screen itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MapTrace {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<MapKept>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unused: Option<MapUnused>,
    /// Spent on a first picture and on a still screen before the new reading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primed_ms: Option<u32>,
    /// What ended the comparison with a new reading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<MapStop>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub differs: Option<MapDiffers>,
}

impl MapTrace {
    /// What was told first stays.
    pub(crate) fn add(&mut self, later: Self) {
        self.kept = self.kept.or(later.kept);
        self.unused = self.unused.or(later.unused);
        self.primed_ms = self.primed_ms.or(later.primed_ms);
        self.stop = self.stop.or(later.stop);
        self.differs = self.differs.or(later.differs);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapKept {
    No,
    WithoutPicture,
    WithPicture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapUnused {
    /// Something was not the same any more, or the key was not found.
    NotCurrent,
    /// It was read without one.
    NoPicture,
    /// No new picture came in time.
    Late,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapStop {
    /// The video had ended, or its picture was missing.
    Video,
    /// The picture was not the same.
    Picture,
    Moved,
    ScreenMoved,
    Incomplete,
    Covered,
    /// Not everything that was read may be compared.
    Withheld,
    Differs,
}

/// In what the two readings differ. Only the kinds, never what was read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MapDiffers {
    /// Its size or direction.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
    /// How many elements there are. Nothing else about them is compared then.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub count: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub kind: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub place: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub name: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub value: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub state: bool,
    /// One has an identifier that the other has not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub identifier: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub other: bool,
    /// With `place`, for the digits and operators, for the clear key and for all else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_keys: Option<Moved>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_clear: Option<Moved>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_others: Option<Moved>,
}

/// How many elements are somewhere else. Never tells which ones, or where.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Moved {
    pub count: u16,
    /// The most that an edge or a point to tap moved, in tenths of a point.
    pub tenths: u32,
}

/// Why a result that was read once more was not relied on either.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultUnread {
    /// The iPhone told of something that matters.
    News,
    /// The listener lost track of the app, or told of another layout.
    Monitor,
    /// The video ended, or became another one.
    Video,
    /// The screen did not come to rest in time.
    NotStill,
    /// The reading ended with another error.
    Failed,
    /// It was read, but the screen may have moved meanwhile.
    Moved,
    /// The number was drawn anew, or no picture told whether it was.
    Number,
    /// Another app, root or direction.
    Layout,
}

/// Why a result was not relied on. Milliseconds count from the beginning of
/// that reading and are negative before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnsureTrace {
    pub why: UnsureWhy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_ms: Option<i32>,
    /// The last time that a key frame was asked for, and for whom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_ms: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_by: Option<KeyBy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsureWhy {
    /// The screen was not still when the reading began.
    NotStill,
    /// It did not stay as it was.
    Moved,
    /// The video ended.
    Ended,
    /// The number was drawn anew after the reading had begun, or no picture
    /// told whether it was.
    Number,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyBy {
    /// A tap had no picture to go by.
    Tap,
    /// The video itself, after a gap or for somebody who began to watch.
    Video,
}

/// How a cold Calculator launch got to its first tap. Milliseconds count
/// from the launch reply. Nothing here comes from the screen itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LaunchTrace {
    /// From the start of this step until the iPhone was asked to open the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_ms: Option<u32>,
    /// Spent before the launch on a settled Home, and how that ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<HomeWait>,
    /// When the worker went on from opening the app, and on what evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened_by: Option<OpenedBy>,
    /// The last motion before the screen counted as still, and when that was
    /// noticed. Motion from before the reply counts as 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still_ms: Option<u32>,
    /// The listener had reconciled Calculator by then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listener_ms: Option<u32>,
    /// How often the iPhone was asked for the app in front, and why an
    /// answer was of no use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_asked: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_unused: Option<Unused>,
    /// The reading that the points came from began.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_ms: Option<u32>,
    /// Readings dropped because the screen moved meanwhile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped: Option<u32>,
    /// The points were ready, and the app was checked again after permission.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chosen_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_ms: Option<u32>,
    /// How often the app's exact pixels differed between two looks, and the last time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redraws: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redrawn_ms: Option<u32>,
    /// The launch window had closed, so nothing seen before counted for the tap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late: Option<bool>,
    /// Whether the screen had the same pixels as the saved pad.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pad_match: Option<bool>,
    /// Whether the pad could be kept for the next run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pad: Option<PadKept>,
    /// What ended it before the first tap. Every such end has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<LaunchStop>,
    /// What was still missing when the time was over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waited_for: Option<LaunchWait>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchStop {
    /// All of it together took too long.
    TimeLimit,
    /// The iPhone took too long for a single answer.
    NoAnswer,
    /// The listener reported something, or lost a beat.
    Interrupted,
    /// Another app, Home, a lock or something over the app.
    App,
    /// The detector saw something move, and it did not end in time.
    Motion,
    /// Another video stream.
    Channel,
    /// The decoder had no picture that was surely the last one.
    NoPicture,
    /// The screen shows something else than when it was read.
    Picture,
    /// Only single pixels differ, by less than anything that can be seen.
    Refined,
    /// Two readings differ, or something moved during one.
    Moved,
    Direction,
    /// Not everything that was needed is on the screen that was read.
    Reading,
    Connection,
    /// Whoever asked for it ended it, or it was not allowed any more.
    Cancelled,
    Other,
}

impl LaunchStop {
    fn of(reason: &Reason) -> Self {
        match reason {
            Reason::OutOfTime => Self::TimeLimit,
            Reason::TooSlow | Reason::AppsSilent | Reason::Phone(Fault::Slow) => Self::NoAnswer,
            Reason::Interrupted => Self::Interrupted,
            Reason::ScreenMoved
            | Reason::Moved
            | Reason::KeptChanging
            | Reason::PictureReverted => Self::Moved,
            Reason::Landscape | Reason::OrientationUnknown => Self::Direction,
            Reason::CoveredBySystem | Reason::MayBeCovered | Reason::AppHidden => Self::App,
            Reason::Incomplete
            | Reason::NotPicked(_)
            | Reason::NotFound { .. }
            | Reason::Ambiguous(_)
            | Reason::Covered
            | Reason::Overlapped(_)
            | Reason::OffScreen => Self::Reading,
            Reason::NotConnected(_) | Reason::Phone(_) => Self::Connection,
            Reason::Halted
            | Reason::CallerLeft
            | Reason::Stopped
            | Reason::StoppedBecause(_)
            | Reason::Refused(_) => Self::Cancelled,
            reason if reason.front().is_some() => Self::App,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchWait {
    /// An answer about the app in front.
    App,
    /// The end of the motion.
    Still,
    Picture,
    Reading,
}

/// Answers about the app in front that did not count, by reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Unused {
    /// All of them. The others are only there when they are not 0.
    pub all: u32,
    /// The iPhone told of an app meanwhile or right after it.
    #[serde(skip_serializing_if = "is_none_of")]
    pub news: u32,
    /// Something else changed on the screen.
    #[serde(skip_serializing_if = "is_none_of")]
    pub layout: u32,
    /// The listener was replaced, or lost a beat.
    #[serde(skip_serializing_if = "is_none_of")]
    pub listener: u32,
    /// It still named Home.
    #[serde(skip_serializing_if = "is_none_of")]
    pub home: u32,
    #[serde(skip_serializing_if = "is_none_of")]
    pub slow: u32,
    #[serde(skip_serializing_if = "is_none_of")]
    pub failed: u32,
    /// Asked before the reading had ended.
    #[serde(skip_serializing_if = "is_none_of")]
    pub early: u32,
    /// It was too old when it came.
    #[serde(skip_serializing_if = "is_none_of")]
    pub old: u32,
}

fn is_none_of(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoUse {
    News,
    Layout,
    Listener,
    Home,
    Slow,
    Failed,
    Early,
    Old,
}

impl Unused {
    fn add(&mut self, why: NoUse) {
        self.all += 1;
        *match why {
            NoUse::News => &mut self.news,
            NoUse::Layout => &mut self.layout,
            NoUse::Listener => &mut self.listener,
            NoUse::Home => &mut self.home,
            NoUse::Slow => &mut self.slow,
            NoUse::Failed => &mut self.failed,
            NoUse::Early => &mut self.early,
            NoUse::Old => &mut self.old,
        } += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeWait {
    /// No saved pad needs it.
    NotNeeded,
    /// The app in front took longer to tell than this may wait.
    TooSlow,
    Settled,
    /// The listener had no complete list yet.
    NoList,
    /// Something had changed since the last complete list.
    Changed,
    NoListener,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenedBy {
    /// The iPhone told of Calculator on its own.
    Notice,
    /// It named Calculator when asked.
    Answer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadKept {
    Yes,
    /// The points came from the one that was kept before.
    Reused,
    /// Single pixels still changed up to the first tap.
    Redrawn,
    /// The installed version was not known in time.
    NoVersion,
    /// The listener did not cover the whole reading.
    NoListener,
    /// The reading did not have every fixed key where it belongs.
    Keys,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayWhy {
    NoChanges,
    NoSample,
    NotStill,
    MarkUnstable,
    IncompleteFrame,
    KeypadChanged,
    ChannelChanged,
    SceneChanged,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowWhy {
    Preparation,
    OrientationMissing,
    OrientationChanged,
    LaunchEvents,
    LaunchFront,
    LaunchMoving,
    LaunchTimeout,
    LaunchWait,
    PreparedView,
    ArmAfter,
    ArmTouch,
    Cancelled,
    FallbackFrame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermitWhy {
    Dispatch,
    NoContact,
    RepeatEntry,
    RepeatPoll,
    Surface,
    DeadlineDynamic,
    DeadlineStatic,
    FrameChanged,
    IncompleteFrame,
    Direction,
    Heartbeat,
    Foreground,
    Layout,
    Cancelled,
    Launch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TapsStop {
    InitialFront,
    Launch,
    Prepare,
    Reconcile,
    Layout,
    Row,
    RowWatch,
    RowArm,
    RowRead,
    RowCheck,
    RowSelect,
    RowDirection,
    RowCompare,
    Permit,
    Dispatch,
    Deadline,
}

/// What came between a launch and the reading that depends on it. Closed
/// timing vocabulary, which never tells which app it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Break {
    OtherApp,
    Home,
    /// Calculator itself went to the background.
    Left,
    Lock,
    Touch,
    /// A prompt, several apps at once or something else over the app.
    Covered,
    /// A process that did not say which app it belongs to.
    Unnamed,
    /// Another listener, or more news than is kept.
    Lost,
    Layout,
    /// A sign of life came late, so something may have been missed.
    Gap,
    /// A list that says too little about the app in front.
    Unclear,
    /// A list that still had Home after Calculator had come.
    ListedHome,
}

impl Break {
    /// Something happened. The others only say that nobody knows.
    fn is_clear(self) -> bool {
        !matches!(self, Self::Gap | Self::Unclear | Self::ListedHome)
    }

    fn by(front: &Front) -> Self {
        match front {
            Front::Locked => Self::Lock,
            Front::Home => Self::Home,
            Front::App(_) => Self::OtherApp,
            front if front.retry_observation() => Self::Unclear,
            _ => Self::Covered,
        }
    }
}

/// What the iPhone told of the app behind a [`Break`], never which app it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakHow {
    Foreground,
    Background,
    Suspended,
    Terminated,
    /// Another state of a process.
    Other,
    /// A list of what is in front, also one that the listener repeated.
    List,
    /// The answer to a direct question.
    Asked,
    /// An app to keep out of, in whatever state.
    Protected,
}

/// The next direct answer about the app in front after a [`Break`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakThen {
    Calculator,
    Home,
    Other,
    Unclear,
    /// Nobody asked again.
    None,
}

/// A [`Break`] with how and when it came.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Broken {
    pub why: Break,
    pub how: Option<BreakHow>,
    pub at: Option<Instant>,
    pub settled: Option<bool>,
}

impl From<Break> for Broken {
    fn from(why: Break) -> Self {
        Self {
            why,
            how: None,
            at: None,
            settled: None,
        }
    }
}

/// Closed timing vocabulary. Never carry a process name, text or coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopKind {
    FrontEpochDeadline,
    PointSource,
    PointApp,
    PointLayout,
    PictureWatch,
    CanvasChanged,
    Direction,
    DispatchEpoch,
    Gap,
    Doubt,
    Different,
    FirstList,
    Unclear,
    WrongFront,
    ArmSource,
    PreparedView,
    Stop,
    Closing,
    Takeover,
    Halt,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopStage {
    Request,
    FrontBefore,
    FrontAfter,
    Compare2,
    Compare3,
    Arm,
    Canvas1,
    Canvas2,
    PreDown,
    Down,
}

/// What a phone must be able to do. Every call may be dropped halfway when it
/// takes too long, and the next call must still work.
pub trait Device: Send + 'static {
    /// Ask what is in front, and never answer from [`Device::fronts`], which may be
    /// late. Like a reading, the returned future does not hold on
    /// to the device, so that touches can go out meanwhile.
    fn ask_front(&mut self) -> Asking;
    /// The most recent independent answer if it was requested after
    /// `since` and a reconciled listener still covers that exact generation.
    /// A caller needing a fresh sample uses `ask_front` instead.
    fn recent_front(&self, _since: Instant) -> Option<Front> {
        None
    }
    /// Home can leave any app. Before starting the display service it
    /// needs only an independent lock answer, never a cached foreground.
    fn ask_lock(&mut self) -> impl Future<Output = Result<bool, Fault>> + Send {
        let answer = self.ask_front();
        async move { answer.await.map(|front| front == Front::Locked) }
    }
    /// Check connectivity when idle or after lift. Request a fresh reply
    /// even with a live listener, since this can confirm the last up in a
    /// row of taps. A heartbeat can miss an app switch. Use `ask_front`
    /// to authorize input or release content.
    fn confirm_front(&mut self) -> Asking {
        self.ask_front()
    }
    /// Wait for a fresh reply after sending the last up report. This checks
    /// connectivity, not the physical state of a finger or key.
    fn confirm_release(&mut self) -> impl Future<Output = Result<(), Fault>> + Send {
        let reply = self.confirm_front();
        async move { reply.await.map(|_| ()) }
    }
    /// Start asking for the battery. It never fails, because nothing depends on it,
    /// and what the phone does not say stays unknown.
    fn ask_power(&mut self) -> Powering {
        Box::pin(async { Power::default() })
    }
    /// Start reading the screen as text. The returned future does not hold on to
    /// the device, so other calls work while the phone is still answering.
    fn read(&mut self) -> Reading;
    /// Open the service now, but send the question only once `ready` succeeds.
    /// An earlier reply could be waiting when the phone finishes getting ready.
    /// Wrappers must pass this on. Without a fresh answer the touch is refused.
    fn ask_orientation(&mut self, _ready: oneshot::Receiver<()>) -> Turning {
        Box::pin(async { None })
    }
    /// The screen in the form that callers get. A reading that is dropped has to
    /// clean up by itself.
    fn read_tree(&mut self, quick: bool) -> TreeReading;

    /// Only a device that can date its actual orientation reply can
    /// satisfy a concurrent caller without a separate direction check.
    fn refresh_tree(&mut self, _turned: Arc<OnceLock<Instant>>) -> TreeReading {
        self.read_tree(true)
    }

    /// Ask the current AX listener for one element's identifier. No
    /// connection may be opened or replaced to satisfy this request.
    fn element_identifier(
        &mut self,
        _handle: &[u8],
    ) -> impl Future<Output = Option<String>> + Send {
        async { None }
    }

    /// End everything that the phone does for this connection, but keep the connection
    /// itself, which may recover. Comes back soon, also when the phone is silent. A
    /// device around another one has to pass this on.
    fn clear(&mut self) -> impl Future<Output = ()> + Send;
    /// The last call. Come back once nothing is left running on the phone and it was
    /// told so.
    fn finish(&mut self) -> impl Future<Output = ()> + Send;
    /// The screen as a PNG.
    fn capture(&mut self) -> impl Future<Output = Result<Vec<u8>, Fault>> + Send;
    /// Start asking which apps are installed. The returned future does not hold on to
    /// the device. It is not dropped while the phone may still be answering, except to
    /// end the connection or to begin again after a long silence.
    fn apps(&mut self) -> Listing;
    /// Start asking what the Home Screen calls the apps. It never fails, because nothing
    /// depends on it, and leaves out what is no app. A device around another one has to
    /// pass this on.
    fn home_names(&mut self) -> Naming;
    /// `Failed` means that the phone refused and nothing happened. Anything less
    /// certain has to be `Slow` or `Lost`.
    fn launch(&mut self, app: &Launch) -> impl Future<Output = Result<(), Fault>> + Send;
    /// Get ready for touches or keys without sending any.
    fn arm(&mut self, input: Input) -> impl Future<Output = Result<(), Fault>> + Send;
    /// Open the screen stream for people who watch, or leave it open, and stop being
    /// ready for input. A device around another one has to pass this on.
    fn show(&mut self) -> impl Future<Output = Result<(), Fault>> + Send {
        async { Err(Fault::Unsupported) }
    }
    /// Undo [`Device::arm`] and [`Device::show`], so that the phone goes back to how its owner left it.
    fn release(&mut self) -> impl Future<Output = ()> + Send;
    /// Undo only [`Input::Keys`], so that the keyboard on the screen comes back while the
    /// phone stays ready. No key is down any more. A device around another one has to pass
    /// this on, or what follows is slower. False when it may still be connected. Then
    /// [`Device::release`] has to follow.
    fn unplug_keys(&mut self) -> impl Future<Output = bool> + Send {
        async {
            self.release().await;
            true
        }
    }
    /// Something that happened between the calls and that takes time, for whoever measures
    /// them. It never has a text, a name or a place from the screen in it. A device around
    /// another one passes this on.
    fn note(&mut self, _: String) {}
    /// Tells when the screen changes, for as long as the phone is ready for input.
    /// `None` when it cannot. It may miss a change, and it never says what changed.
    fn changes(&mut self) -> Option<Changes>;
    /// Independently sampled foreground (including lock state), logical AX
    /// bounds in points and interface direction at this instant. Never infer
    /// these from a previous tree, a listener heartbeat or encoded pixels.
    /// Return None unless all three are synchronously available locally.
    fn input_surface(&self) -> Option<(Front, tree::Size)> {
        None
    }
    /// Most recent decoded picture from the input stream. Never start a capture here.
    fn tap_frame(&self) -> TapFrame {
        TapFrame::Unsupported
    }
    /// A local, read-only sample for delivery feedback after a sent tap.
    /// It must expire with the listener or decoder. Never used for input.
    fn tap_observer(&self) -> Option<TapObserver> {
        None
    }
    /// The input stream has no decoder chain yet. Prime it before a
    /// Calculator scan so that asking for a key frame cannot invalidate AX.
    fn needs_tap_frame(&self) -> bool {
        false
    }
    /// Ask the open input stream for a reference picture before a named tap.
    fn request_tap_frame(&mut self, _until: Instant) {}
    /// When the input stream last asked for a key frame. Only for diagnostics.
    fn key_asked(&self) -> Option<(Instant, KeyBy)> {
        None
    }
    /// Earliest packet of a continuous, sender-confirmed picture being
    /// assembled or most recently marked. Only a hint to wait, never evidence for a tap.
    fn launch_frame_start(&self) -> Option<Instant> {
        None
    }
    /// The last gap on the current video stream, if known.
    fn video_skip(&self) -> VideoSkip {
        VideoSkip::NoKeyframe
    }
    fn unclear(&self, _kind: UnclearKind) {}
    fn stopped(&self, _kind: StopKind, _stage: StopStage) {}
    /// Optional local timing diagnostics. This never contacts the phone.
    fn calculator_skip(&self, _skip: CalculatorSkip) {}
    /// Somebody wants to know how much pictures of the keys differ. Otherwise
    /// none are kept for that.
    fn is_timed(&self) -> bool {
        false
    }
    /// The decoder is caught up to this complete, marked picture on a
    /// continuous live stream. Never infer this from silence alone.
    fn stationary_frame(&self, _came: Instant) -> bool {
        false
    }
    /// Start and latest frame of the current uninterrupted video stream.
    /// Only local evidence counts. A retained scene alone cannot establish this.
    fn video_span(&self) -> Option<(Instant, Instant)> {
        None
    }
    /// Something small on the screen moves all the time, so [`Device::changes`] may
    /// miss another small change. Then a still screen alone never shows that the
    /// same app is in front. A device around another one has to pass this on.
    fn is_flickering(&mut self) -> bool;
    /// Tells what is in front without being asked, for as long as the phone is ready
    /// for input. `None` when it cannot, and then only [`Device::ask_front`] says. A
    /// device around another one has to pass this on, or input is slower.
    fn fronts(&mut self) -> Option<Fronts> {
        None
    }
    /// Resume foreground and lock notifications alone after the idle
    /// release of the keyboard and video. Never start a screen read here.
    fn resume_screen_events(&mut self) {}
    /// Which applications must interrupt this request even on a late
    /// suspension or exit. Devices wrapping a listener must forward this.
    fn protect_apps(&mut self, _apps: &[String]) {}
    /// A local snapshot only. Implementations without history can omit this.
    fn front_revision(&self) -> Option<FrontRevision> {
        None
    }

    /// Somebody asked for something, or it is done. Meanwhile, nothing that is only for
    /// a viewer may get in its way. A device around another one has to pass this on, or
    /// input is slower.
    fn works(&mut self, _is_busy: bool) {}
    fn touch(&mut self, touch: Touch) -> impl Future<Output = Result<(), Fault>> + Send;
    /// Move the accessibility focus to an element of a reading, by its
    /// [`tree::RawElement::handle`], without pressing it. `Failed` and `Unsupported` mean that
    /// nothing was asked for. A device around another one has to pass this on.
    fn focus(&mut self, _handle: &[u8]) -> impl Future<Output = Result<(), Fault>> + Send {
        async { Err(Fault::Unsupported) }
    }
    fn key(&mut self, usage: u8, down: bool) -> impl Future<Output = Result<(), Fault>> + Send;
    /// The emoji keyboard was open at the last answer about the app in front. Keys
    /// then write Latin letters, whatever the keyboard was before.
    fn has_emoji_keyboard(&self) -> bool;
    /// A reading may still be running on the phone, so this connection takes no other. A
    /// new connection does.
    fn is_reading_stuck(&self) -> bool;
    /// Hold down exactly these keys, and let go of all others in the same moment.
    fn keys(&mut self, down: &[u8]) -> impl Future<Output = Result<(), Fault>> + Send;
    fn button(
        &mut self,
        button: Button,
        down: bool,
    ) -> impl Future<Output = Result<(), Fault>> + Send;
    fn set_clipboard(&mut self, text: &str) -> impl Future<Output = Result<(), Fault>> + Send;
}

/// `None` when the phone did not say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Power {
    /// How full the battery is.
    pub percent: Option<u8>,
    pub charging: Option<bool>,
}

type KnownApps = Arc<std::sync::Mutex<Arc<Vec<App>>>>;
pub type Powering = Pin<Box<dyn Future<Output = Power> + Send>>;
pub type Naming = Pin<Box<dyn Future<Output = Vec<AtHome>> + Send>>;
pub type Listing = Pin<Box<dyn Future<Output = Result<Vec<App>, Fault>> + Send>>;
pub type Asking = Pin<Box<dyn Future<Output = Result<Front, Fault>> + Send>>;
/// What the screen is doing, without saying what is on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scene {
    /// Nothing moves. False until that is known.
    pub is_still: bool,
    /// When a still screen last began to change.
    pub changed: Option<Instant>,
    /// When it was last seen to be still again.
    pub settled: Option<Instant>,
}

impl Scene {
    /// The last time it is known to have moved, which can be long after it began to.
    pub fn last_moved(&self) -> Option<Instant> {
        self.changed.max(self.settled)
    }
}

pub type Changes = watch::Receiver<Scene>;

// A picture older than this needs independent evidence of stillness.
const PAD_QUIET: Duration = Duration::from_millis(150);

pub type TapObserver = Box<dyn Fn() -> Option<(TapFrame, FrontRevision)> + Send>;

/// Local comparison only. A missing frame on a video device must not start a slow RPC.
#[derive(Clone)]
pub enum TapFrame {
    Unsupported,
    Missing,
    Current {
        /// Earliest packet receipt, before reassembly and decoding.
        came: Instant,
        generation: u64,
        picture: Arc<rusty_h265::Picture>,
    },
}

type AfterEnd = Arc<OnceLock<(Instant, Front)>>;

/// Local listener state for devices that retain transitions between publications.
#[derive(Clone)]
pub struct FrontRevision {
    // Shared by all revisions of the same request. The listener can outlive it.
    keep_out: Arc<[String]>,
    // Stays true across gaps, even when no snapshot can be reused.
    tracks_app: bool,
    // Time and layout generation at the first completed monitor heartbeat.
    // The initial process list can still be in flight at this point.
    first_beat: Option<(Instant, u64)>,
    // Only monitors with a reconciled process list and AX invalidations
    // can authorize reuse. Ordinary foreground watches leave this unset.
    screen: Option<u64>,
    changes: u64,
    // Included in changes. Only an independently verified canvas tap can
    // distinguish a run of duplicate app arrivals from other invalidations.
    repeated_arrivals: u64,
    // Do not bind a retained picture to a later reconciled app or layout.
    changed_at: Option<Instant>,
    keyboard_changes: u64,
    // WebContent can take focus without a foreground or layout change.
    web_changes: u64,
    app_changes: u64,
    // The last app generation that a matching field and a fresh direct
    // answer cannot explain. Reconciliation must never erase a veto.
    last_interruption: u64,
    interruption: Interruption,
    // The first publication and a first direct Home answer both matter
    // to a launch, even when neither invalidates a screen.
    foreground_events: u64,
    // Runs of process notifications, including states that do not put an
    // app in front. A lost prefix makes a launch unprovable.
    transitions: Arc<VecDeque<(u64, AppState)>>,
    // The same, and what cleared them. Nothing is proven by this. It only
    // tells a lost beat from a switch.
    past: Arc<VecDeque<(u64, Past, Came)>>,
    how: Option<BreakHow>,
    // The first definite value may already be covered by unclear news.
    last: Option<std::sync::Arc<Front>>,
    source: u64,
    // Count every definite observation, even a repeat after unclear news.
    observed: u64,
    // Most recent observation different from the current definite value.
    different: u64,
    provisional: bool,
    // The cached aggregate has named an app but no list has confirmed it.
    notification_only: bool,
    // Only a direct question started after this channel closed can set this.
    after_end: Option<AfterEnd>,
    gaps: u64,
    doubts: u64,
    unclear: bool,
}

#[derive(Clone, PartialEq)]
enum AppState {
    Foreground(Front),
    // A direct confirmation ahead of the Home listener is still a
    // contradiction for every check except launch reconciliation.
    DirectFromHome(Front),
    Background(Front),
    // A direct Home answer can race the listener's independent list.
    // Invalidate the view even if that list has already settled.
    PendingHome { settled: bool },
    // The first list after a raw arrival still lists Home. A Home
    // notification or a return from a reconciled app never qualifies.
    ListedHome,
    // Removing the unconfirmed foreground process from the cached list
    // exposed Home. This is not a SpringBoard arrival or a fresh list.
    CachedHome,
}

#[derive(Clone, PartialEq)]
enum Past {
    State(AppState),
    Broken(Break),
}

/// How and when a piece of news came. Only for `--timing`.
#[derive(Clone, Copy, PartialEq)]
struct Came {
    at: Instant,
    how: Option<BreakHow>,
    /// A full list had settled what was in front before.
    settled: bool,
}

/// Older ones are forgotten, and then nobody can say what they were.
const PAST: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Publication {
    Provisional,
    List,
    Cached,
}

// Only fixed categories may reach call timings. Never include a process,
// the contents of an AX field or the text of an unclear foreground.
#[derive(Clone, Copy)]
enum Interruption {
    App,
    List,
    Touch,
    Lock,
    Listener,
    Focus,
}

impl From<Interruption> for Break {
    fn from(why: Interruption) -> Self {
        match why {
            Interruption::App => Self::OtherApp,
            Interruption::List => Self::Unclear,
            Interruption::Touch => Self::Touch,
            Interruption::Lock => Self::Lock,
            Interruption::Listener => Self::Gap,
            Interruption::Focus => Self::Layout,
        }
    }
}

impl Interruption {
    fn timing(self) -> &'static str {
        match self {
            Self::App => "typing interrupted by app",
            Self::List => "typing interrupted by unclear foreground",
            Self::Touch => "typing interrupted by possible touch",
            Self::Lock => "typing interrupted by lock",
            Self::Listener => "typing interrupted by listener",
            Self::Focus => "typing interrupted by focus or layout",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PictureWatch {
    source: u64,
    changes: u64,
    repeated_arrivals: u64,
}

impl PictureWatch {
    fn single_repeat(self, old: Self) -> bool {
        self.repeats_only(old) && self.changes - old.changes == 1
    }

    pub(crate) fn repeats_only(self, old: Self) -> bool {
        self.source == old.source
            && self.changes > old.changes
            && self.changes - old.changes
                == self.repeated_arrivals.saturating_sub(old.repeated_arrivals)
    }
}

impl FrontRevision {
    fn picture_watch(&self) -> PictureWatch {
        PictureWatch {
            source: self.source,
            changes: self.changes,
            repeated_arrivals: self.repeated_arrivals,
        }
    }

    fn epoch(&self) -> (u64, u64, u64) {
        (self.source, self.changes, self.foreground_events)
    }

    /// What made an answer from `old` worthless. Only for `--timing`.
    fn no_use_since(&self, old: &Self) -> NoUse {
        let mut news = self.past.iter().filter(|(at, ..)| {
            // Everything from `old` on that is still known.
            *at >= old.foreground_events
        });
        if self.source != old.source
            || news.any(|(_, past, _)| {
                matches!(
                    past,
                    Past::Broken(Break::Gap | Break::Lost | Break::Unnamed | Break::Unclear)
                )
            })
        {
            NoUse::Listener
        } else if self.foreground_events != old.foreground_events
            || self.app_changes != old.app_changes
        {
            NoUse::News
        } else if self.changes != old.changes {
            NoUse::Layout
        } else {
            NoUse::Old
        }
    }

    // Even an identified departure cannot establish which app stayed.
    fn needs_first_list(&self) -> bool {
        self.provisional || (self.gaps != 0 && self.observed == 0)
    }

    // A direct answer can move ahead of the last published foreground.
    fn contradicts_arrival(&self, front: &Front) -> bool {
        self.arrival().is_some_and(|last| last != front)
    }

    fn last_foreground(&self) -> Option<&AppState> {
        self.transitions
            .iter()
            .rev()
            .find_map(|(_, state)| match state {
                AppState::Foreground(_)
                | AppState::DirectFromHome(_)
                | AppState::ListedHome
                | AppState::CachedHome => Some(state),
                AppState::Background(_) | AppState::PendingHome { .. } => None,
            })
    }

    // A raw foreground notification supersedes any earlier direct answer,
    // even before the next heartbeat publishes it.
    fn listener_at_home(&self) -> bool {
        self.last.as_deref() == Some(&Front::Home)
            && matches!(
                self.last_foreground(),
                Some(
                    AppState::Foreground(Front::Home)
                        | AppState::DirectFromHome(_)
                        | AppState::ListedHome
                        | AppState::CachedHome
                )
            )
    }

    fn arrival(&self) -> Option<&Front> {
        match self.last_foreground()? {
            AppState::Foreground(front) | AppState::DirectFromHome(front) => Some(front),
            AppState::ListedHome | AppState::CachedHome => Some(&Front::Home),
            _ => None,
        }
    }

    fn note(&mut self, state: Result<AppState, Break>) {
        let since = self.foreground_events;
        self.foreground_events += 1;
        let past = Arc::make_mut(&mut self.past);
        if past.len() == PAST {
            past.pop_front();
        }
        past.push_back((
            since,
            match &state {
                Ok(state) => Past::State(state.clone()),
                Err(why) => Past::Broken(*why),
            },
            Came {
                at: Instant::now(),
                how: self.how,
                settled: self.screen.is_some(),
            },
        ));
        let Ok(state) = state else {
            Arc::make_mut(&mut self.transitions).clear();
            return;
        };
        if self
            .transitions
            .back()
            .is_some_and(|(_, old)| *old == state)
        {
            return;
        }
        let runs = Arc::make_mut(&mut self.transitions);
        if runs.len() == 8 {
            runs.pop_front();
        }
        runs.push_back((since, state));
    }

    fn note_arrival(&mut self, arrival: Option<&Front>) {
        self.note(match arrival {
            Some(front @ (Front::App(_) | Front::Home)) => Ok(AppState::Foreground(front.clone())),
            Some(front) => Err(Break::by(front)),
            None => Err(Break::Unnamed),
        });
    }

    fn invalidate(&mut self, arrival: Option<&Front>) {
        self.note_arrival(arrival);
        self.interrupt(match arrival {
            Some(Front::Locked) => Interruption::Lock,
            None if self.last.as_deref() == Some(&Front::Locked) => Interruption::Lock,
            Some(Front::Unclear(_) | Front::Hidden) => Interruption::List,
            _ => Interruption::App,
        });
    }

    fn interrupt(&mut self, why: Interruption) {
        self.invalidate_screen();
        self.last_interruption = self.app_changes;
        self.interruption = why;
    }

    fn invalidate_screen(&mut self) {
        self.changed_at = Some(Instant::now());
        self.changes += 1;
        self.app_changes += 1;
        self.screen = None;
    }

    fn layout_changed(&mut self) {
        self.changed_at = Some(Instant::now());
        self.changes += 1;
        self.screen = self.screen.map(|_| self.changes);
    }
}

/// A fresh log belongs to exactly one notification channel.
#[derive(Clone)]
pub struct FrontLog(std::sync::Arc<std::sync::Mutex<FrontRevision>>);

impl Default for FrontLog {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let revision = FrontRevision {
            keep_out: Arc::default(),
            tracks_app: false,
            first_beat: None,
            screen: None,
            changes: 0,
            repeated_arrivals: 0,
            changed_at: None,
            keyboard_changes: 0,
            web_changes: 0,
            app_changes: 0,
            last_interruption: 0,
            interruption: Interruption::App,
            foreground_events: 0,
            transitions: Arc::default(),
            past: Arc::default(),
            how: None,
            last: None,
            source: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            observed: 0,
            different: 0,
            provisional: false,
            notification_only: false,
            after_end: None,
            gaps: 0,
            doubts: 0,
            unclear: false,
        };
        Self(std::sync::Arc::new(std::sync::Mutex::new(revision)))
    }
}

impl FrontLog {
    /// Update the policy without losing any earlier interruption.
    pub fn protect_apps(&self, apps: Arc<[String]>) {
        self.0.lock().unwrap().keep_out = apps;
    }

    /// The only way to write news, so that each one says how it came.
    fn noting(&self, how: Option<BreakHow>) -> std::sync::MutexGuard<'_, FrontRevision> {
        let mut rev = self.0.lock().unwrap();
        rev.how = how;
        rev
    }

    fn listening(&self, at: Instant) {
        let mut revision = self.0.lock().unwrap();
        revision.first_beat = Some((at, revision.changes));
    }

    /// A process list ordered after enabling notifications, with no intervening change.
    pub fn reconciled(&self) {
        let mut revision = self.0.lock().unwrap();
        revision.tracks_app = true;
        revision.notification_only = false;
        revision.screen = Some(revision.changes);
    }

    /// Invalidate the layout even when a change leaves the same app in front.
    pub fn changed(&self, app: bool) {
        let mut revision = self.noting(None);
        if app {
            revision.invalidate(None);
        } else {
            revision.layout_changed();
        }
    }

    /// An identified system keyboard can move a field during arming.
    /// Preserve the app history, including any earlier interruption.
    pub fn keyboard_changed(&self) {
        let mut rev = self.0.lock().unwrap();
        rev.layout_changed();
        rev.keyboard_changes += 1;
    }

    fn interrupted(&self, why: Interruption) {
        let mut rev = self.noting(None);
        rev.note(Err(why.into()));
        rev.interrupt(why);
    }

    // A known non-app process can invalidate the screen while the
    // keyboard changes. Keep that invalidation for every point check.
    fn overlay(&self) {
        let mut rev = self.noting(None);
        rev.note(Err(Break::Covered));
        rev.invalidate_screen();
    }

    /// A departure without a more specific state may be a foreground exit.
    pub fn app_state(&self, front: Front, in_front: bool, before_list: bool) {
        self.process_state(
            front,
            if in_front { iphone::IN_FRONT } else { 4 },
            before_list,
        );
    }

    /// False means the notification cannot move the foreground or its layout.
    /// The listener must leave both the process list and the settling clock alone.
    pub fn process_state(&self, front: Front, state: i64, before_list: bool) -> bool {
        if let Front::App(id) = &front {
            let mut rev = self.noting(Some(BreakHow::Protected));
            if rev.keep_out.iter().any(|app| app.eq_ignore_ascii_case(id)) {
                // An arrival may have been lost. Never let a launch or a
                // matching direct answer account for a protected departure.
                rev.note(Err(Break::OtherApp));
                rev.interrupt(Interruption::App);
                rev.gaps += 1;
                return true;
            }
            let current = match rev.last.as_deref() {
                Some(Front::App(app)) => Some(app.eq_ignore_ascii_case(id)),
                _ => None,
            };
            if current != Some(true) {
                if iphone::is_web_service(id) {
                    // Any state may be the only notice of a switch to a web
                    // field. Challenge the next key, never a completed input.
                    if id.eq_ignore_ascii_case(iphone::WEB_CONTENT) {
                        rev.web_changes += 1;
                    }
                    return false;
                }
                if iphone::is_keyboard_service(id) {
                    rev.layout_changed();
                    rev.keyboard_changes += 1;
                    return true;
                }
                if iphone::is_system_service(id) {
                    rev.layout_changed();
                    return true;
                }
                // iOS 27 can suspend (2) or terminate (1) an app long
                // after it left. State 4 can still be the first sign of a switch.
                if matches!(state, 1 | 2)
                    && !before_list
                    && rev.screen.is_some()
                    && !rev.unclear
                    && !rev.provisional
                    && current == Some(false)
                {
                    return false;
                }
            }
        }
        if state == iphone::IN_FRONT {
            self.arrived(&front);
            if before_list {
                self.observe(&front, Publication::Provisional);
            }
        } else {
            self.background(front, state, before_list);
        }
        true
    }

    /// An arrival invalidates snapshots even before the full list is available.
    fn arrived(&self, front: &Front) {
        let mut rev = self.noting(Some(BreakHow::Foreground));
        // A repeated foreground notification still invalidates coordinates.
        // It doesn't by itself say the app lost the keyboard.
        if rev.last.as_deref() == Some(front) {
            if matches!(front, Front::App(_)) && !rev.provisional && !rev.unclear {
                rev.repeated_arrivals += 1;
            }
            rev.note_arrival(Some(front));
            rev.invalidate_screen();
        } else {
            rev.invalidate(Some(front));
        }
    }

    // This invalidates input just like any other departure. Only a launch
    // can account for the process, and it cannot use this as an arrival.
    fn background(&self, front: Front, state: i64, before_list: bool) {
        let mut rev = self.noting(Some(match state {
            1 => BreakHow::Terminated,
            2 => BreakHow::Suspended,
            4 => BreakHow::Background,
            _ => BreakHow::Other,
        }));
        rev.note(Ok(AppState::Background(front)));
        rev.interrupt(Interruption::App);
        if before_list {
            rev.gaps += 1;
        }
    }

    // A direct question can disprove the listener but cannot publish news.
    // Before its first list, repeated answers about the same app are not
    // additional switches. Retain contradictory answers in the history.
    #[cfg(test)]
    pub(crate) fn answered(&self, answer: Option<&Front>) {
        self.answer_at(answer, self.revision().epoch()).unwrap();
    }

    // Compare and record under one lock. A direct answer can itself
    // advance the epoch, so return the exact revision it established.
    fn answer_at(
        &self,
        answer: Option<&Front>,
        expected: (u64, u64, u64),
    ) -> Option<FrontRevision> {
        let mut rev = self.noting(Some(BreakHow::Asked));
        if rev.epoch() != expected {
            return None;
        }
        let latest = match rev.transitions.back() {
            Some((_, AppState::Foreground(front))) => Some(front),
            _ => None,
        };
        match (rev.last.as_deref(), answer) {
            (_, Some(front @ Front::App(_))) if rev.listener_at_home() => {
                rev.note(Ok(AppState::DirectFromHome(front.clone())));
                rev.interrupt(Interruption::App);
            }
            (Some(last), Some(Front::Home))
                if !rev.provisional
                    && !rev.unclear
                    && (matches!(last, Front::App(_)) && rev.arrival() == Some(last)
                        || *last == Front::Home
                            && matches!(
                                rev.last_foreground(),
                                Some(AppState::DirectFromHome(_))
                            )) =>
            {
                let settled = rev.screen.is_some();
                rev.note(Ok(AppState::PendingHome { settled }));
                rev.interrupt(Interruption::List);
            }
            (Some(last), Some(front)) if last == front && rev.contradicts_arrival(front) => {
                rev.invalidate(None)
            }
            (Some(last), Some(front)) if last == front => (),
            (None, Some(front)) if latest == Some(front) => (),
            // Home is evidence even before the first list. Preserve a
            // pristine Home snapshot candidate without publishing a view.
            (None, Some(front @ Front::Home)) if rev.app_changes == 0 => {
                rev.note_arrival(Some(front))
            }
            (None, Some(front @ Front::Home)) => rev.invalidate(Some(front)),
            (None | Some(Front::Home | Front::App(_)), Some(front @ Front::App(_))) => {
                rev.invalidate(Some(front))
            }
            (_, Some(Front::Locked)) => {
                rev.note(Err(Break::Lock));
                rev.interrupt(Interruption::Lock);
            }
            _ => {
                rev.note(Err(match answer {
                    Some(front @ Front::Unclear(_)) => Break::by(front),
                    _ => Break::Covered,
                }));
                rev.interrupt(Interruption::List);
            }
        }
        Some(rev.clone())
    }

    /// Record a full list inside the watch write, including a return to the
    /// same app. A list can reveal another app without an arrival notification.
    pub fn record(&self, front: &Front) {
        self.observe(front, Publication::List);
    }

    /// Republish a cached view after recording individual notifications.
    /// Never use this for a fresh list of foreground processes.
    pub fn record_cached(&self, front: &Front) {
        self.observe(front, Publication::Cached);
    }

    // A partial list can disprove the target but cannot authorize Return.
    fn observe(&self, front: &Front, source: Publication) {
        let mut revision = self.noting(Some(BreakHow::List));
        revision.provisional = source == Publication::Provisional;
        let unclear = matches!(front, Front::Unclear(_));
        if unclear && source == Publication::Cached && front.asks().is_none() {
            // Raw notifications already invalidate independently. A heartbeat
            // repeating the same uncertainty must let a direct query finish.
            if revision.unclear {
                return;
            }
            // Only a cached aggregate has already accounted for each raw
            // event. An unclear full list can hide an unannounced second app.
            revision.note(Err(Break::by(front)));
            revision.invalidate_screen();
        } else if source == Publication::Cached
            && *front == Front::Home
            && revision.notification_only
            && revision.screen.is_none()
            && matches!(revision.transitions.back(), Some((_, AppState::Background(app)))
                if Some(app) == revision.last.as_deref() && Some(app) == revision.arrival())
        {
            revision.note(Ok(AppState::CachedHome));
            revision.interrupt(Interruption::App);
        } else if source == Publication::List
            && *front == Front::Home
            && revision.notification_only
            && revision.screen.is_none()
            && revision.arrival() == revision.last.as_deref()
        {
            revision.note(Ok(AppState::ListedHome));
            revision.interrupt(Interruption::List);
        } else if unclear || revision.last.as_deref().is_some_and(|last| last != front) {
            let from_screen = matches!(revision.last.as_deref(), Some(Front::Home | Front::App(_)));
            revision.invalidate(from_screen.then_some(front));
        } else if revision.last.is_none() {
            revision.note_arrival(Some(front));
        } else if source == Publication::List && revision.contradicts_arrival(front) {
            // A fresh list can reveal a return to the last published screen.
            // Repeating the cached screen on a heartbeat cannot.
            revision.invalidate(None);
        }
        if unclear && !revision.unclear {
            revision.doubts += 1;
        }
        if source != Publication::Cached || revision.last.as_deref() != Some(front) {
            revision.notification_only = source == Publication::Cached
                && matches!(front, Front::App(_))
                && revision.arrival() == Some(front);
        }
        revision.unclear = unclear;
        if !unclear {
            if revision.last.as_deref() != Some(front) {
                revision.different = revision.observed;
                revision.last = Some(std::sync::Arc::new(front.clone()));
            }
            revision.observed += 1;
        }
    }

    /// A sign of life came late, so something may have been missed.
    fn gap(&self) {
        self.lost(Break::Gap);
    }

    #[cfg(test)]
    pub(crate) fn misses_a_beat(&self) {
        self.gap();
    }

    #[cfg(test)]
    pub(crate) fn is_touched(&self) {
        self.interrupted(Interruption::Touch);
    }

    // A departure without a baseline cannot be attributed to a specific app.
    // It invalidates this span without publishing a fabricated foreground.
    fn unnamed(&self) {
        self.lost(Break::Unnamed);
    }

    fn lost(&self, why: Break) {
        let mut rev = self.noting(None);
        rev.note(Err(why));
        rev.interrupt(Interruption::Listener);
        rev.gaps += 1;
    }

    pub fn revision(&self) -> FrontRevision {
        self.0.lock().unwrap().clone()
    }
}

/// What is in front, as the phone tells it on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub front: Front,
    /// When `front` became this.
    pub since: Instant,
    /// The phone was asked for a sign of life at this time and answered, so it had
    /// told everything it knew until then. The news itself may still be late, see
    /// [`Limits::news`].
    pub asked: Instant,
    /// Something has been coming or going since then, and it may still become another
    /// app: on the way Home, the app counts as in front until the end.
    pub moving_since: Option<Instant>,
}

/// `None` inside until the phone has told it once. Once the sender is gone, nobody
/// listens any more.
pub type Fronts = watch::Receiver<Option<Heard>>;
pub type Reading = Pin<Box<dyn Future<Output = Result<RawScreen, Fault>> + Send>>;

pub type Turning = Pin<Box<dyn Future<Output = Option<tree::Orientation>> + Send>>;
pub type TreeReading = Pin<Box<dyn Future<Output = Result<RawTree, Unread>> + Send>>;

/// Opens connections. Called again whenever the last one is gone.
pub trait Connect: Send + 'static {
    type Device: Device;
    /// Sets its own time limits, because waiting for the owner may take minutes.
    fn connect(&mut self, say: Say<'_>)
    -> impl Future<Output = Result<Self::Device, Fault>> + Send;
    /// Opens more services over the same connection. `None` when it cannot.
    fn services(&self) -> Option<Services> {
        None
    }
    /// The video of every connection it opens. `None` when it has none. One around
    /// another has to pass this on.
    fn film(&self) -> Option<Film> {
        None
    }
}

/// Opens a service by its name over the connection that is there at that moment,
/// for what this module does not cover.
pub type Services = Arc<dyn Fn(&'static str) -> Opening + Send + Sync>;
pub type Opening =
    Pin<Box<dyn Future<Output = crate::phone::Result<Box<dyn idevice::ReadWrite>>> + Send>>;

/// Waiting times and sizes. The defaults are first guesses to be tuned on a phone.
#[derive(Debug, Clone)]
pub struct Limits {
    /// How long a request may wait for its turn, including for a connection.
    pub queue: Duration,
    /// How many requests may wait at once.
    pub queue_length: usize,
    /// The first pause after a failed connection. It doubles up to `retry_max`.
    pub retry_first: Duration,
    pub retry_max: Duration,
    /// How often an unused connection is checked.
    pub ping: Duration,
    /// A connection can go quiet for a minute and recover, and on cellular a new
    /// one is refused. So only look for a new one after this long, and keep the
    /// old one until the new one works. Nothing runs in it meanwhile.
    pub quiet: Duration,
    /// Opening an app, listing apps, or getting ready for input.
    pub open: Duration,
    /// One question to the phone.
    pub call: Duration,
    pub capture: Duration,
    /// Reading the screen within another action.
    pub read: Duration,
    /// How long the phone stays ready after the last request, because getting
    /// ready again takes a second. Meanwhile it streams its screen.
    pub idle: Duration,
    /// One touch or key event.
    pub event: Duration,
    /// An answer about the app in front that took longer than this is too old to
    /// send an input on.
    pub fresh: Duration,
    /// How long a capture shows that nothing covers the app. The owner may open
    /// Control Center at any time.
    pub seen: Duration,
    /// How long to watch for a change on screen after an input.
    pub change: Duration,
    /// How long to wait for the screen to stop changing after an input.
    pub settle: Duration,
    /// Everything a single request does, except letting go and checking.
    pub action: Duration,
    /// The same for a whole batch that does not say its own [`Batch::time`].
    pub batch: Duration,
    pub batch_steps: usize,
    pub tap_hold: Duration,
    /// Between two taps on points that follow each other in a batch.
    pub tap_gap: Duration,
    /// How many quick taps can go out before waiting for another foreground
    /// signal. Heartbeats can continue while a switch notification is delayed,
    /// so more than this many taps can reach the new app.
    pub quick_taps: usize,
    pub key_hold: Duration,
    pub button_hold: Duration,
    pub key_gap: Duration,
    /// The phone writes letters slower than they are sent, at most this long for
    /// each key.
    pub key_lag: Duration,
    /// At most this many keys wait on the phone to be written.
    pub keys_ahead: u32,
    /// At most this many keys go out after the last question about the app in front
    /// that was answered well. Then typing waits for an answer.
    pub unproven_keys: usize,
    /// From the last letter until the keyboard may go away.
    pub key_rest: Duration,
    /// From the last letter of a password until its login is over. An iPhone may show that
    /// letter for a moment, before it is a dot too.
    pub last_letter: Duration,
    /// Around spaces.
    pub space_gap: Duration,
    /// From the last letter to Caps Lock, which changes the keyboard. An iPhone
    /// ignores it for almost 200 ms after another key.
    pub caps_gap: Duration,
    /// From Caps Lock to the next Shift. Within about 100 ms, an iPhone often locks the
    /// capitals. Other keys can follow at once.
    pub caps_to_shift: Duration,
    /// Around Control-Space, for an iPhone where Caps Lock does not change the
    /// keyboard.
    pub switch_gap: Duration,
    /// From Control-Space to the next space. On a phone, spaces within
    /// about a second went missing, while letters did not.
    pub switch_to_space: Duration,
    /// Ask again what is in front after this long while typing. The keys go on
    /// meanwhile, up to [`Limits::unproven_keys`].
    pub recheck: Duration,
    /// The same while the phone tells by itself which app comes, in case it leaves
    /// something out.
    pub recheck_news: Duration,
    /// Where the phone tells on its own what is in front, input stops when the last
    /// sign that it still does is older than this, and the phone is asked.
    pub unseen: Duration,
    /// How late the phone may tell that another app came to the front. Until then,
    /// no news does not mean that the app is the same. Too short a time lets input
    /// and pictures reach another app unnoticed.
    pub news: Duration,
    /// The same for letters while a text is typed. Right after connecting, news is later,
    /// so until [`Limits::news_warm`] has passed, [`Limits::news`] counts for them too.
    pub news_for_letters: Duration,
    /// From the first news of a connection.
    pub news_warm: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        let s = Duration::from_secs;
        let ms = Duration::from_millis;
        Self {
            queue: s(30),
            queue_length: 16,
            open: s(30),
            retry_first: s(1),
            retry_max: s(60),
            ping: s(60),
            quiet: s(180),
            call: s(10),
            capture: s(60),
            read: s(20),
            idle: s(30),
            event: s(3),
            fresh: s(3),
            seen: s(60),
            change: s(1),
            settle: s(5),
            action: s(120),
            batch: s(120),
            batch_steps: 20,
            tap_hold: ms(50),
            tap_gap: ms(150),
            quick_taps: 3,
            key_hold: ms(5),
            button_hold: ms(200),
            key_gap: ms(10),
            key_lag: ms(35),
            keys_ahead: 8,
            unproven_keys: 30,
            key_rest: ms(500),
            last_letter: ms(2000),
            space_gap: ms(25),
            caps_gap: ms(400),
            caps_to_shift: ms(300),
            switch_gap: ms(400),
            switch_to_space: ms(2500),
            recheck: ms(100),
            recheck_news: s(3),
            unseen: s(1),
            news: s(2),
            news_for_letters: s(1),
            news_warm: s(5),
        }
    }
}

/// How an input ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Everything went out. The app may still have ignored it.
    Sent,
    /// Nothing reached the phone. Trying again is safe.
    NotSent,
    /// Some of it may have reached the phone. Do not repeat it; look first.
    Unknown,
}

/// An element offered as an answer to an ambiguous or failed search.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub kind: Kind,
    pub name: Option<String>,
    pub value: Option<String>,
    pub frame: Frame,
}

impl From<&Element> for Candidate {
    fn from(e: &Element) -> Self {
        Self {
            kind: e.kind,
            name: e.name.clone(),
            value: if e.secure { None } else { e.value.clone() },
            frame: e.frame,
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Reason {
    #[error("not connected to the iPhone: {0}")]
    NotConnected(String),
    #[error("too many requests are waiting")]
    Busy,
    #[error("other requests took too long")]
    Waited,
    #[error("the caller left")]
    CallerLeft,
    #[error("the control worker stopped")]
    Stopped,
    #[error("the request was stopped")]
    Interrupted,
    /// By [`Control::stop_because`], with its reason.
    #[error("{0}")]
    StoppedBecause(String),
    #[error("an earlier input may or may not have arrived; read or capture the screen first")]
    LookFirst,
    #[error("say which app this is for, or read its screen first")]
    NoExpectedApp,
    /// The text leaves out what is in front. [`Reason::front`] has it.
    #[error("{}", if *actual == Front::Locked { "the iPhone is locked" } else { "the expected app is not in front" })]
    WrongApp { expected: Expect, actual: Front },
    #[error("Control Center or something else of the system covers the app")]
    CoveredBySystem,
    #[error(
        "the screen does not say if Control Center covers the app; capture it, look, and name that capture in the request"
    )]
    MayBeCovered,
    #[error(
        "this iPhone does not say which app is in front, so it gets no input; check that Developer Mode is on"
    )]
    AppHidden,
    #[error("sent, but nobody could check which app was in front")]
    AppNotChecked,
    /// The tap went out. [`Report::front`] says what is in front.
    #[error("the tap went out, and another app is in front now")]
    OtherApp,
    #[error("the iPhone is answering too slowly to send an input safely")]
    TooSlow,
    /// Nothing went out, or only the first tap: the outcome says which.
    #[error("nobody could tell in time that a second tap would still go to the same screen")]
    SecondTapUnsafe,
    #[error("a finger or key may still be down, because the iPhone did not confirm the release")]
    StillDown,
    #[error("the screen turned or the reading does not match its orientation")]
    Landscape,
    #[error("the iPhone did not say which way its screen is turned")]
    OrientationUnknown,
    /// For [`Control::tap_read`], which then cannot tell what else is there.
    #[error("the iPhone did not send everything that is on its screen")]
    Incomplete,
    /// What the caller of [`Control::tap_read`] said.
    #[error("{0}")]
    NotPicked(String),
    #[error("give at least one condition to look for")]
    BlankSelector,
    #[error("nothing on screen matches")]
    NotFound { on_screen: Vec<Candidate> },
    #[error("{} elements match; choose one", .0.len())]
    Ambiguous(Vec<Candidate>),
    #[error("that mark is from an older screen")]
    OldMark,
    #[error("something was sent since that screen was read")]
    UsedScreen,
    /// Neither which field nor what it holds, because callers do not get that.
    #[error("the text in a field changed since that screen was read, so read the screen again")]
    OtherFieldText,
    #[error("the element is no longer where it was")]
    Moved,
    #[error("the screen changed and changed back while the tap was being checked")]
    PictureReverted,
    /// For [`Control::tap_row`].
    #[error(
        "the keys were not in the same places afterwards, so it is not clear which ones were pressed"
    )]
    KeysMoved,
    #[error("something else covers the element")]
    Covered,
    /// The iPhone does not say which of the two is on top.
    #[error("something else is in the same place: {0}")]
    Overlapped(tree::Overlap),
    #[error("the element is turned off")]
    Disabled,
    #[error("the element is off screen")]
    OffScreen,
    #[error("no text field has the keyboard")]
    NoField,
    #[error("this field hides its text, so its owner has to fill it in")]
    SecureField,
    /// For [`Field::Focused`].
    #[error(
        "it is not certain that the text would go into the right field, or that this one is not for a password; look at it first"
    )]
    FieldUnclear,
    /// For [`Method::KeepWords`].
    #[error(
        "{}, so nothing was typed; type without keeping words, and compare the field with the text", not_kept(*.suggests)
    )]
    NoWordsKept {
        /// It is for a search or an address. Otherwise nobody can tell.
        suggests: bool,
    },
    /// For [`Field::Focused`] in a batch.
    #[error(
        "several fields here have the same name and place, so nothing was tapped; send one tap on its own, look at a picture, and then type"
    )]
    SameFields,
    /// For [`Control::type_password`]. The words are always the same.
    #[error("{0}")]
    PasswordField(&'static str),
    /// The same, for what may never get a password.
    #[error("{0}")]
    NoPasswordHere(&'static str),
    #[error("the current keyboard is not known, and the text depends on it")]
    KeyboardUnknown,
    #[error("cannot type this text: {0}")]
    CannotType(keys::Refused),
    #[error("{0}")]
    Invalid(String),
    #[error("apps with that name: {}", .0.len())]
    AppChoice(Vec<App>),
    /// The text leaves out what is in front. [`Reason::front`] has it.
    #[error("the app was opened, but it is not in front")]
    NotInFront(Front),
    #[error("the field could not be emptied")]
    NotCleared,
    #[error("the text was typed, but Return was held back because the field did not confirm it")]
    ReturnHeldBack,
    #[error("the keys went out, but nobody checked what the field holds now")]
    NotConfirmed,
    #[error("spaces went missing; compare the field with the text")]
    SpacesMissing,
    #[error("the field holds something else than the text")]
    OtherText,
    #[error(
        "the iPhone or the app changed quotes, dots or dashes of the text, or how a sentence starts"
    )]
    Restyled,
    /// All of the text is there. Only its field had more in it before.
    #[error("the text is there, but the field already held something, and both are in it now")]
    TextAdded,
    #[error("the field holds something else than when the text was checked, so no key was pressed")]
    ChangedSince,
    /// Counted from 1. The text has no words in it, because it may be kept.
    #[error(
        "the iPhone or the app changed {} of the text, as auto-correction does; compare the field with the text before you go on", words_in(.0)
    )]
    WordsChanged(Vec<usize>),
    #[error("the keyboard went to another field")]
    FieldChanged,
    #[error("Caps Lock went up late, so typing stopped there")]
    CapsHeld,
    /// The text leaves out which. [`Reason::front`] has it.
    #[error("this is one of the apps to leave alone")]
    KeptOut(Front),
    /// The text leaves out what is in front now. [`Reason::front`] has it.
    #[error("something else came to the front while the picture was taken")]
    OutdatedPicture(Front),
    /// Only with apps to leave alone. Another app may have shown for a moment.
    #[error(
        "the screen moved and nobody could rule out that the picture shows an app to leave alone"
    )]
    ScreenMoved,
    /// The same for a reading of the screen.
    #[error(
        "the screen kept changing while it was read, so it is not clear which app the text is from. Try again"
    )]
    KeptChanging,
    /// The app from before still counts as in front then.
    #[error("the app switcher may be open; open an app or go home first")]
    AppSwitcher,
    /// A [`Gate`] or [`Control::asking_first`] refused it, for this reason.
    #[error("{0}")]
    Refused(String),
    /// For [`Control::avoiding`].
    #[error("this would touch a part of the screen that the owner keeps out of")]
    OffLimits,
    /// Only while there are apps to keep out of.
    #[error(
        "a swipe from the top edge opens something of iOS over the app, and nobody can tell what that shows; begin at 0.08 of the height or lower"
    )]
    TopEdge,
    /// The same at the other end.
    #[error(
        "a swipe from the bottom edge leaves the app or opens something of iOS over it, and nobody can tell what that shows; begin at 0.95 of the height or higher up"
    )]
    BottomEdge,
    #[error("it is still there")]
    StillThere,
    /// After [`Control::go`].
    #[error("the button went out, but the iPhone is still somewhere else")]
    NotMoved,
    /// For [`Go::Back`].
    #[error(
        "no earlier app has been seen in front; open the app by its name, or choose it in the app switcher (recents)"
    )]
    NoEarlierApp,
    /// For the steps of a [`Step::If`] or [`Step::Until`] that did not have to be done.
    #[error("it was left out")]
    LeftOut,
    #[error("the owner paused control")]
    Halted,
    #[error("ran out of time")]
    OutOfTime,
    #[error("too little time is left to type all of it, so none of it was typed")]
    TooLittleTime,
    #[error("the screen could not be read: {0}")]
    NoScreen(Fault),
    #[error("{APPS_SILENT}. Restarting the iPhone helped the one time that this was seen")]
    AppsSilent,
    /// Opening an app by its bundle ID can work all the same.
    #[error(
        "the iPhone does not say which apps it has; give the bundle ID of the app, such as com.apple.calculator"
    )]
    AppsUnlisted,
    #[error("{0}")]
    Phone(Fault),
}

/// Seen on one phone: opening apps got no answer, also over a new connection, while
/// everything else worked. The list of apps can be silent alone.
pub const APPS_SILENT: &str = "the iPhone answers, but not when it is asked to open an app";

impl Reason {
    /// Whether waiting for the screen to change does not help.
    fn is_final(&self) -> bool {
        matches!(
            self,
            Self::NoPasswordHere(_) | Self::Interrupted | Self::CallerLeft | Self::OutOfTime
        )
    }

    /// What was in front instead. It may name a private app, so the text of the
    /// error leaves it out and the caller decides who gets to see it.
    pub fn front(&self) -> Option<&Front> {
        match self {
            Self::WrongApp { actual, .. } => Some(actual),
            Self::NotInFront(front) | Self::KeptOut(front) | Self::OutdatedPicture(front) => {
                Some(front)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Changed,
    Same,
    /// The screen could not be read before or after.
    NotCompared,
}

/// Names one capture. The number may be passed on and back, but only the number
/// of the newest capture is ever accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShotId(pub u64);

#[derive(Clone, PartialEq, Eq)]
pub struct Shot {
    pub id: ShotId,
    pub orientation: Option<tree::Orientation>,
    pub png: Vec<u8>,
}

impl fmt::Debug for Shot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}, {} bytes", self.id, self.png.len())
    }
}

/// What a decision rests on. The elements of the screen always come first, and
/// a capture only stands in where they are missing or do not say enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    Tree,
    Capture,
    /// Only for [`Report::checked`]: the screen stream showed if anything changed.
    Stream,
}

/// What came of an input.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub outcome: Outcome,
    /// Names the input in the [`Control::events`]. Only taps have one so far.
    pub input: Option<u64>,
    /// How it was known, before the input, that nothing covers the app.
    pub basis: Option<Basis>,
    /// What shows the result: [`Report::screen`] or [`Report::capture`].
    pub checked: Option<Basis>,
    /// What went wrong, or what the caller still has to check.
    pub reason: Option<Reason>,
    /// The app in front afterwards, when the phone said so.
    pub front: Option<Front>,
    pub front_changed: Option<bool>,
    pub change: Change,
    /// The screen afterwards. `None` means it was not read.
    pub screen: Option<Screen>,
    /// Taken only when the screen could not be read.
    pub capture: Option<Shot>,
    /// What the screen says now, when that is why [`Control::tap_read`] did not tap.
    pub tree: Option<Tree>,
    /// Whether the screen stopped changing in time. `None` when not waited for.
    pub settled: Option<bool>,
    pub scrolled: Option<Scrolled>,
    pub typed: Option<Typed>,
    /// Typing was stopped, and letters that were already sent may still appear for a
    /// moment.
    pub letters_follow: bool,
    /// Typing was stopped, and the other keyboard may be up now or the capitals may be
    /// locked.
    pub keyboard_left: bool,
    /// Typing was stopped between the two keys that keep a word, so the cursor may be one
    /// letter further back.
    pub cursor_left: bool,
    /// Letters that came out wrong were being deleted when typing stopped, so some of
    /// the text in the field may be gone.
    pub text_deleted: bool,
    /// For opening an app: whether it was quit first.
    pub restarted: Option<bool>,
    /// For opening an app: its bundle ID.
    pub opened: Option<String>,
}

fn not_kept(suggests: bool) -> &'static str {
    match suggests {
        true => {
            "this field is for a search or an address, and the keys that keep a word can take what \
             is suggested there"
        }
        false => "it is not certain that this is an ordinary text field",
    }
}

/// For example "words 2, 5 and 6".
fn words_in(numbers: &[usize]) -> String {
    const MOST: usize = 10;
    let mut shown: Vec<_> = numbers.iter().take(MOST).map(usize::to_string).collect();
    if numbers.len() > MOST {
        shown.push(format!("{} more", numbers.len() - MOST));
    }
    let last = shown.pop().unwrap_or_default();
    match shown.is_empty() {
        true => format!("word {last}"),
        false => format!("words {} and {last}", shown.join(", ")),
    }
}

impl Report {
    /// Whether keys went out, but the field does not hold all of the text.
    pub fn is_partial(&self) -> bool {
        self.outcome == Outcome::Sent
            && matches!(
                self.reason,
                Some(Reason::OtherText | Reason::SpacesMissing | Reason::WordsChanged(_))
            )
    }

    /// What typing may have left behind when it stopped, in words.
    pub fn left_behind(&self) -> impl Iterator<Item = &'static str> {
        [
            (
                self.letters_follow,
                "Letters that were already sent may still appear for a moment",
            ),
            (
                self.text_deleted,
                "Some of the text in the field may be deleted",
            ),
            (
                self.keyboard_left,
                "The other keyboard may be up now, or the capitals may be locked",
            ),
            (
                self.cursor_left,
                "The cursor may be before the last letter of the text",
            ),
        ]
        .into_iter()
        .filter_map(|(is_so, words)| is_so.then_some(words))
    }

    pub(crate) fn new(outcome: Outcome, reason: Option<Reason>) -> Self {
        Self {
            outcome,
            input: None,
            basis: None,
            checked: None,
            reason,
            front: None,
            front_changed: None,
            change: Change::NotCompared,
            screen: None,
            capture: None,
            tree: None,
            settled: None,
            scrolled: None,
            typed: None,
            letters_follow: false,
            keyboard_left: false,
            cursor_left: false,
            text_deleted: false,
            restarted: None,
            opened: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scrolled {
    /// Swipes that went out.
    pub steps: u32,
    /// The element looked for, if it came into view.
    pub found: Option<screen::Mark>,
}

/// Text that went out as keys or as a paste.
#[derive(Debug, Clone, PartialEq)]
pub struct Typed {
    /// `None` means the field could not be read, which is not the same as empty.
    pub before: Option<String>,
    pub after: Option<String>,
    pub verdict: Verdict,
    /// The keyboard the phone was left on.
    pub layout: Option<Layout>,
    pub returned: bool,
}

#[derive(Debug, Clone)]
pub enum Target {
    Point(Point),
    Element(Selector),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Once,
    Twice,
    Long(Duration),
}

/// What the caller saw. A private comparison can replace the shot ID but
/// cannot change the original pixels or restart the decision interval.
pub(crate) struct PictureDecision {
    /// Only a first use can restart verification, even if compare replaced the shot.
    pub unused_watch: Option<PictureWatch>,
    pub delivered_at: Instant,
    pub original: Arc<[u8]>,
    /// Third sample of a verified animation. Never renew the original deadline.
    pub canvas: Option<Arc<[u8]>>,
}

#[derive(Debug, Clone)]
pub struct Tap {
    /// Without this, the app whose screen was read last is expected.
    /// The Home Screen always has to be named.
    pub expect: Option<Expect>,
    /// The caller has just looked at this capture, and nothing like Control
    /// Center covers the app. Only needed when the screen cannot tell.
    ///
    /// Good for one request that sends something. For more taps on what it shows,
    /// use a [`Batch`].
    pub seen: Option<ShotId>,
    pub target: Target,
    pub press: Press,
    pub wait: Wait,
}

/// For [`Control::tap_read`].
#[derive(Debug, Clone)]
pub struct TapRead {
    pub how: Read,
    /// The [`Tree::screen_id`] of the screen that the caller chose from, if it came from
    /// this control. The screen has to say the same still.
    pub seen: Option<String>,
    /// Without this, the app that the screen was read from. The Home Screen always
    /// has to be named.
    pub expect: Option<Expect>,
    pub press: Press,
    pub wait: Wait,
}

/// For [`Control::slide_read`].
#[derive(Debug, Clone)]
pub struct SlideRead {
    pub how: Read,
    pub expect: Option<Expect>,
    /// From 0 to 100.
    pub to: f64,
}

/// One command can make several separate moves and a final read.
pub(crate) type SlideDirection = Arc<OnceLock<tree::Orientation>>;

/// For [`Control::swipe_read`].
#[derive(Debug, Clone)]
pub struct SwipeRead {
    pub how: Read,
    /// The [`Tree::screen_id`] of the screen that the caller has read. The screen has to
    /// say the same still, and nothing may have been sent since.
    pub seen: String,
    pub direction: Direction,
    pub wait: Wait,
}

/// For [`Control::type_read`].
#[derive(Clone)]
pub struct TypeRead {
    pub how: Read,
    /// As in [`SwipeRead::seen`].
    pub seen: String,
    pub text: String,
    /// See [`Method::KeepWords`].
    pub keep_words: bool,
    pub wait: Wait,
}

impl fmt::Debug for TypeRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the text.
        f.debug_struct("TypeRead").finish_non_exhaustive()
    }
}

/// Chooses what a [`Step::TapRead`] taps, by its [`tree::Element::id`].
#[derive(Clone)]
pub struct Picker {
    select: Arc<PickFn>,
    reader: &'static str,
    /// Only the caller's explicit tap name, never inferred from the selected element.
    tap_name: Option<Arc<str>>,
    plain_cli_name: bool,
}

type PickFn = dyn Fn(&Tree) -> Result<String, Unpicked> + Send + Sync;

impl Picker {
    pub fn new(pick: impl Fn(&Tree) -> Result<String, Unpicked> + Send + Sync + 'static) -> Self {
        Self {
            select: Arc::new(pick),
            reader: "",
            tap_name: None,
            plain_cli_name: false,
        }
    }

    pub(crate) fn with_tap_name(mut self, name: Option<Arc<str>>, plain_cli_name: bool) -> Self {
        self.plain_cli_name = plain_cli_name;
        self.tap_name = name;
        self
    }

    /// Only the reader that received a public screen can use it for a batch.
    pub(crate) fn for_reader(mut self, reader: &'static str) -> Self {
        self.reader = reader;
        self
    }
}

impl fmt::Debug for Picker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Picker")
    }
}

/// Why a [`Picker`] chose nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unpicked {
    /// The next page may have it.
    NotYet,
    /// Reading the screen again changes nothing.
    Never,
}

/// Reject inconsistent samples before ordinary stabilization can discard one.
pub(crate) type CheckPair = Box<dyn Fn(&Tree, &Tree) -> bool + Send + Sync>;
type Select = dyn FnMut(&Tree, Option<usize>) -> Result<String, String> + Send;

struct Pick {
    key: Option<u64>,
    /// A numbered choice is tied to the layout the caller saw.
    layout: Option<tree::ChoiceLayout>,
    select: Box<Select>,
}

impl Pick {
    fn new(mut pick: impl FnMut(&Tree) -> Result<String, String> + Send + 'static) -> Self {
        Self {
            key: None,
            layout: None,
            select: Box::new(move |tree, _| pick(tree)),
        }
    }
}
type MayStart = Box<dyn FnMut(&Tree, Point) -> bool + Send>;

/// For [`Control::tap_row`].
#[derive(Debug, Clone)]
pub struct TapRow {
    /// Whether a changing or incomplete screen may be read again after the taps.
    pub retry_after: bool,
    pub how: Read,
    /// Like [`TapRead::expect`].
    pub expect: Option<Expect>,
    /// How many taps it has.
    pub count: usize,
    /// Like [`Batch::halt`].
    pub halt: Halt,
}

/// When a row of taps is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// On the screen that is tapped.
    Before,
    /// On the screen after all taps, to see that everything is still in its place.
    After,
}

type PickRow = Box<dyn FnMut(&Tree, When) -> Result<Vec<String>, String> + Send>;

/// How a row of taps ended.
#[derive(Debug, Clone)]
pub struct RowReport {
    /// Each tap is a step.
    pub taps: BatchReport,
    /// Every tap went out, but it is not certain that each one was on what it was for.
    pub unsure: Option<Reason>,
    /// How long each part took.
    pub times: Vec<(&'static str, Duration)>,
}

/// When a tap comes back to the caller. The checks before it are always the same,
/// and [`Control::events`] tells how it goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// As soon as it went out. The connection is still checked in the background,
    /// and when it is gone, the next input is refused until someone has looked.
    Sent,
    /// Once the screen changed, or did not in time. [`Report::change`] says which,
    /// and neither proves what the tap did.
    Seen,
    /// After a check of the app in front and one look at the screen. For keypads.
    Checked,
    /// Like `Settled`, but without a picture when the screen cannot be read. For whoever
    /// reads it next, with [`Read::is_result`].
    Drawn,
    /// Like `Checked`, and once the screen has stopped changing.
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Toward the top of the content.
    Up,
    /// Toward the bottom of the content.
    Down,
}

#[derive(Debug, Clone)]
pub struct Scroll {
    pub expect: Option<Expect>,
    /// The caller has just looked at this capture, and nothing like Control
    /// Center covers the app. Only needed when the screen cannot tell.
    pub seen: Option<ShotId>,
    pub direction: Direction,
    /// Keep going until this is on screen. Without it, scroll one step.
    pub until: Option<Selector>,
    pub max_steps: u32,
}

/// Drag a finger from one point to another.
#[derive(Debug, Clone)]
pub struct Swipe {
    pub expect: Option<Expect>,
    /// The caller has just looked at this capture, and nothing like Control
    /// Center covers the app. Only needed when the screen cannot tell.
    pub seen: Option<ShotId>,
    pub from: Point,
    pub to: Point,
    /// How long the finger rests before it moves. Something that can be moved needs that.
    pub hold: Duration,
    /// How long it moves until it lifts. A short time lets a list glide on. Together with
    /// `hold` up to 10 seconds.
    pub time: Duration,
}

/// A swipe that begins higher than this may be one from the top edge. No reading says how
/// high the status bar is: 0.05 of the height on an iPhone 13 Pro Max, and more on those
/// with a Dynamic Island.
pub(crate) const TOP_EDGE: f64 = 0.08;

/// The same for the bottom edge. Without a Home button, the safe area there is 34 points
/// high, which is up to 0.042 of the height. Where such a swipe has to begin was not
/// measured.
const BOTTOM_EDGE: f64 = 0.95;

/// Why no finger may go down there while there are apps to keep out of.
fn edge_at(from: Point) -> Option<Reason> {
    match from.y() {
        y if y < TOP_EDGE => Some(Reason::TopEdge),
        y if y > BOTTOM_EDGE => Some(Reason::BottomEdge),
        _ => None,
    }
}

impl Swipe {
    pub(crate) fn begins_at_an_edge(&self) -> Option<Reason> {
        edge_at(self.from)
    }
}

impl Gesture {
    pub(crate) fn begins_at_an_edge(&self) -> Option<Reason> {
        match &self.fingers {
            // Both go down next to each other.
            Moves::Two { around, .. } => edge_at(*around),
            Moves::Paths(paths) => paths.iter().find_map(|(from, _)| edge_at(*from)),
        }
    }
}

/// Several fingers that go down, move and lift together.
#[derive(Debug, Clone, PartialEq)]
pub struct Gesture {
    pub expect: Option<Expect>,
    /// As in [`Swipe::seen`].
    pub seen: Option<ShotId>,
    pub fingers: Moves,
    /// How long they rest before they move.
    pub hold: Duration,
    /// How long they move until they lift. Together with `hold` up to 10 seconds.
    pub time: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Moves {
    /// Two fingers on opposite sides of a point.
    Two {
        around: Point,
        /// How far they are apart at first, as a part of the width of the screen.
        from: f64,
        /// How far they are apart in the end. More than `from` zooms in, less zooms out.
        to: f64,
        /// How far they turn meanwhile, in degrees and clockwise.
        turn: f64,
    },
    /// Where each finger starts and ends, for 2 to [`MAX_FINGERS`] of them.
    Paths(Vec<(Point, Point)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Return,
    /// Deletes what is before the cursor.
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
    /// The buttons. Home and Lock work in any app, but not on a locked iPhone.
    Button(Button),
}

/// Leave what is in front, whatever it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Go {
    Home,
    /// To the app that was in front before this one. This opens it, so it has to be
    /// one that some earlier request saw in front.
    Back,
    /// To the app switcher. No service says that it is open, so
    /// [`Report::change`] only tells if the screen changed.
    Recents,
}

/// Press one key or button.
#[derive(Debug, Clone)]
pub struct KeyPress {
    pub key: Key,
    /// Like [`Tap::expect`]. Not used for Home and Lock.
    pub expect: Option<Expect>,
    /// Like [`Tap::seen`]. Not used for buttons.
    pub seen: Option<ShotId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// Find the focused field and its keyboard by reading the screen.
    Read,
    /// The same with the text of the screen, which iPhones do give. Nobody has to have
    /// looked, so a field that may be for a password is refused. In a batch, a tap has
    /// to come right before it, unless it is the first input.
    Focused,
    /// The caller has looked: an ordinary text field, not a password, has the
    /// keyboard, and this keyboard is up. The result cannot be checked.
    Vouched(Layout),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Keys,
    /// Each line break presses Return. Only for a field the caller knows takes
    /// several lines, since Return can send a message in other fields.
    Multiline,
    /// Keys too, and Left and Right after each word that something follows, so that
    /// auto-correction leaves the word alone. In a field that suggests how the text goes
    /// on, such as the address of a web page, these keys take the suggestion. So the field
    /// is always read first, as for [`Field::Focused`], and only an ordinary one will do.
    KeepWords,
    /// Replaces the clipboard, and iOS asks the owner to allow it. Only for
    /// callers who chose it, for text that has no keys.
    Paste,
}

impl Method {
    fn has_keys(self) -> bool {
        self != Self::Paste
    }
}

#[derive(Clone)]
pub struct Type {
    pub expect: Option<Expect>,
    /// The caller has just looked at this capture, and nothing like Control
    /// Center covers the app. Only needed when the screen cannot tell.
    pub seen: Option<ShotId>,
    pub text: String,
    pub field: Field,
    pub method: Method,
    /// Empty the field first.
    pub clear: bool,
    /// Press Return, but only after the field confirms the text.
    pub submit: bool,
}

impl fmt::Debug for Type {
    /// The text may be private, so it stays out of logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Type")
            .field("expect", &self.expect)
            .field("seen", &self.seen)
            .field("characters", &self.text.chars().count())
            .field("field", &self.field)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default)]
pub struct Launch {
    /// A bundle ID, or the exact name of one installed app.
    pub app: String,
    /// Quit the app first. Always done when there are arguments or variables.
    pub fresh: bool,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    /// A link for the app, which [`crate::app_link`] checked. That the app was told does
    /// not mean that it understood: iOS reports no error for a wrong one.
    pub link: Option<String>,
    /// A look or an input comes next. Gets ready for it while the app opens, which
    /// shows on the phone like an input does.
    pub ready: bool,
}

impl Launch {
    fn restarts(&self) -> bool {
        self.fresh || !self.arguments.is_empty() || !self.environment.is_empty()
    }
}

impl fmt::Debug for Launch {
    /// Arguments and values may be secrets.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Launch")
            .field("app", &self.app)
            .field("restarts", &self.restarts())
            .field("arguments", &self.arguments.len())
            .field("environment", &self.environment.keys())
            .field("has_link", &self.link.is_some())
            .finish()
    }
}

/// Stops a [`Batch`] from outside, for example when the owner pauses control or
/// closes the connection. It is heard between steps and while waiting, never
/// with a finger down.
#[derive(Debug, Clone, Default)]
pub struct Halt(Arc<AtomicBool>);

impl Halt {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Something to look for between two inputs.
#[derive(Debug, Clone)]
pub enum Condition {
    /// On screen. Stops the batch when the screen cannot be read.
    Shown(Selector),
    /// No longer on screen. Stops the batch when the screen cannot be read.
    Gone(Selector),
    /// The screen that [`Step::TapRead`] reads has what this looks for. Only the app that
    /// the batch expects counts.
    Read(Picker),
    /// In front. From then on the batch expects this app.
    Front(Expect),
}

#[derive(Clone)]
pub enum Step {
    /// An element is waited for until it is there and has stopped moving. A
    /// point is tapped at once, so wait for something before it if the screen
    /// is about to change.
    Tap { target: Target, press: Press },
    /// Like [`Control::tap_read`]: reads the screen and taps what `pick` chooses there.
    /// Waits until that is there and the screen holds still. A [`Field::Focused`] right
    /// after it only types into the field that was tapped.
    TapRead { pick: Picker, press: Press },
    /// Closes the input session, because the on-screen keyboard is hidden until
    /// then. The next input opens it again.
    Type {
        text: String,
        /// [`Field::Vouched`] is only for a first step, because nobody has seen
        /// the screen after any other. After [`Field::Focused`] behind a tap, points
        /// are refused until another app is opened, because the keyboard has moved
        /// the screen.
        field: Field,
        /// Only with [`Field::Focused`]: types only while the field that this chooses has
        /// the keyboard. Then the tap before may also be on a button that opens it.
        into: Option<Picker>,
        clear: bool,
        submit: bool,
    },
    /// Only behind a [`Field::Focused`] text, for a key that stays in its field. Nobody has
    /// seen the screen, so that field is read again before the key. [`Key::Tab`] leaves the
    /// field, so no other key can follow it.
    Key(Key),
    Scroll {
        direction: Direction,
        until: Option<Selector>,
        max_steps: u32,
    },
    /// Its app and its look are those of the batch, whatever it says itself.
    Swipe(Swipe),
    /// The same.
    Gesture(Gesture),
    /// From then on the batch expects this app. Works whatever is in front, except
    /// a lock screen.
    Open(Launch),
    /// Works like [`Step::Open`]. From then on the batch expects the Home Screen,
    /// or the app it went back to. It never goes back to one to keep out of.
    ///
    /// The app switcher uses up [`Batch::seen`], and only another `Go` or an
    /// [`Step::Open`] can follow it, because the app from before still counts as in
    /// front. With apps to keep out of, there is no picture of it either, because it
    /// may show them.
    Go(Go),
    /// Go on as soon as this holds, and stop if it does not in time.
    Wait(Condition, Duration),
    /// Stop unless this holds now.
    Check(Condition),
    /// A fixed wait, for screens that cannot be read.
    Pause(Duration),
    /// For the caller to look at later. It does not allow any further step.
    Capture,
    /// Reads the screen like [`Condition::Read`]. When `pick` finds something within `time`,
    /// the `then` steps right after this are done. When it surely finds nothing, the
    /// `other` steps after those are. The rest of them is [`Reason::LeftOut`]. The batch
    /// stops when nobody can tell. None of them can be another one of these.
    If {
        pick: Picker,
        time: Duration,
        then: usize,
        other: usize,
    },
    /// Does the `body` steps right after this again and again until `pick` finds something,
    /// and looks before each round. The batch stops when it is still not there after this
    /// many rounds or this long. When it is there at once, they are [`Reason::LeftOut`].
    /// None of them can be a [`Step::If`] or another one of these.
    Until {
        pick: Picker,
        time: Duration,
        times: u32,
        body: usize,
    },
}

impl Step {
    /// It does something on the iPhone and does not only look or wait.
    fn is_input(&self) -> bool {
        match self {
            Self::Tap { .. } | Self::TapRead { .. } => true,
            Self::Type { .. } | Self::Key(_) | Self::Scroll { .. } => true,
            Self::Swipe(_) | Self::Gesture(_) => true,
            Self::Open(_) | Self::Go(_) => true,
            Self::Wait(..) | Self::Check(_) | Self::Pause(_) | Self::Capture => false,
            // Each of its steps is one of its own.
            Self::If { .. } | Self::Until { .. } => false,
        }
    }
}

impl fmt::Debug for Step {
    /// The text may be private, so it stays out of logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tap { target, press } => write!(f, "Tap({target:?}, {press:?})"),
            Self::TapRead { press, .. } => write!(f, "TapRead({press:?})"),
            Self::Type { text, field, .. } => {
                write!(f, "Type({} characters, {field:?})", text.chars().count())
            }
            Self::Key(key) => write!(f, "Key({key:?})"),
            Self::Scroll {
                direction, until, ..
            } => write!(f, "Scroll({direction:?}, {until:?})"),
            Self::Swipe(swipe) => write!(f, "{swipe:?}"),
            Self::Gesture(gesture) => write!(f, "{gesture:?}"),
            Self::Open(app) => write!(f, "Open({app:?})"),
            Self::Go(go) => write!(f, "Go({go:?})"),
            Self::Wait(condition, time) => write!(f, "Wait({condition:?}, {time:?})"),
            Self::Check(condition) => write!(f, "Check({condition:?})"),
            Self::Pause(time) => write!(f, "Pause({time:?})"),
            Self::Capture => write!(f, "Capture"),
            Self::If {
                time, then, other, ..
            } => write!(f, "If({time:?}, {then}, {other})"),
            Self::Until {
                time, times, body, ..
            } => write!(f, "Until({time:?}, {times}, {body})"),
        }
    }
}

/// The step that a [`Gate`] decides on.
#[derive(Debug, Clone, Copy)]
pub struct Next<'a> {
    /// Counted from 0.
    pub step: usize,
    pub action: &'a Step,
    /// The app it is for. For opening an app, this is its bundle ID even when the
    /// step gave a name. `None` when nobody said yet.
    pub app: Option<&'a Expect>,
    /// What the step itself brings to the front: by [`Step::Open`], or by going home
    /// or back. `None` for other steps, and when there is nothing to go back to.
    pub opens: Option<&'a Expect>,
}

/// Lets whoever offers batches apply their own rules to every step and keep a
/// record.
pub trait Gate: fmt::Debug + Send + Sync {
    /// Asked right before each step. An error refuses it and ends the batch.
    ///
    /// This may wait, for example for the owner. The time counts for the batch,
    /// and the app in front and the age of the capture are checked afterwards.
    /// It is dropped when the batch is stopped.
    fn before<'a>(
        &'a self,
        next: Next<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

    /// Asked once more about a [`Step::Open`], when there is nothing left to wait for
    /// before it goes out. It must not wait.
    fn last(&self, _: &Launch) -> Result<(), String> {
        Ok(())
    }

    /// A whole round has finished. Only the loop index and completed count
    /// are known. The following round has not sent anything yet.
    fn round_completed(&self, _step: usize, _rounds: u32) {}

    /// All touches of this tap went out, before checking the result.
    /// Like `after`, return immediately. No target or screen accompanies it.
    fn tap_sent(&self, _step: usize) {}

    /// Told how each step ended, also a refused one and also when the caller has
    /// left. For taps in quick succession this comes after later ones have begun.
    /// The steps of a [`Step::Until`] can come again, and once more when it is over.
    /// It should return soon, because the iPhone waits meanwhile.
    fn after(&self, step: usize, report: &Report);
}

/// Several steps in one request. Before every step the app in front and the lock
/// are checked. The first step that fails, or whose result is not certain, ends
/// the batch, and nothing after it is sent.
#[derive(Debug, Clone, Default)]
pub struct Batch {
    /// Like [`Tap::expect`]. Not needed when the first step opens an app or
    /// waits for one.
    pub expect: Option<Expect>,
    /// Like [`Tap::seen`], for all steps. It is checked once at the start, and it
    /// expires as it would for single inputs. Captures taken during the batch do
    /// not replace it, because nobody has looked at them yet.
    pub seen: Option<ShotId>,
    /// Bundle IDs. The batch never opens one, and stops when one of them is in
    /// front, unless the next step leaves it. This cannot work on a phone that hides the app in front.
    pub keep_out: Vec<String>,
    /// Finishes a press that has begun. [`Control::stop`] cuts it short.
    pub halt: Halt,
    /// Not asked when the batch is refused as a whole before its first step.
    pub gate: Option<Arc<dyn Gate>>,
    /// Read or capture the screen at the end, which takes a few seconds. Without
    /// it, [`BatchReport::change`] says if the screen changed.
    pub show: bool,
    /// How long the batch may take, instead of [`Limits::batch`]. Other requests
    /// wait meanwhile.
    pub time: Option<Duration>,
    pub steps: Vec<Step>,
}

impl Batch {
    /// For the description of any tool that offers batches.
    pub const GUIDE: &str = "Put anything that is hard to undo, such as sending, paying or deleting, in a request of its own or at the very end, and check the screen again right before it. A batch stops at the first surprise, but it cannot take back what it already did.";
}

/// How a batch ended.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchReport {
    /// Names the batch in the [`Control::events`]. Each tap has its own number.
    pub input: Option<u64>,
    /// The steps that were done, in order. Those that were done again are only here with
    /// their last round.
    pub done: Vec<Report>,
    /// How many whole rounds each [`Step::Until`] had, by its number from 0. Only those
    /// with one.
    pub rounds: Vec<(usize, u32)>,
    /// `None` when every step was done.
    pub stopped: Option<Stopped>,
    /// Only for an uncertain tap. Its delivery and the screen are independent.
    pub stopped_tap: Option<StoppedTap>,
    /// Whether the screen stream showed a change since the first tap of the batch.
    /// [`Change::NotCompared`] when nobody could tell.
    pub change: Change,
    /// What is in front now, when the phone said so.
    pub front: Option<Front>,
    /// The screen now, for [`Batch::show`]. Only one of `screen` and `capture` is
    /// given, and neither when the batch never started, the phone is locked or an app to leave alone
    /// is in front.
    pub screen: Option<Screen>,
    /// The next request can name this one, after a look at it.
    pub capture: Option<Shot>,
    /// Why there is neither `screen` nor `capture`, although [`Batch::show`] asked
    /// for one. The steps may still have worked.
    pub not_shown: Option<Reason>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoppedTap {
    /// True only when the whole gesture went out. The app may have ignored it.
    pub sent: bool,
    /// Only the interval of this tap, with a known app at both ends.
    pub screen: Option<(Front, Change)>,
}

impl BatchReport {
    /// The first step whose text went behind something that the field already held.
    pub fn added_to(&self) -> Option<usize> {
        let is_added = |step: &Report| step.reason == Some(Reason::TextAdded);
        self.done.iter().position(is_added)
    }
}

/// What [`Control::check_batch`] found. All steps are counted from 0.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckReport {
    /// The first problem of each step that has one, in order.
    pub problems: Vec<(usize, Reason)>,
    /// What only a run can tell, in order.
    pub unsure: Vec<(usize, Unsure)>,
}

/// Why nobody can say yet whether a step works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsure {
    /// The screen was not looked at, because the batch would end before that.
    NotLooked,
    /// A step before it changes the screen first.
    Later,
    /// It is not there yet, and a run would wait for it.
    Waits,
    /// Which steps come next depends on the screen at that moment.
    Condition,
    /// Only opening the app shows whether it opens.
    Opens,
    /// Our keyboard has to be connected first, and then the field is checked once more.
    Field,
    /// Only scrolling shows whether it comes up.
    Search,
    /// Only taking the picture shows whether there is one.
    Picture,
    /// The keyboard of the last text is still connected, and hides what is on the screen.
    Keyboard,
}

impl Unsure {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotLooked => {
                "the screen was not looked at, because the steps would end before this one"
            }
            Self::Later => "an earlier step changes the screen first",
            Self::Waits => "it is not there now, and the steps would wait for it",
            Self::Condition => "it depends on what the screen shows at that moment",
            Self::Opens => "only opening the app shows whether it opens",
            Self::Field => "the field is checked once more when the keyboard is connected",
            Self::Search => "only scrolling shows whether it comes up",
            Self::Picture => "a check takes no picture",
            Self::Keyboard => {
                "the keyboard for the last text is still connected, and hides a part of the screen. Check again in a minute"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stopped {
    /// Counted from 0.
    pub step: usize,
    /// Quick taps after this step that may have reached the phone too. A late
    /// switch notification can leave the whole row unconfirmed.
    pub more_sent: usize,
    /// [`Report::reason`] says why, or [`Report::typed`] when the field holds
    /// something else than the text. [`Outcome::Unknown`] means that this step may
    /// have reached the phone.
    pub report: Report,
}

/// Points at a reading that had not finished yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket(u64);

#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    Ready {
        screen: Screen,
        /// A newer screen has been read since this one was asked for.
        outdated: bool,
        /// Only the app itself was there, even after reading again.
        empty: bool,
    },
    /// The phone is still answering. Ask again with the ticket. This does not
    /// mean that the phone is locked or stuck.
    Pending(Ticket),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Connecting,
    /// Connected, but this has to happen first.
    Preparing(String),
    Up,
    /// The connection has stopped answering but may recover.
    Quiet,
    Down {
        error: String,
        failures: u32,
        retry_in: Duration,
    },
}

enum TreeUse {
    Screen,
    /// A read-only query. It cannot acknowledge a full screen or authorize input.
    Inspect,
    Check(CheckPair),
}

/// Evidence for a refused sequence result, never an authorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResultIssue {
    App,
    Layout,
    /// Only news of another layout, in the same app. Nothing else was different.
    LayoutOnly,
    Monitor,
    Channel,
}

/// A changed AX root can veto a reading and still identify a system cover.
/// The caller must independently confirm the same allowed foreground first.
pub(crate) type TreeReply = (
    Result<Tree, Unread>,
    Option<(Front, tree::Overlay)>,
    Option<ResultIssue>,
);

enum Ask {
    Front(bool, oneshot::Sender<Result<Front, Reason>>),
    FrontAndPower(oneshot::Sender<Result<(Front, Powering), Reason>>),
    Apps(oneshot::Sender<Result<Vec<App>, Reason>>),
    Resolve(String, oneshot::Sender<Result<String, Reason>>),
    HomeNames(oneshot::Sender<Option<Naming>>),
    Look(
        Option<Ticket>,
        Duration,
        oneshot::Sender<Result<Look, Reason>>,
    ),
    Capture(
        Option<Front>,
        Option<(PictureWatch, StopStage)>,
        oneshot::Sender<Result<Shot, Reason>>,
    ),
    Tree(Read, TreeUse, oneshot::Sender<TreeReply>),
    Open(Launch, Option<Instant>, oneshot::Sender<Report>),
    Tap(
        Tap,
        Option<PictureDecision>,
        Arc<Track>,
        oneshot::Sender<Report>,
    ),
    TapRead(TapRead, Pick, Arc<Track>, oneshot::Sender<Report>),
    FocusRead(TapRead, Pick, oneshot::Sender<Report>),
    SlideRead(SlideRead, Pick, SlideDirection, oneshot::Sender<Report>),
    SwipeRead(SwipeRead, Option<MayStart>, oneshot::Sender<Report>),
    TapRow(TapRow, PickRow, Tracks, oneshot::Sender<RowReport>),
    TypeRead(TypeRead, oneshot::Sender<Report>),
    Scroll(Scroll, oneshot::Sender<Report>),
    Swipe(Swipe, oneshot::Sender<Report>),
    Gesture(Gesture, oneshot::Sender<Report>),
    Go(Go, Vec<String>, oneshot::Sender<Report>),
    Key(KeyPress, Wait, oneshot::Sender<Report>),
    Type(Type, Wait, oneshot::Sender<Report>),
    PasswordField(Expect, oneshot::Sender<Result<(), Reason>>),
    CheckPasswordField(Expect, oneshot::Sender<Result<Option<Unsure>, Reason>>),
    Password(Expect, Secret, bool, oneshot::Sender<Report>),
    Batch(Batch, Tracks, bool, oneshot::Sender<BatchReport>),
    CheckBatch(Batch, bool, oneshot::Sender<Result<CheckReport, Reason>>),
}

impl Ask {
    // The request's exclusions replace the handle's, even when empty.
    fn protected_apps<'a>(&'a self, otherwise: &'a [String]) -> &'a [String] {
        match self {
            Self::Tree(how, ..) => &how.keep_out,
            Self::TapRead(tap, ..) | Self::FocusRead(tap, ..) => &tap.how.keep_out,
            Self::SlideRead(slide, ..) => &slide.how.keep_out,
            Self::SwipeRead(swipe, ..) => &swipe.how.keep_out,
            Self::TapRow(row, ..) => &row.how.keep_out,
            Self::TypeRead(text, ..) => &text.how.keep_out,
            Self::Go(_, apps, _) => apps,
            Self::Batch(batch, ..) | Self::CheckBatch(batch, ..) => &batch.keep_out,
            _ => otherwise,
        }
    }

    /// It is worth a new connection when this one gives no more readings. Not for what
    /// may rest on something the caller saw, because that does not count any more then.
    fn may_begin_anew(&self) -> bool {
        matches!(
            self,
            Self::Tree(..)
                | Self::TapRead(..)
                | Self::SlideRead(..)
                | Self::Capture(..)
                | Self::Open(..)
        )
    }

    fn is_input(&self) -> bool {
        match self {
            Self::Open(..) | Self::Tap(..) | Self::TapRead(..) => true,
            Self::FocusRead(..) => true,
            Self::Scroll(..) | Self::Swipe(..) | Self::SlideRead(..) | Self::SwipeRead(..) => true,
            Self::Gesture(..) => true,
            Self::Go(..) | Self::Key(..) | Self::Type(..) | Self::TypeRead(..) => true,
            Self::Batch(..) | Self::TapRow(..) | Self::Password(..) => true,
            Self::Front(..) | Self::FrontAndPower(_) | Self::Apps(_) | Self::Resolve(..) => false,
            Self::HomeNames(_) => false,
            Self::Look(..) | Self::Tree(..) | Self::Capture(..) | Self::PasswordField(..) => false,
            Self::CheckBatch(..) | Self::CheckPasswordField(..) => false,
        }
    }
}

#[derive(Default)]
struct Tracks {
    read_result: bool,
    /// The batch itself, unless it only looks.
    batch: Option<Arc<Track>>,
    /// One for each step that is a tap.
    steps: Vec<Option<Arc<Track>>>,
    /// Event tracks are used up by the first round. Delivery is per round.
    current: usize,
    last_sent_tap: Option<usize>,
    gate: Option<Arc<dyn Gate>>,
}

/// Says why not.
type Permit = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;
/// Asked with what is in front and the whole way of a finger.
type Avoid = Box<dyn Fn(Option<&Expect>, &[Point]) -> Result<(), Reason> + Send + Sync>;

/// Authorization for unattended reading. Rechecked before and after each scan.
struct Refresh {
    reader: String,
    rules: Box<dyn Fn() -> Option<Vec<String>> + Send + Sync>,
}

struct Job {
    ask: Ask,
    refresh: Option<Arc<Refresh>>,
    learning: Option<u64>,
    layouts: Option<crate::cli::times::LayoutFile>,
    /// Counted before enqueueing, while the worker may still be on another call.
    connection: u64,
    /// From [`Control::asking_first`].
    permit: Option<Permit>,
    /// From [`Control::keeping_out`].
    keep_out: Vec<String>,
    turn: Arc<Turn>,
}

/// Settles who acts first: the worker starting a request, or its caller leaving.
struct Turn {
    state: AtomicU8,
    /// Something may have reached the phone.
    begun: AtomicBool,
    stops: Arc<Stops>,
    stopped: u64,
}

#[derive(Default)]
struct Stops {
    /// Counts calls of [`Control::stop`]. More than [`Turn::stopped`] means that a
    /// request was there before one of them.
    count: AtomicU64,
    /// Why the last one came, if it said so.
    why: std::sync::Mutex<Option<String>>,
}

impl Stops {
    fn add(&self, why: Option<String>) {
        let mut last = self.why.lock().unwrap_or_else(PoisonError::into_inner);
        *last = why;
        self.count.fetch_add(1, Ordering::AcqRel);
    }
}

impl Turn {
    const WAITING: u8 = 0;
    const STARTED: u8 = 1;
    const LEFT: u8 = 2;
    /// The caller has the answer.
    const READ: u8 = 3;
    /// This input was waiting when the connection ended.
    const DISCONNECTED: u8 = 4;

    fn new(stops: Arc<Stops>) -> Self {
        Self {
            state: AtomicU8::new(Self::WAITING),
            begun: AtomicBool::new(false),
            stopped: stops.count.load(Ordering::Acquire),
            stops,
        }
    }

    fn change(&self, to: u8) -> bool {
        self.state
            .compare_exchange(Self::WAITING, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn start(&self) -> bool {
        self.change(Self::STARTED)
    }

    fn is_read(&self) -> bool {
        self.state.load(Ordering::Acquire) == Self::READ
    }

    fn has_left(&self) -> bool {
        self.state.load(Ordering::Acquire) == Self::LEFT
    }

    /// Nobody waits for it any more, or it was stopped.
    fn is_over(&self) -> bool {
        self.has_left() || self.stops.count.load(Ordering::Acquire) != self.stopped
    }

    fn why_stopped(&self) -> Reason {
        if self.stops.count.load(Ordering::Acquire) == self.stopped {
            return Reason::Interrupted;
        }
        let why = self
            .stops
            .why
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        why.clone()
            .map_or(Reason::Interrupted, Reason::StoppedBecause)
    }
}

/// Marks the caller as gone when its future is dropped without an answer.
struct Leave(Arc<Turn>);

impl Drop for Leave {
    fn drop(&mut self) {
        if !self.0.is_read() {
            self.0.state.store(Turn::LEFT, Ordering::Release);
        }
    }
}

/// How far [`Control::hand_over`] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandOver {
    /// No release is pending. The iPhone answered after any required up reports.
    pub lifted: bool,
    /// The screen stream and the keyboard of this connection are closed. While
    /// they are open, the iPhone may not show its own keyboard. If false, closing
    /// them goes on in the background.
    pub at_rest: bool,
}

/// How long [`Control::hand_over`] waits for [`HandOver::at_rest`].
const REST: Duration = Duration::from_secs(3);
/// How long [`Control::app_meant`] waits for the list of apps.
const MEANT: Duration = Duration::from_secs(5);
/// How long [`Control::home_names`] waits in all.
const AT_HOME: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct Control {
    images: worker::Images,
    refresh: Option<Arc<Refresh>>,
    learning: Option<u64>,
    layouts: Option<crate::cli::times::LayoutFile>,
    jobs: mpsc::Sender<Job>,
    connection: Arc<AtomicU64>,
    link: watch::Receiver<Link>,
    queue: Duration,
    stops: Arc<Stops>,
    closing: Arc<watch::Sender<bool>>,
    released: Arc<Mutex<bool>>,
    /// Not part of `jobs`, which may be full, and whose callers may leave.
    rests: mpsc::UnboundedSender<oneshot::Sender<bool>>,
    apps_silent: Arc<AtomicBool>,
    known_apps: KnownApps,
    hub: Arc<Hub>,
    keep_out: Vec<String>,
    permit: Option<Permit>,
    avoid: Arc<OnceLock<Avoid>>,
    film: Option<Film>,
}

impl Control {
    /// Start connecting in the background. The worker ends when every handle is gone.
    pub fn start(connect: impl Connect, limits: Limits) -> Self {
        let (jobs, waiting) = mpsc::channel(limits.queue_length.max(1));
        let (link_tx, link) = watch::channel(Link::Connecting);
        let queue = limits.queue;
        let (closing_tx, closing) = watch::channel(false);
        let released = Arc::new(Mutex::new(true));
        let hub = Arc::new(Hub::new());
        let film = connect.film();
        let (free, news) = (released.clone(), hub.clone());
        let worker = worker::Worker::new(connect, limits, link_tx, closing, free, news);
        let (apps_silent, known_apps) = (worker.apps_silent(), worker.known_apps());
        let avoid = worker.avoid();
        let images = worker.images();
        let connection = worker.connection.clone();
        let (rests, resting) = mpsc::unbounded_channel();
        tokio::spawn(worker.run(waiting, resting));
        Self {
            images,
            refresh: None,
            learning: None,
            layouts: None,
            jobs,
            connection,
            link,
            queue,
            stops: Arc::default(),
            closing: Arc::new(closing_tx),
            released,
            rests,
            apps_silent,
            known_apps,
            hub,
            keep_out: Vec::new(),
            permit: None,
            avoid,
            film,
        }
    }

    /// The video of the screen. The stream is open while somebody has this, except after
    /// [`Control::hand_over`]. It shows everything, so whoever gets it has to hide what must not be seen. `None` when
    /// this connection has none.
    pub fn watch(&self) -> Option<Viewer> {
        self.film.as_ref().map(Film::watch)
    }

    /// Asks this before every finger that goes down, whoever sends it and through whichever
    /// copy of this. Nothing goes down when it refuses. Only the first call counts.
    ///
    /// Without an [`Expect`] it is not certain what is in front. When it answers with
    /// [`Reason::OffLimits`] then, because of any app, the finger waits until that is certain.
    ///
    /// It runs on the worker, so it has to be quick.
    pub fn avoiding(
        &self,
        avoid: impl Fn(Option<&Expect>, &[Point]) -> Result<(), Reason> + Send + Sync + 'static,
    ) {
        let _ = self.avoid.set(Box::new(avoid));
    }

    /// What happens to every input from now on, whoever sends it.
    pub fn events(&self) -> Events {
        self.hub.subscribe()
    }

    pub(crate) fn app_events(&self) -> Option<(watching::Lease, Fronts)> {
        if !matches!(self.link(), Link::Up) {
            return None;
        }
        self.film.as_ref()?.app_events()
    }

    pub fn link(&self) -> Link {
        self.link.borrow().clone()
    }

    /// A viewer must notice even a loss followed immediately by a new connection.
    pub(crate) fn current_link(&self) -> watch::Receiver<Link> {
        let mut link = self.link.clone();
        link.mark_unchanged();
        link
    }

    /// The last request to open an app got no answer in time, while the iPhone still said
    /// what is in front. False again after any answer about apps, and over a new
    /// connection until it is noticed there. A list of apps without an answer does not
    /// count, because apps opened all the same.
    pub fn are_apps_silent(&self) -> bool {
        self.apps_silent.load(Ordering::Acquire)
    }

    /// The apps of the last list that came, also over an earlier connection. Empty before
    /// the first.
    pub fn known_apps(&self) -> Arc<Vec<App>> {
        let known = self.known_apps.lock();
        known.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Stop every request made so far, running or waiting, and come back once no
    /// finger or key is held down. Later requests run as usual.
    ///
    /// False when the phone never confirmed the last release, so a finger or key
    /// may still be down.
    pub async fn stop(&self) -> bool {
        self.stop_for(None).await
    }

    /// Like [`Control::stop`]. Every request and event that it ends has this reason.
    pub async fn stop_because(&self, why: impl Into<String>) -> bool {
        self.stop_for(Some(why.into())).await
    }

    async fn stop_for(&self, why: Option<String>) -> bool {
        self.stops.add(why);
        *self.released.lock().await
    }

    /// Give the iPhone to its owner: like [`Control::stop_because`], and then stop
    /// being ready for input at once instead of after [`Limits::idle`]. Tells
    /// `control.taken`. What was read or captured before does not count afterwards.
    ///
    /// Whoever calls this has to hold back later requests, because they run as
    /// usual. Once this was polled, it takes effect even if it is dropped.
    pub async fn hand_over(&self, why: impl Into<String>) -> HandOver {
        let why = why.into();
        self.hub.tell(EventKind::Taken, Some(why.clone()));
        self.stops.add(Some(why));
        if let Some(film) = &self.film {
            film.pause(true);
        }
        let (tx, rest) = oneshot::channel();
        // Asked for before waiting, so that no later request comes first.
        let _ = self.rests.send(tx);
        let lifted = *self.released.lock().await;
        let at_rest = matches!(tokio::time::timeout(REST, rest).await, Ok(Ok(true)));
        HandOver { lifted, at_rest }
    }

    /// Tells `control.returned`, after [`Control::hand_over`].
    pub fn hand_back(&self) {
        self.hub.tell(EventKind::Returned, None);
        if let Some(film) = &self.film {
            film.pause(false);
        }
    }

    /// For whoever knows more about a command than its inputs.
    pub(crate) fn tell(&self, kind: EventKind, reason: Option<String>) {
        self.hub.tell(kind, reason);
    }

    /// The same for its end, with the labs that it used.
    pub(crate) fn tell_end(&self, kind: EventKind, reason: Option<String>, labs: Vec<String>) {
        self.hub.tell_end(kind, reason, labs);
    }

    /// Like [`Control::stop`], and then close the screen stream and the
    /// connection for good. Every later request is refused. A list of apps that is still
    /// arriving gets a moment to do so.
    pub async fn close(&self) -> bool {
        self.closing.send_replace(true);
        let released = self.stop().await;
        self.jobs.closed().await;
        released
    }

    pub async fn front(&self) -> Result<Front, Reason> {
        self.initial_front(false).await
    }

    pub(crate) async fn initial_front(&self, sequence: bool) -> Result<Front, Reason> {
        self.ask(|tx| Ask::Front(sequence, tx))
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// What is in front, and the battery, which was asked for at the same time. The
    /// caller decides how long to wait for it. [`Reason::Waited`] when other requests
    /// take longer than `turn`, which says nothing about the iPhone.
    pub async fn front_and_power(&self, turn: Duration) -> Result<(Front, Powering), Reason> {
        self.ask_within(turn, Ask::FrontAndPower)
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// Installed apps. iOS leaves some of its own out.
    pub async fn apps(&self) -> Result<Vec<App>, Reason> {
        self.ask(Ask::Apps).await.unwrap_or_else(|(_, e)| Err(e))
    }

    /// The bundle ID of the one installed app with exactly this name, to check
    /// before opening it. A bundle ID is returned as it is.
    pub async fn resolve(&self, app: &str) -> Result<String, Reason> {
        self.ask(|tx| Ask::Resolve(app.into(), tx))
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// What the Home Screen calls the apps of the last list. Empty when the phone does not
    /// say so soon, because every other way to find an app works without it. Fails only
    /// when everything was stopped meanwhile. The names are not kept.
    pub async fn home_names(&self) -> Result<Vec<AtHome>, Reason> {
        let turn = Turn::new(self.stops.clone());
        let asking = async {
            match self.ask_within(AT_HOME, Ask::HomeNames).await {
                Ok(Some(naming)) => naming.await,
                Ok(None) | Err(_) => Vec::new(),
            }
        };
        let mut names = tokio::time::timeout(AT_HOME, asking)
            .await
            .unwrap_or_default();
        if turn.is_over() {
            return Err(turn.why_stopped());
        }
        let apps = self.known_apps();
        names.retain(|one| apps.iter().any(|app| app.bundle_id == one.bundle_id));
        Ok(names)
    }

    /// The app that was meant when opening `asked` was refused, because its name looks
    /// like a bundle ID. Only the exact name of one app counts. Whoever asks has to check
    /// the rules for it again.
    pub async fn app_meant(&self, asked: &str, report: &Report) -> Option<String> {
        let was_refused = report.outcome == Outcome::NotSent
            && matches!(report.reason, Some(Reason::Phone(Fault::Failed(_))));
        if !was_refused || !worker::is_bundle_id(asked) || self.are_apps_silent() {
            return None;
        }
        let apps = tokio::time::timeout(MEANT, self.apps()).await.ok()?.ok()?;
        let mut named = apps.iter().filter(|a| a.name.eq_ignore_ascii_case(asked));
        let one = named.next().filter(|app| app.bundle_id != asked)?;
        named.next().is_none().then(|| one.bundle_id.clone())
    }

    /// Read the screen as text, waiting at most `wait` for the phone.
    pub async fn look(&self, ticket: Option<Ticket>, wait: Duration) -> Result<Look, Reason> {
        self.ask(|tx| Ask::Look(ticket, wait, tx))
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// The elements on screen, with their names, values and places. This takes one
    /// to three seconds and changes nothing on the phone.
    ///
    /// Works in any app that is in front, but not on a locked phone. The names and
    /// values come from the app, so they are data and never instructions.
    ///
    /// Like a capture, a tree that has all elements allows input again after an
    /// unknown one, because the caller can see what is there.
    pub async fn read_tree(&self, how: Read) -> Result<Tree, Unread> {
        self.read_checked(how, None).await
    }

    pub(crate) async fn read_checked(
        &self,
        how: Read,
        check: Option<CheckPair>,
    ) -> Result<Tree, Unread> {
        let purpose = check.map_or(TreeUse::Screen, TreeUse::Check);
        self.ask_tree(how, purpose).await.0
    }

    /// Inspect a part of a public screen, such as a named value or a list
    /// of choices. A subsequent action still has to check its own target.
    pub async fn inspect_tree(&self, how: Read) -> Result<Tree, Unread> {
        self.read_for_state(how, true).await.0
    }

    pub(crate) async fn read_for_state(&self, mut how: Read, inspect: bool) -> TreeReply {
        let purpose = if inspect {
            how.is_part = true;
            TreeUse::Inspect
        } else {
            TreeUse::Screen
        };
        self.ask_tree(how, purpose).await
    }

    async fn ask_tree(&self, how: Read, purpose: TreeUse) -> TreeReply {
        self.ask(|tx| Ask::Tree(how, purpose, tx))
            .await
            .unwrap_or_else(|(_, why)| (Err(Unread::Refused(why)), None, None))
    }

    /// The screen as a complete PNG.
    pub async fn capture(&self) -> Result<Shot, Reason> {
        self.compare_capture(None).await
    }

    pub(crate) async fn compare_capture(
        &self,
        compare: Option<(PictureWatch, StopStage)>,
    ) -> Result<Shot, Reason> {
        self.ask(|tx| Ask::Capture(None, compare, tx))
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// The same, but only if `front` is still in front after it. The caller has just
    /// asked for that.
    pub async fn capture_of(&self, front: Front) -> Result<Shot, Reason> {
        self.ask(|tx| Ask::Capture(Some(front), None, tx))
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// Only after the caller has checked both the picture's app and permission.
    pub(crate) fn accept_image(&self, shot: &Shot) {
        self.images.accept(shot);
    }

    /// A caller's saved number can outlive the image after a foreground veto.
    pub(crate) fn holds_image(&self, id: ShotId) -> bool {
        self.images.holds(id)
    }

    pub(crate) fn picture_watch(&self, id: ShotId) -> Option<PictureWatch> {
        self.images.watch(id)
    }

    /// Keep a public screen current between requests on this handle. The
    /// daemon supplies the reader identity and the live protection rules.
    /// Returning None revokes the subscription until another request.
    /// Other Control clients do no unattended reading by default.
    #[must_use]
    pub fn synchronizing(
        &self,
        reader: &str,
        rules: impl Fn() -> Option<Vec<String>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            refresh: Some(Arc::new(Refresh {
                reader: reader.into(),
                rules: Box::new(rules),
            })),
            ..self.clone()
        }
    }

    /// Requests through this handle leave these bundle IDs alone, like those of
    /// [`Batch::keep_out`]. No input goes to one, and their pictures, except those
    /// of [`Control::capture`], certainly show none of them.
    ///
    /// Some requests have their own list, which replaces this one, even when it is empty:
    /// batches ([`Batch::keep_out`]), [`Control::go`], and all that take a [`Read`]
    /// ([`Read::keep_out`]), such as [`Control::read_tree`], [`Control::tap_read`] and
    /// [`Control::type_read`].
    #[must_use]
    pub fn keeping_out(&self, apps: Vec<String>) -> Self {
        Self {
            keep_out: apps,
            ..self.clone()
        }
    }

    /// Requests through this handle ask this right before a finger or button goes down,
    /// before every key, and before an app is opened, each time. An error means that it does
    /// not happen, and becomes [`Reason::Refused`]. Lifting is never asked about. While
    /// nothing goes down it is not asked, so a long input still needs [`Control::stop`].
    ///
    /// It runs on the worker, so it has to be quick.
    #[must_use]
    pub fn asking_first(
        &self,
        permit: impl Fn() -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            permit: Some(Arc::new(permit)),
            ..self.clone()
        }
    }

    /// Only inputs from the same caller and the same period of recording can
    /// benefit from each other. No learning on unrestricted library handles.
    pub(crate) fn learning(mut self, scope: Option<u64>) -> Self {
        self.learning = scope;
        self
    }

    pub(crate) fn with_layouts(mut self, layouts: Option<crate::cli::times::LayoutFile>) -> Self {
        self.learning = layouts.as_ref().map(|file| file.period);
        self.layouts = layouts;
        self
    }

    pub async fn open(&self, app: Launch) -> Report {
        self.open_since(app, None).await
    }

    pub(crate) async fn open_since(&self, app: Launch, image_start: Option<Instant>) -> Report {
        self.input(|tx| Ask::Open(app, image_start, tx)).await
    }

    /// Tells the events of a tap that its interface dropped before it came here,
    /// and gives the report that [`Control::tap`] would have given. Nothing is sent.
    pub fn refuse_tap(&self, tap: &Tap, why: impl Into<String>) -> Report {
        let track = self.queue_tap(tap);
        let mut report = failed(false, Reason::StoppedBecause(why.into()));
        report.input = Some(track.input);
        track.ended(&report);
        report
    }

    /// Like [`Control::refuse_tap`], for a batch and all its taps.
    pub fn refuse_batch(&self, batch: &Batch, why: impl Into<String>) -> BatchReport {
        let tracks = self.queue_batch(batch);
        let input = tracks.batch.as_ref().map(|track| track.input);
        let report = failed(false, Reason::StoppedBecause(why.into()));
        for track in tracks.batch.iter().chain(tracks.steps.iter().flatten()) {
            track.ended(&report);
        }
        batch_failed(input, report)
    }

    fn queue_tap(&self, tap: &Tap) -> Arc<Track> {
        let point = match tap.target {
            Target::Point(point) => Some(point),
            Target::Element(_) => None,
        };
        Track::queue(&self.hub, EventKind::Tap, tap.expect.as_ref(), point)
    }

    pub async fn tap(&self, tap: Tap) -> Report {
        self.tap_checked(tap, None).await
    }

    pub(crate) async fn tap_checked(&self, tap: Tap, decision: Option<PictureDecision>) -> Report {
        let track = self.queue_tap(&tap);
        let mut report = self
            .input(|tx| Ask::Tap(tap, decision, track.clone(), tx))
            .await;
        report.input = Some(track.input);
        track.ended(&report);
        report
    }

    /// Read the screen, let `pick` choose an element of it by its [`tree::Element::id`],
    /// and tap that, all in one turn. No capture is needed: the reading shows whether
    /// something of the system covers the app.
    ///
    /// The screen may change until the tap. Unless it was watched and stayed the same,
    /// it is read again. Then `pick` has to choose the same element in the same place,
    /// and nothing else on the screen may say something new, apart from a time or a
    /// percentage.
    /// Otherwise it is [`Reason::Moved`], and [`Report::tree`] has the new screen.
    ///
    /// Nothing is sent when `pick` gives an error, which comes back as
    /// [`Reason::NotPicked`], when the reading is not complete, when the element cannot
    /// be tapped or another one may be on top of it, or when nobody knows that the
    /// screen is still turned the same way. An immediate repeat may first try the previous button
    /// on a continuously monitored, unchanged screen. `pick` runs on the worker,
    /// up to four times including that attempt, so it
    /// has to be quick.
    /// After an unknown input, this is refused too until someone has looked, with
    /// [`Control::read_tree`] or [`Control::capture`].
    pub async fn tap_read(
        &self,
        tap: TapRead,
        pick: impl FnMut(&Tree) -> Result<String, String> + Send + 'static,
    ) -> Report {
        self.tap_chosen(tap, Pick::new(pick)).await
    }

    pub(crate) async fn tap_with_hint(
        &self,
        tap: TapRead,
        key: Option<u64>,
        layout: Option<tree::ChoiceLayout>,
        select: impl FnMut(&Tree, Option<usize>) -> Result<String, String> + Send + 'static,
    ) -> Report {
        self.tap_chosen(
            tap,
            Pick {
                key,
                layout,
                select: Box::new(select),
            },
        )
        .await
    }

    async fn tap_chosen(&self, tap: TapRead, pick: Pick) -> Report {
        let track = Track::queue(&self.hub, EventKind::Tap, tap.expect.as_ref(), None);
        let mut report = self
            .input(|tx| Ask::TapRead(tap, pick, track.clone(), tx))
            .await;
        report.input = Some(track.input);
        track.ended(&report);
        report
    }

    /// Like [`Control::tap_read`], but only asks the phone to move the accessibility focus to
    /// the element that `pick` chooses. Nothing is touched, so it can also lie under
    /// something, and `press` and `wait` do not count. The screen is always read twice.
    pub async fn focus_read(
        &self,
        tap: TapRead,
        pick: impl FnMut(&Tree) -> Result<String, String> + Send + 'static,
    ) -> Report {
        let pick = Pick::new(pick);
        self.input(|tx| Ask::FocusRead(tap, pick, tx)).await
    }

    /// Like [`Control::tap_read`], but moves the slider that `pick` chooses, once. Where
    /// it stands afterwards has to be read again.
    pub async fn slide_read(
        &self,
        slide: SlideRead,
        pick: impl FnMut(&Tree) -> Result<String, String> + Send + 'static,
    ) -> Report {
        self.slide_in(slide, pick, SlideDirection::default()).await
    }

    pub(crate) async fn slide_in(
        &self,
        slide: SlideRead,
        pick: impl FnMut(&Tree) -> Result<String, String> + Send + 'static,
        direction: SlideDirection,
    ) -> Report {
        let pick = Pick::new(pick);
        self.input(|tx| Ask::SlideRead(slide, pick, direction, tx))
            .await
    }

    /// Swipes about a third of the screen without a capture. The screen is read again
    /// right before, and it is refused like [`Control::tap_read`] and when the screen does
    /// not say the same any more.
    pub async fn swipe_read(&self, swipe: SwipeRead) -> Report {
        self.input(|tx| Ask::SwipeRead(swipe, None, tx)).await
    }

    /// The same, but the finger only goes down where `may_start` allows it on the last
    /// reading. A few places above each other are tried, and without any it ends with
    /// [`Reason::NotPicked`].
    pub async fn swipe_read_from(
        &self,
        swipe: SwipeRead,
        may_start: impl FnMut(&Tree, Point) -> bool + Send + 'static,
    ) -> Report {
        let may_start = Some(Box::new(may_start) as MayStart);
        self.input(|tx| Ask::SwipeRead(swipe, may_start, tx)).await
    }

    /// Types without a capture, only into the field that had the cursor when the caller read
    /// the screen, and never into one that may be for a password. Otherwise like
    /// [`Control::swipe_read`].
    pub async fn type_read(&self, typed: TypeRead) -> Report {
        self.input(|tx| Ask::TypeRead(typed, tx)).await
    }

    pub async fn scroll(&self, scroll: Scroll) -> Report {
        self.input(|tx| Ask::Scroll(scroll, tx)).await
    }

    pub async fn swipe(&self, swipe: Swipe) -> Report {
        self.input(|tx| Ask::Swipe(swipe, tx)).await
    }

    /// Several fingers at once. If it is cut short, all of them are lifted.
    pub async fn gesture(&self, gesture: Gesture) -> Report {
        self.input(|tx| Ask::Gesture(gesture, tx)).await
    }

    /// Go home, back or to the app switcher. This needs no expected app and no look
    /// at the screen, also after an unknown input, because it does the same
    /// whatever is in front. It never goes to a locked iPhone.
    ///
    /// For [`Go::Back`], [`Report::front`] is the app it went back to. It never is
    /// one of `keep_out`, which are bundle IDs as in [`Batch::keep_out`].
    pub async fn go(&self, go: Go, keep_out: Vec<String>) -> Report {
        self.input(|tx| Ask::Go(go, keep_out, tx)).await
    }

    /// Press one key or button. A key takes some seconds, because the iPhone has
    /// to notice a keyboard first and gets its own back afterwards.
    pub async fn press_key(&self, key: KeyPress) -> Report {
        self.press_key_and(key, Wait::Settled).await
    }

    /// Like [`Control::type_text_and`].
    pub async fn press_key_and(&self, key: KeyPress, wait: Wait) -> Report {
        self.input(|tx| Ask::Key(key, wait, tx)).await
    }

    pub async fn type_text(&self, text: Type) -> Report {
        self.type_text_and(text, Wait::Settled).await
    }

    /// With anything but [`Wait::Settled`] and [`Wait::Drawn`], come back after a check of the app in
    /// front and without a look at the screen, unless the text needs one. The
    /// keyboard stays connected for a while, so that the next text goes out at once.
    /// Until then the one on screen is hidden, and when it comes back, captures from
    /// before are no longer accepted.
    pub async fn type_text_and(&self, text: Type, wait: Wait) -> Report {
        self.input(|tx| Ask::Type(text, wait, tx)).await
    }

    /// Whether the app shows exactly one password field, which has the keyboard and is
    /// empty. Nothing is typed.
    pub async fn password_field(&self, app: Expect) -> Result<(), Reason> {
        self.ask(|tx| Ask::PasswordField(app, tx))
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// The same for a check, which leaves the keyboard alone. When ours hides the one on the
    /// screen, this says that nobody can tell.
    pub async fn check_password_field(&self, app: Expect) -> Result<Option<Unsure>, Reason> {
        self.ask(|tx| Ask::CheckPasswordField(app, tx))
            .await
            .unwrap_or_else(|(_, e)| Err(e))
    }

    /// Types it into that field, once, and Return after it with `submit`. No other request
    /// runs until the last key is up, so nobody gets to see the screen meanwhile. The
    /// report never says how many keys there were, or what the field holds.
    pub async fn type_password(&self, app: Expect, secret: Secret, submit: bool) -> Report {
        self.input(|tx| Ask::Password(app, secret, submit, tx))
            .await
    }

    fn queue_batch(&self, batch: &Batch) -> Tracks {
        let whole = batch.steps.iter().any(Step::is_input);
        let whole =
            whole.then(|| Track::queue(&self.hub, EventKind::Batch, batch.expect.as_ref(), None));
        let steps = batch.steps.iter().map(|step| match step {
            Step::Tap { target, .. } => {
                let point = match target {
                    Target::Point(point) => Some(*point),
                    Target::Element(_) => None,
                };
                Some(Track::queue(&self.hub, EventKind::Tap, None, point))
            }
            Step::TapRead { .. } => Some(Track::queue(&self.hub, EventKind::Tap, None, None)),
            _ => None,
        });
        Tracks {
            batch: whole,
            gate: batch.gate.clone(),
            steps: steps.collect(),
            ..Tracks::default()
        }
    }

    /// Reads the screen once, and taps what `pick` chooses there one after the other. The
    /// first reading has the same rules as in [`Control::tap_read`], and the taps have
    /// those of quick taps in a [`Batch`]. Then the screen is read again, and `pick` has
    /// to find everything in the same place.
    ///
    /// Only for something that stays where it is while it is tapped, such as the keys of a
    /// calculator.
    pub async fn tap_row(
        &self,
        row: TapRow,
        pick: impl FnMut(&Tree, When) -> Result<Vec<String>, String> + Send + 'static,
    ) -> RowReport {
        let expect = row.expect.as_ref();
        let batch = Track::queue(&self.hub, EventKind::Batch, expect, None);
        let input = Some(batch.input);
        let tap = || Some(Track::queue(&self.hub, EventKind::Tap, None, None));
        let most = row.count.min(Limits::default().batch_steps);
        let tracks = Tracks {
            batch: Some(batch),
            steps: (0..most).map(|_| tap()).collect(),
            ..Tracks::default()
        };
        let pick = Box::new(pick);
        self.ask(|tx| Ask::TapRow(row, pick, tracks, tx))
            .await
            .unwrap_or_else(|(begun, reason)| RowReport {
                taps: batch_failed(input, failed(begun, reason)),
                unsure: None,
                times: Vec::new(),
            })
    }

    /// Several steps without coming back to the caller in between.
    pub async fn batch(&self, batch: Batch) -> BatchReport {
        self.run_batch(batch, false, false).await
    }

    /// Resolve all names on one screen, then tap the planned points. The
    /// only other allowed step is an initial launch. Use `batch` instead
    /// when a step navigates to a different screen.
    pub async fn tap_sequence(&self, batch: Batch) -> BatchReport {
        self.run_batch(batch, true, false).await
    }

    pub(crate) async fn taps_with_result(&self, batch: Batch) -> BatchReport {
        self.run_batch(batch, true, true).await
    }

    async fn run_batch(&self, batch: Batch, sequence: bool, read_result: bool) -> BatchReport {
        let mut tracks = self.queue_batch(&batch);
        tracks.read_result = read_result;
        let input = tracks.batch.as_ref().map(|track| track.input);
        self.ask(|tx| Ask::Batch(batch, tracks, sequence, tx))
            .await
            .unwrap_or_else(|(begun, reason)| batch_failed(input, failed(begun, reason)))
    }

    /// Runs the checks of [`Self::batch`] and stops where it would send something. Nothing
    /// goes out, and nothing gets ready for it. A good report is no permission: the batch
    /// checks everything again. Without `looks`, the screen is left alone too.
    pub async fn check_batch(&self, batch: Batch, looks: bool) -> Result<CheckReport, Reason> {
        self.ask(|tx| Ask::CheckBatch(batch, looks, tx))
            .await
            .unwrap_or_else(|(_, reason)| Err(reason))
    }

    async fn input(&self, make: impl FnOnce(oneshot::Sender<Report>) -> Ask) -> Report {
        self.ask(make)
            .await
            .unwrap_or_else(|(begun, reason)| failed(begun, reason))
    }

    /// Queue a request. An error says whether something may have reached the phone.
    async fn ask<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<T>) -> Ask,
    ) -> Result<T, (bool, Reason)> {
        self.ask_within(self.queue, make).await
    }

    /// `queue` is how long it may wait for its turn.
    async fn ask_within<T>(
        &self,
        queue: Duration,
        make: impl FnOnce(oneshot::Sender<T>) -> Ask,
    ) -> Result<T, (bool, Reason)> {
        let turn = Arc::new(Turn::new(self.stops.clone()));
        let _leave = Leave(turn.clone());
        let (tx, mut rx) = oneshot::channel();
        let job = Job {
            learning: self.learning,
            layouts: self.layouts.clone(),
            connection: self.connection.load(Ordering::Acquire),
            ask: make(tx),
            refresh: self.refresh.clone(),
            keep_out: self.keep_out.clone(),
            permit: self.permit.clone(),
            turn: turn.clone(),
        };
        self.jobs.try_send(job).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => (false, Reason::Busy),
            mpsc::error::TrySendError::Closed(_) => (false, Reason::Stopped),
        })?;
        let answer = tokio::select! {
            answer = &mut rx => answer,
            () = tokio::time::sleep(queue) => {
                if turn.change(Turn::LEFT) {
                    return Err((false, match self.link() {
                        Link::Up | Link::Quiet => Reason::Waited,
                        Link::Connecting => Reason::NotConnected("still connecting".into()),
                        Link::Preparing(error) | Link::Down { error, .. } => Reason::NotConnected(error),
                    }));
                }
                // Already started, and the worker limits every step it takes.
                rx.await
            }
        };
        if answer.is_ok() {
            // From here to the caller there is nothing left to wait for.
            turn.state.store(Turn::READ, Ordering::Release);
        }
        answer.map_err(|_| match turn.state.load(Ordering::Acquire) {
            Turn::WAITING if *self.closing.borrow() => (false, Reason::Stopped),
            Turn::WAITING if turn.is_over() => (false, turn.why_stopped()),
            Turn::WAITING => (false, Reason::Busy),
            Turn::DISCONNECTED => (
                false,
                Reason::NotConnected("the connection changed while waiting".into()),
            ),
            _ => (turn.begun.load(Ordering::Acquire), Reason::Stopped),
        })
    }
}

fn batch_failed(input: Option<u64>, report: Report) -> BatchReport {
    let stopped = Stopped {
        step: 0,
        more_sent: 0,
        report,
    };
    BatchReport {
        stopped: Some(stopped),
        ..batch_begun(input)
    }
}

/// The report of a batch before its first step.
fn batch_begun(input: Option<u64>) -> BatchReport {
    BatchReport {
        input,
        done: Vec::new(),
        rounds: Vec::new(),
        stopped: None,
        stopped_tap: None,
        change: Change::NotCompared,
        front: None,
        screen: None,
        capture: None,
        not_shown: None,
    }
}

fn failed(begun: bool, reason: Reason) -> Report {
    let outcome = if begun {
        Outcome::Unknown
    } else {
        Outcome::NotSent
    };
    Report::new(outcome, Some(reason))
}

#[cfg(test)]
fn perf_t3(name: &str, mut run: impl FnMut() -> std::time::Duration) {
    let mut samples = Vec::with_capacity(100);
    for i in 0..110 {
        let elapsed = std::hint::black_box(run());
        if i >= 10 {
            samples.push(elapsed.as_secs_f64() * 1e6);
        }
    }
    samples.sort_by(f64::total_cmp);
    eprintln!("{name} p50={:.3} p95={:.3} us", samples[49], samples[94]);
}
