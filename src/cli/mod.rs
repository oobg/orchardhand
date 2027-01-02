//! Commands that control the iPhone from a terminal.
//!
//! Each command becomes a [`Request`] for a [`Session`], and its [`Answer`] is
//! printed. Results go to standard output, everything else to standard error.

pub(crate) mod alias;
pub mod answer;
pub(crate) mod arrivals;
mod attested;
pub mod calls;
pub mod cause;
pub mod checks;
mod cue;
pub mod devices;
pub mod for_agent;
mod grid;
pub mod help;
pub(crate) mod history;
pub mod keeper;
pub mod labs;
pub(crate) mod links;
pub mod listening;
pub mod logins;
pub mod named;
pub(crate) mod names;
pub mod net;
pub mod notes;
pub mod own;
pub(crate) mod picture;
mod points;
pub(crate) mod preset;
pub mod question;
pub mod read_aloud;
pub mod reason;
pub mod revealed;
mod room;
pub mod rules;
pub mod runs;
pub mod saved;
pub mod screen_state;
mod script;
pub mod session;
pub mod setup;
pub mod skill;
pub mod speak;
pub mod status;
pub(crate) mod steps;
pub(crate) mod switcher;
pub mod terminal;
pub mod through;
pub(crate) mod times;
pub mod update;
pub(crate) mod uses;
pub mod versions;
mod waiting;
pub mod way;
pub mod why;
pub mod wire;
pub mod wrong;
pub mod zones;

use std::{
    collections::BTreeSet,
    io::{IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use clap::{Args, Subcommand};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use crate::{
    check::{
        Format, Language, Report,
        compare::{self, Unlike},
    },
    control::Limits,
    elements::{self, Bounds, Kind as ElementKind, Named, Part, Spot},
    notices::{self, Feed, Kind},
    phone::{Error, Phone, Point, Result},
    plain,
    serve::{handover, state::Store},
    vault::OnePassword,
};
use alias::{Alias, Aliases};
use answer::{
    Answer, Checked, Ending, Go, Key, Keyboard, Noticed, Press, Problem, Request, Unchecked, Wait,
    Way, Why,
};
use grid::Grid;
use points::{Points, Target};
use reason::Code;
use rules::Rules;
use runs::Run;
use saved::Address;
use screen_state::ScreenState;
use setup::words::{Line, Words};
use speak::{News, Speaker};
use terminal::Terminal;
use waiting::{End, Waited};
use zones::{Area, Zone, Zones};

/// Slow enough that a list does not glide far.
const SWIPE_SECONDS: f64 = 0.5;
/// How far apart two fingers are at most, as a part of the width of the screen.
const WIDE: f64 = 0.6;
/// How often a wait looks whether the owner took control.
const RULES: Duration = Duration::from_millis(200);

#[derive(Subcommand)]
pub enum Command {
    /// List iPhones and whether they are ready
    Devices {
        #[command(flatten)]
        out: Out,
    },
    /// Save an iPhone, so later commands need no options. Needs --pairing-file
    Use {
        /// The iPhone's Tailscale IP address, or its name in Tailscale
        iphone: String,
        /// Forget the proxy that was saved for this iPhone
        #[arg(long)]
        direct: bool,
    },
    /// Look for accessibility problems on the screen, such as buttons without a name
    Check {
        /// Also save the report in a new file, without names. As JSON for --compare, or to pass
        /// on as text (.txt), a table (.html) or a bug report (.md)
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
        /// Say what is new, still there or not found any more since this report
        #[arg(long, value_name = "FILE")]
        compare: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Read the texts and buttons on the screen, or take a picture of it with --image.
    /// Inputs rely on the last picture you took
    Screen {
        /// Take a picture and save it as a PNG, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        /// Also wait for the identifiers that an app gave its elements. This can take 3
        /// seconds, and some apps send none
        #[arg(long, conflicts_with = "image")]
        ids: bool,
        /// Only list the sections, which begin at headings
        #[arg(long, conflicts_with_all = ["image", "json"])]
        outline: bool,
        /// Only read the section with this name, as in --outline
        #[arg(long, value_name = "NAME", conflicts_with_all = ["image", "json", "outline"])]
        section: Option<String>,
        /// Only say which app it is, what may be the title and what can be done. In a
        /// terminal in the language of this computer, or choose with --summary=ko
        #[arg(long, value_name = "LANGUAGE", num_args = 0..=1, require_equals = true,
            conflicts_with_all = ["image", "json", "ids", "outline", "section"])]
        summary: Option<Option<elements::Language>>,
        /// Also read it aloud on this computer, in the language of the computer unless
        /// --summary chooses one
        #[arg(long, requires = "summary")]
        speak: bool,
        /// Do not read it aloud this time, also after `ohand listening on`
        #[arg(long, requires = "summary", conflicts_with = "speak")]
        no_speak: bool,
        #[command(flatten)]
        out: Out,
    },
    /// Tap a point, given as fractions of the screen (0.5 0.5 is the center), or
    /// something by its name
    Tap {
        /// How far from the left, from 0 to 1, or a place such as @calc.7
        #[arg(required_unless_present_any = ["name", "kind"], value_name = "X")]
        at: Option<Target>,
        /// How far from the top, from 0 to 1
        y: Option<f64>,
        /// Tap what has exactly this name in `ohand screen`. Needs no picture
        #[arg(long, value_name = "NAME", conflicts_with_all = ["at", "y", "capture"])]
        name: Option<String>,
        /// Only something of this type, like in `ohand screen`. Without a name, the only
        /// search_field or text_field there
        #[arg(long = "type", value_name = "TYPE", conflicts_with_all = ["at", "y", "capture"])]
        kind: Option<ElementKind>,
        /// Which one, if several have that name: 1 is the first
        #[arg(long, value_name = "N", requires = "name", conflicts_with_all = ["at", "y"], value_parser = clap::value_parser!(u16).range(1..))]
        number: Option<u16>,
        /// The number after "screen" in what `ohand screen` printed. Taps only if the
        /// screen still says the same. Without it, the same name in another dialog that
        /// opened since is tapped
        #[arg(long, value_name = "SCREEN", conflicts_with_all = ["at", "y"])]
        screen: Option<String>,
        /// Only if it is inside of this zone from `ohand zone`. Not for a point
        #[arg(long = "in", value_name = "ZONE", conflicts_with = "y")]
        zone: Option<String>,
        /// Tap twice
        #[arg(long, conflicts_with = "hold")]
        double: bool,
        /// Keep the finger down for this long
        #[arg(long, value_name = "SECONDS")]
        hold: Option<f64>,
        /// When to come back. A single --name tap without --screen defaults to sent
        #[arg(
            long,
            value_name = "STATE",
            default_value_ifs([
                ("screen", clap::builder::ArgPredicate::IsPresent, Some("seen")),
                ("hold", clap::builder::ArgPredicate::IsPresent, Some("seen")),
                ("double", clap::builder::ArgPredicate::Equals("true".into()), Some("seen")),
                ("name", clap::builder::ArgPredicate::IsPresent, Some("sent")),
            ]),
            default_value = "seen",
            conflicts_with = "image"
        )]
        wait: Wait,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Tap buttons by name in order, optionally opening an app first
    Taps {
        /// Open this app before the first tap. Counts as one step
        #[arg(long, value_name = "APP")]
        open: Option<String>,
        /// Exact names from the screen, one argument per tap
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
        /// Read the resulting screen, including identifiers such as the Calculator display
        #[arg(long, conflicts_with = "image")]
        read: bool,
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// A short numbered list of what can be tapped on the screen
    Choices {
        /// What you want to do. Names with the same words come first
        #[arg(long, value_name = "TEXT", default_value = "", value_parser = goal)]
        goal: String,
        #[command(flatten)]
        out: Out,
    },
    /// Tap what has this number in `ohand choices`
    Pick {
        /// The screen and the number, like 7f3a9c21-12:1
        #[arg(value_name = "SCREEN:NUMBER", value_parser = choice)]
        choice: (String, usize),
        /// Come back with the next list
        #[arg(long)]
        look: bool,
        /// What you want to do next, for that list. Without it, the same as before
        #[arg(long, value_name = "TEXT", requires = "look", value_parser = goal)]
        goal: Option<String>,
        #[command(flatten)]
        out: Out,
    },
    /// Move a finger: up or down by about a third of the screen, or X1 Y1 X2 Y2
    Swipe {
        /// A direction, or where it starts and ends
        #[arg(required = true, num_args = 1..=4, value_name = "up|down|X1 Y1 X2 Y2")]
        path: Vec<String>,
        /// Between two points: how long it takes, up to 10. A short one lets a list glide on
        #[arg(long, value_name = "SECONDS")]
        time: Option<f64>,
        /// Between two points: rest the finger this long before it moves, as for an icon
        #[arg(long, value_name = "SECONDS")]
        hold: Option<f64>,
        /// Up or down inside of this zone from `ohand zone`
        #[arg(long = "in", value_name = "ZONE", conflicts_with_all = ["time", "hold"])]
        zone: Option<String>,
        /// Up or down without a picture: the number after "screen" in what `ohand screen`
        /// printed. Swipes only if the screen still says the same, and once for each number
        #[arg(long, value_name = "SCREEN", conflicts_with_all = ["time", "hold", "zone", "capture"])]
        screen: Option<String>,
        /// With --screen: also print what the screen says afterwards, with its number for the
        /// next swipe
        #[arg(long, requires = "screen", conflicts_with = "image")]
        read: bool,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Zoom with two fingers around a point
    Pinch {
        /// From 0 at the left edge to 1 at the right
        x: f64,
        /// From 0 at the top to 1 at the bottom
        y: f64,
        /// How much larger it gets, from 0.2 to 5. 2 opens the fingers to twice as far apart, 0.5 closes them to half
        #[arg(long, value_name = "FACTOR", value_parser = zoom)]
        zoom: f64,
        /// How long it takes, up to 10
        #[arg(long, value_name = "SECONDS", default_value_t = SWIPE_SECONDS)]
        time: f64,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Turn two fingers around a point
    Rotate {
        /// From 0 at the left edge to 1 at the right
        x: f64,
        /// From 0 at the top to 1 at the bottom
        y: f64,
        /// How far, clockwise. Less than 0 turns the other way
        #[arg(long, value_name = "DEGREES", allow_negative_numbers = true)]
        by: f64,
        /// How long it takes, up to 10
        #[arg(long, value_name = "SECONDS", default_value_t = SWIPE_SECONDS)]
        time: f64,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Ask the iPhone to focus on a named element without pressing it. A lab
    Focus {
        /// What has exactly this name in `ohand screen`. Needs no picture
        #[arg(long, value_name = "NAME")]
        name: String,
        /// Which one, if several have that name: 1 is the first
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..))]
        number: Option<u16>,
        #[command(flatten)]
        out: Out,
    },
    /// Move a slider to a value, found by its name, and read the value again
    Slide {
        /// What has exactly this name in `ohand screen`. Needs no picture
        #[arg(long, value_name = "NAME")]
        name: String,
        /// Where it has to go, from 0 to 100
        #[arg(long, value_name = "PERCENT", value_parser = clap::value_parser!(u8).range(0..=100))]
        to: u8,
        /// Which slider, if several have that name: 1 is the first
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..))]
        number: Option<u16>,
        #[command(flatten)]
        out: Out,
    },
    /// Press one key or button once
    Key {
        /// Which one
        key: Key,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Type into the field that has the keyboard, key by key. Not for passwords
    Type {
        /// What to type. Use - to read it from standard input
        text: String,
        /// The keyboard that is on the screen now
        #[arg(long)]
        keyboard: Option<Keyboard>,
        /// Without a picture: the number after "screen" in what `ohand screen` printed. Types
        /// only if the screen still says the same, and only into the field that is focused there
        #[arg(long, value_name = "SCREEN", conflicts_with_all = ["keyboard", "capture"])]
        screen: Option<String>,
        /// Keep auto-correction away from the words, with two more keys for each. Not for a search or an address
        #[arg(long)]
        keep_words: bool,
        /// Press Return for each line break. Only in an empty field where Return starts a new line, since it can send a message
        #[arg(long, conflicts_with_all = ["keyboard", "screen", "keep_words", "paste"])]
        multiline: bool,
        /// Replace the iPhone clipboard and press Command-V. Requires --keyboard and the owner's permission to paste
        #[arg(long, requires = "keyboard", conflicts_with_all = ["keep_words", "screen"])]
        paste: bool,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Type a password that the owner allowed for the app in front, from 1Password
    Login {
        /// The entry, as `ohand vault list` shows it
        entry: String,
        /// Press Return after it, which sends it in most apps
        #[arg(long = "return")]
        submit: bool,
        /// Only say whether it could begin now. 1Password is not asked, and nothing is typed
        #[arg(long, conflicts_with = "submit")]
        check: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Allow entries of 1Password for `ohand login`, or take them back
    Vault {
        #[command(subcommand)]
        action: VaultAction,
    },
    /// Bring an app to the front
    Open {
        /// A bundle ID like com.apple.calculator, or the app's name. It may be written as it sounds in Korean: 노션
        app: String,
        /// A link for this app to open, such as https://maps.apple.com/?q=coffee for com.apple.Maps. It needs the bundle ID
        #[arg(long)]
        link: Option<String>,
        /// Check the rules for a link or for opening Settings without contacting the iPhone
        #[arg(long, conflicts_with = "image")]
        check: bool,
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Go to the Home Screen, from any app. Not on a locked iPhone
    Home {
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Go back to the app that was in front before this one
    Back {
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Open the app switcher. It gives no picture, because protected apps can be in it
    Recents {
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// List installed apps. iOS leaves some of its own out
    Apps {
        #[command(flatten)]
        out: Out,
    },
    /// Type commands one after another. This is not a shell on the iPhone
    Shell,
    /// Run steps from a file without a pause in between: tap, swipe, pinch, rotate, type, open,
    /// home, back, recents and wait SECONDS, one per line. Stops at the first surprise
    Run {
        /// The steps, one per line. Use - for standard input
        file: PathBuf,
        /// A name for this routine. It does not start while a run with the same
        /// name waits or runs
        #[arg(long)]
        name: Option<String>,
        /// Also do not start when a run with this name may have done something in
        /// this time, such as 30m, 12h or 1d
        #[arg(long, value_name = "TIME", requires = "name", value_parser = runs::duration)]
        once_per: Option<std::time::Duration>,
        /// Only say what is wrong with the steps, as far as that is known before the first one. Nothing is sent
        #[arg(long, conflicts_with_all = ["name", "once_per", "image"])]
        check: bool,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Show how long the apps of the saved iPhone usually take, and your presets and named runs
    Stats {
        #[command(subcommand)]
        action: Option<StatsAction>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Delete the times that `ohand stats` shows
    Forget,
    /// List the runs that have a name: waiting, running and recent ones
    Runs {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Name buttons, to tap them as @calc.7
    Point {
        #[command(subcommand)]
        action: PointAction,
    },
    /// Give names to parts of a screen, to swipe only there
    Zone {
        #[command(subcommand)]
        action: ZoneAction,
    },
    /// Short names for apps and commands
    Alias {
        #[command(subcommand)]
        action: AliasAction,
    },
    /// Run a preset, such as: do calc "12+3"
    Do {
        /// From `ohand preset list`
        name: String,
        /// One for each blank of the preset
        values: Vec<String>,
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        /// Also say what a screen reader gets at each step, and where it cannot go on. Only for
        /// a preset of yours. It taps like without this
        #[arg(long, conflicts_with = "image")]
        walk: bool,
        #[command(flatten)]
        out: Out,
    },
    /// Presses in one app, for `ohand do`
    Preset {
        #[command(subcommand)]
        action: PresetAction,
    },
    /// Keep a task that worked, for the next time
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    /// Short facts about apps that agents get when they use the app, such as where search is
    Note {
        #[command(subcommand)]
        action: NoteAction,
    },
    /// What a Safari tab sends and receives, for listening. Shows no values
    Net {
        #[command(subcommand)]
        action: net::NetAction,
    },
    /// Show what happens to every tap, as it happens. Ends with Ctrl-C
    Events {
        /// Print one JSON object per line
        #[arg(long)]
        json: bool,
        /// Also say aloud on this computer when commands start, end or are refused,
        /// when ohand asks you something in a terminal, and who has control. Never
        /// says the question, the name of an app or typed text. In a
        /// terminal in the language of this computer, or choose with --speak=ko
        #[arg(long, value_name = "LANGUAGE", num_args = 0..=1, require_equals = true)]
        speak: Option<Option<elements::Language>>,
        /// Say nothing aloud this time, also after `ohand listening on`
        #[arg(long, conflicts_with = "speak")]
        no_speak: bool,
    },
    /// Say what `ohand` last knew about the screen, without asking the iPhone. Only a
    /// hint, because it may have changed since
    State {
        /// Print JSON
        #[arg(long)]
        json: bool,
        /// Go on, with one line whenever something else is known. Ends with Ctrl-C
        #[arg(long)]
        watch: bool,
    },
    /// Wait until something happens
    Wait {
        /// What to wait for
        #[arg(required_unless_present_any = ["name", "kind"], conflicts_with_all = ["name", "kind"])]
        event: Option<Kind>,
        /// Wait until what has exactly this name in `ohand screen` changes
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Only something of this type. A search_field or a text_field needs no name
        #[arg(long = "type", value_name = "TYPE")]
        kind: Option<ElementKind>,
        /// Which one, if several have that name: 1 is the first
        #[arg(long, value_name = "N", requires = "name", conflicts_with = "event", value_parser = clap::value_parser!(u16).range(1..))]
        number: Option<u16>,
        /// Wait until it says exactly this. For a switch: on or off
        #[arg(long, value_name = "VALUE", conflicts_with = "event")]
        value: Option<String>,
        /// Only succeed on a new change to on or off in the same guided Settings switch
        #[arg(long, requires_all = ["name", "value"], conflicts_with_all = ["event", "number"])]
        guide: bool,
        /// Request focus once, then signal ready only after checking the same switch again
        #[arg(long, requires = "guide")]
        focus: bool,
        /// Speak readiness and the final result on this computer. Use --speak=ko or --speak=en
        #[arg(long, requires = "focus",value_name="LANGUAGE",num_args=0..=1,require_equals=true)]
        speak: Option<Option<elements::Language>>,
        /// Give up after this long
        #[arg(long, value_name = "SECONDS", default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=86400))]
        timeout: u32,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// List features to try before they are finished, or turn one on or off
    Labs {
        #[command(subcommand)]
        action: Option<LabsAction>,
    },
    /// Say whether there is a new version of ohand
    Update {
        #[command(subcommand)]
        action: Option<UpdateAction>,
    },
    /// Show or change whether you listen to the screen instead of looking at it. Only in a
    /// terminal
    Listening {
        #[command(subcommand)]
        action: Option<listening::ListeningAction>,
    },
    /// Show which commands ran, how they ended and how long they took
    History {
        #[command(subcommand)]
        action: Option<HistoryAction>,
        /// How many, the latest last
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Print one JSON object per line
        #[arg(long)]
        json: bool,
    },
    /// Tap and swipe by the cells of a grid, on screens that only a picture shows
    Grid {
        #[command(subcommand)]
        action: GridAction,
    },
    /// Close the connection that is kept open between commands
    Stop,
    #[command(name = keeper::COMMAND, hide = true)]
    Keep,
}

#[derive(Subcommand)]
pub enum GridAction {
    /// Take a picture with a grid and the name of every cell on it
    Screen {
        /// Save it as a PNG, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: PathBuf,
        /// How many columns. More of them make smaller cells
        #[arg(long, value_name = "COLUMNS", default_value_t = 16, value_parser = clap::value_parser!(u16).range(2..=i64::from(grid::MOST)))]
        size: u16,
        #[command(flatten)]
        out: Out,
    },
    /// Tap the middle of a cell
    Tap {
        /// Like H12, or H12.3 for one ninth of it: 1 is its top left, 9 its bottom right
        cell: String,
        /// Tap twice
        #[arg(long, conflicts_with = "hold")]
        double: bool,
        /// Keep the finger down for this long
        #[arg(long, value_name = "SECONDS")]
        hold: Option<f64>,
        /// When to come back
        #[arg(
            long,
            value_name = "STATE",
            default_value = "seen",
            conflicts_with = "image"
        )]
        wait: Wait,
        /// Refuse it if the last grid has another number of columns
        #[arg(long, value_name = "COLUMNS")]
        size: Option<u16>,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Move a finger from the middle of one cell to another
    Swipe {
        /// Where it starts
        from: String,
        /// Where it ends
        to: String,
        /// How long it takes, up to 10. A short one lets a list glide on
        #[arg(long, value_name = "SECONDS", default_value_t = SWIPE_SECONDS)]
        time: f64,
        /// Rest the finger this long before it moves, as for an icon
        #[arg(long, value_name = "SECONDS", default_value_t = 0.0)]
        hold: f64,
        /// Refuse it if the last grid has another number of columns
        #[arg(long, value_name = "COLUMNS")]
        size: Option<u16>,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
}

#[derive(Subcommand)]
pub enum VaultAction {
    /// Allow one entry for one app. Only for the owner, and it asks a question
    Allow {
        /// The title of a login in 1Password, or its ID
        entry: String,
        /// The bundle ID of the app that it is for
        #[arg(long, value_name = "ID")]
        app: String,
        /// Only for this agent on the MCP server, by its ID from `ohand connections`
        #[arg(long, value_name = "ID")]
        agent: Option<String>,
    },
    /// Let every agent use an app again after a login. Only for the owner, and it asks a question
    Share {
        /// The bundle ID of the app, from `ohand vault list`
        app: String,
    },
    /// List the entries that are allowed, and the apps that not every agent may use after a login
    List,
    /// Take one back
    Remove {
        /// From `ohand vault list`
        entry: String,
    },
}

#[derive(Subcommand)]
pub enum LabsAction {
    /// Turn one on. Only the owner should do this
    On {
        /// From `ohand labs`
        name: String,
    },
    /// Turn one off
    Off {
        /// From `ohand labs`
        name: String,
    },
}

#[derive(Subcommand)]
pub enum StatsAction {
    /// Delete the times and measure nothing any more
    Off,
    /// Measure again
    On,
}

#[derive(Subcommand)]
pub enum UpdateAction {
    /// Do not look for new versions any more, unless you run ohand update
    Off,
    /// Look for a new version once a day again
    On,
}

#[derive(Subcommand)]
pub enum HistoryAction {
    /// Delete it
    Clear,
    /// Delete it and note nothing any more
    Off,
    /// Note commands again
    On,
}

#[derive(Subcommand)]
pub enum ZoneAction {
    /// Name a part of the app in the last picture with a grid, such as: set feed B6:O30
    Set {
        /// The new name
        name: String,
        /// Its first and last cell
        cells: String,
        /// Refuse it if the last grid has another number of columns
        #[arg(long, value_name = "COLUMNS")]
        size: Option<u16>,
        /// No finger may touch it from now on, whatever asks for it
        #[arg(long)]
        off_limits: bool,
    },
    /// List the zones on this iPhone, in percent of the screen
    List,
    /// Remove a zone
    Remove {
        /// Its name
        name: String,
        /// Only the one of this app, by its bundle ID
        #[arg(long, value_name = "APP")]
        app: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum PointAction {
    /// Give a name to something in the app in front, such as: set calc.7 --name 7
    Set {
        /// The new name: a group, a dot and a place
        place: String,
        /// What it is called in `ohand screen`
        #[arg(long, value_name = "NAME")]
        name: String,
        /// Only something of this type, like in `ohand screen`
        #[arg(long = "type", value_name = "TYPE")]
        kind: Option<ElementKind>,
        /// Which one, if several have that name: 1 is the first
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..))]
        number: Option<u16>,
    },
    /// List the places on this iPhone
    List,
    /// Remove a place
    Remove {
        /// Its name, with or without @
        place: String,
    },
}

#[derive(Subcommand)]
pub enum AliasAction {
    /// Add or replace one, such as: add calc com.apple.calculator
    Add {
        /// The new name
        name: String,
        /// A bundle ID, or with --command a line such as "swipe up"
        target: String,
        /// It stands for a command of ohand, never for a shell
        #[arg(long)]
        command: bool,
    },
    /// List your names and the built-in ones
    List,
    /// Remove one of your names
    Remove {
        /// The name to remove
        name: String,
    },
}

#[derive(Subcommand)]
pub enum PresetAction {
    /// List them
    List {
        /// Only the ones of yours that were put away, because nobody used them for 90 days
        #[arg(long)]
        away: bool,
    },
    /// Bring one back that was put away
    Restore {
        /// From `ohand preset list --away`
        name: String,
    },
    /// Show what it does
    Show {
        /// From `ohand preset list`
        name: String,
    },
    /// Make one of your own, from steps that name buttons. Only the owner does this
    Save {
        /// The new name
        name: String,
        /// One step per line, such as: tap --type button --name New
        file: PathBuf,
        /// The bundle ID of the app, from `ohand apps`
        #[arg(long, value_name = "BUNDLE_ID")]
        app: String,
    },
    /// Remove one of your own. Only the owner does this
    Remove {
        /// From `ohand preset list`
        name: String,
    },
    /// Let agents see the name of one of your own. Only the owner does this
    Reveal {
        /// From `ohand preset list`
        name: String,
    },
    /// Take that back
    Hide {
        /// From `ohand preset list`
        name: String,
    },
    /// Compare the screen that is in front now. Presses and opens nothing
    Check {
        /// From `ohand preset list`
        name: String,
    },
}

#[derive(Subcommand)]
pub enum SkillAction {
    /// Make a draft of the steps since the last `ohand open`. Nothing uses it before the owner
    /// accepts it
    Draft {
        /// The new name
        name: String,
    },
    /// List the drafts, and the presets that can be used
    List,
    /// Show the steps
    Show {
        /// From `ohand skill list`
        name: String,
    },
    /// Make a draft a preset, for `ohand do`. Only the owner does this
    Accept {
        /// From `ohand skill list`
        name: String,
    },
    /// Change the steps of a preset in your editor. Only the owner does this
    Edit {
        /// From `ohand skill list`
        name: String,
    },
    /// Remove a draft or a preset. Only the owner removes a preset
    Remove {
        /// From `ohand skill list`
        name: String,
    },
}

#[derive(Subcommand)]
pub enum NoteAction {
    /// Write one down. Only the owner does this
    Add {
        /// Bundle ID from `ohand apps`, or a short name of yours
        app: String,
        /// One short fact, in quotes
        text: String,
    },
    /// List them
    List {
        /// Only the ones that were put away, because nobody used their app for 90 days
        #[arg(long)]
        away: bool,
    },
    /// Show one
    Show {
        /// From `ohand note list`
        name: String,
    },
    /// Make a draft of an agent a note. Only the owner does this
    Accept {
        /// From `ohand note list`
        name: String,
    },
    /// Bring one back that was put away, or say that it is still right after an update
    Restore {
        /// From `ohand note list`
        name: String,
    },
    /// Remove one. Only the owner does this
    Remove {
        /// From `ohand note list`
        name: String,
    },
}

fn goal(text: &str) -> std::result::Result<String, String> {
    crate::elements::check_goal(text).map(|()| text.to_owned())
}

fn choice(text: &str) -> std::result::Result<(String, usize), String> {
    let parsed = text.rsplit_once(':').and_then(|(screen, number)| {
        let number = number.parse().ok()?;
        (!screen.trim().is_empty()).then(|| (screen.to_owned(), number))
    });
    parsed.ok_or_else(|| "write it like 7f3a9c21-12:1".into())
}

impl Command {
    /// What clap cannot tell: whether a number or a place needs a second word.
    pub fn check(&self) -> std::result::Result<(), &'static str> {
        match self {
            Self::Tap {
                at: Some(Target::Across(_)),
                y: None,
                ..
            } => Err("a point has two numbers, such as 0.5 0.25"),
            _ => Ok(()),
        }
    }

    /// Whether it uses the saved iPhone and not a runner.
    pub fn needs_no_runner(&self) -> bool {
        matches!(
            self,
            Self::Shell
                | Self::Use { .. }
                | Self::Net { .. }
                | Self::Check { .. }
                | Self::Screen { ids: true, .. }
                | Self::Choices { .. }
                | Self::Pick { .. }
                | Self::Screen { outline: true, .. }
                | Self::Screen {
                    summary: Some(_),
                    ..
                }
                | Self::Screen {
                    section: Some(_),
                    ..
                }
                | Self::Tap { name: Some(_), .. }
                | Self::Taps { .. }
                | Self::Tap { zone: Some(_), .. }
                | Self::Swipe {
                    screen: Some(_),
                    ..
                }
                | Self::Tap {
                    at: Some(Target::Place(_) | Target::Beside(..)),
                    ..
                }
                | Self::Point { .. }
                | Self::Zone { .. }
                | Self::Slide { .. }
                | Self::Focus { .. }
        )
    }

    /// Whether it is about this computer and not about a runner.
    pub fn is_local(&self) -> bool {
        matches!(
            self,
            Self::Devices { .. }
                | Self::Use { .. }
                | Self::Shell
                | Self::Labs { .. }
                | Self::Vault { .. }
                | Self::History { .. }
                | Self::Update { .. }
                | Self::Listening { .. }
                | Self::Stop
                | Self::Keep
                | Self::Wait { .. }
                | Self::Alias { .. }
                | Self::Note { .. }
                | Self::Stats { .. }
                | Self::Forget
                | Self::Runs { .. }
        )
    }

    /// Whether options that name an iPhone mean nothing to it.
    pub fn needs_no_iphone(&self) -> bool {
        matches!(
            self,
            Self::Stop
                | Self::Open { check: true, .. }
                | Self::Keep
                | Self::Wait { .. }
                | Self::Alias { .. }
                | Self::Note { .. }
                | Self::Stats { .. }
                | Self::Forget
                | Self::Labs { .. }
                | Self::Vault { .. }
                | Self::Runs { .. }
                | Self::History { .. }
                | Self::Update { .. }
                | Self::Listening { .. }
        )
    }

    /// `ohand key lock`.
    pub fn lock() -> Self {
        Self::Key {
            key: Key::Lock,
            look: Look::default(),
            out: Out::default(),
        }
    }
}

impl Command {
    /// Whether it needs the standard input for itself.
    fn reads_input(&self) -> bool {
        match self {
            Self::Shell | Self::Keep => true,
            // They may ask a person.
            Self::Update { action } => action.is_none(),
            Self::Do { name, .. } => !preset::is_built_in(name),
            Self::Preset { action } => {
                matches!(
                    action,
                    PresetAction::Save { .. }
                        | PresetAction::Remove { .. }
                        | PresetAction::Reveal { .. }
                )
            }
            Self::Zone { action } => matches!(action, ZoneAction::Remove { .. }),
            Self::Vault { action } => match action {
                VaultAction::Allow { .. } | VaultAction::Share { .. } => true,
                VaultAction::List | VaultAction::Remove { .. } => false,
            },
            Self::Note { action } => {
                matches!(
                    action,
                    NoteAction::Add { .. } | NoteAction::Accept { .. } | NoteAction::Remove { .. }
                )
            }
            Self::Skill { action } => matches!(
                action,
                SkillAction::Accept { .. } | SkillAction::Edit { .. } | SkillAction::Remove { .. }
            ),
            Self::Type { text, .. } => text == "-",
            Self::Run { file, .. } => file == Path::new("-"),
            Self::Devices { .. }
            | Self::Use { .. }
            | Self::Check { .. }
            | Self::Screen { .. }
            | Self::Tap { .. }
            | Self::Taps { .. }
            | Self::Choices { .. }
            | Self::Pick { .. }
            | Self::Swipe { .. }
            | Self::Pinch { .. }
            | Self::Rotate { .. }
            | Self::Focus { .. }
            | Self::Slide { .. }
            | Self::Key { .. }
            | Self::Login { .. }
            | Self::Open { .. }
            | Self::Home { .. }
            | Self::Back { .. }
            | Self::Recents { .. }
            | Self::Apps { .. }
            | Self::Stats { .. }
            | Self::Forget
            | Self::Runs { .. }
            | Self::Point { .. }
            | Self::Alias { .. }
            | Self::Net { .. }
            | Self::Events { .. }
            | Self::State { .. }
            | Self::Wait { .. }
            | Self::Labs { .. }
            | Self::Listening { .. }
            | Self::History { .. }
            | Self::Grid { .. }
            | Self::Stop => false,
        }
    }
}

#[derive(Args, Default)]
pub struct Look {
    /// The picture this input is based on, if it must not be a newer one
    #[arg(long, value_name = "NAME")]
    capture: Option<String>,
    /// Wait for the result and save a picture of it, or use - for standard output
    #[arg(long, value_name = "FILE")]
    image: Option<PathBuf>,
}

#[derive(Args, Clone, Copy, Default)]
pub struct Out {
    /// Print JSON
    #[arg(long)]
    json: bool,
    /// Show how long each part took
    #[arg(long)]
    timing: bool,
}

/// `given` is the iPhone from the command line. It wins over the saved one.
pub fn run(command: Command, given: Option<Address>) -> ExitCode {
    let done = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(crate::STACK_SIZE)
        .enable_all()
        .build()
        .map_err(|e| Error::Invalid(format!("cannot start: {e}")))
        .and_then(|runtime| {
            runtime
                .block_on(runtime.spawn(carry_out(command, given)))
                .unwrap_or_else(|e| Err(Error::Invalid(format!("ohand broke down: {e}"))))
        });
    done.unwrap_or_else(|e| {
        why::say(&e);
        ExitCode::FAILURE
    })
}

async fn carry_out(mut command: Command, given: Option<Address>) -> Result<ExitCode> {
    let dir = saved::folder()?;
    listening::speak_if_wanted(&mut command, &dir);
    // Local points and zones belong to the iPhone even when it is unreachable.
    let configured = |given: Option<Address>| match given {
        Some(address) => Ok(Some(address)),
        None => Address::load(&dir),
    };
    let find = |given| configured(given)?.map(Address::for_connection).transpose();
    let named = match &command {
        Command::Run { name, once_per, .. } => name.clone().map(|name| (name, *once_per)),
        _ => None,
    };
    let inside = match &mut command {
        Command::Tap { zone, .. } => zone.take(),
        _ => None,
    };
    // The lines of a file of steps, for a check.
    let mut lines = Vec::new();
    let (mut request, image, out) = match command {
        Command::Open {
            app,
            link,
            check: true,
            out,
            ..
        } => {
            let began = history::begin(&dir);
            let answer = checks::opening(&dir, &app, link.as_deref());
            return finish(&dir, "open", Ok(answer), None, out, began);
        }
        Command::Use { .. } => {
            let address = given.ok_or_else(|| Error::Invalid("give --pairing-file".into()))?;
            let chosen = choose(&dir, &address).await?;
            println!("Saved. Commands without options now use this iPhone.");
            if chosen.is_served {
                println!("`ohand serve` goes on with the iPhone that it was started with.");
            }
            if !chosen.left_behind.is_empty() {
                println!(
                    "These parts were off limits at the address from before, and are not here: \
                     {}. If this is the same iPhone, set them again with `ohand zone set`.",
                    chosen.left_behind.join(", ")
                );
            }
            if let Some(proxy) = address.proxy {
                let word = if proxy.is_trusted() { " (trusted)" } else { "" };
                println!("They reach it through the proxy at {proxy}{word}.");
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Devices { out } => {
            let began = Instant::now();
            let found = devices::list(&dir, find(given)?.as_ref()).await;
            if out.json {
                println!("{}", json(&found)?);
            } else if found.is_empty() {
                println!("No iPhone. Connect one by cable, or save one with `ohand use`.");
            } else {
                for iphone in &found {
                    println!("{}", iphone.line());
                }
            }
            if out.timing {
                show_total(began);
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Shell => return Box::pin(shell(given)).await,
        Command::Screen {
            summary: Some(language),
            speak: true,
            out,
            ..
        } => {
            let voice = speak::Program::find()?;
            let language = language.unwrap_or_else(language_of_this_computer);
            let request = Request::Read {
                json: false,
                ids: false,
                part: Part::Summary(language),
            };
            let began = history::begin(&dir);
            let answer = match find(given).and_then(saved_or) {
                Ok(address) => ask(&dir, &address, &request).await,
                Err(e) => Err(e),
            };
            let words = read_aloud::words(answer.as_ref().ok(), language);
            let kind = history::kind(&request);
            let ended = finish(&dir, kind, answer, None, out, began);
            tokio::select! {
                said = read_aloud::read(&voice, &words) => return ended.and_then(|code| said.map(|()| code)),
                _ = tokio::signal::ctrl_c() => return ended,
            }
        }
        Command::Stop => {
            let text = match keeper::stop_unless_served(&dir).await? {
                keeper::Stopped::Ended => "Closed the connection.",
                keeper::Stopped::None => "No connection was open.",
                keeper::Stopped::Refused(_) if keeper::end_login(&dir).await => {
                    "Ended the login. The password may be typed already, so look at the iPhone. `ohand serve` goes on and keeps the connection."
                }
                keeper::Stopped::Refused(why) => return Err(Error::Invalid(why)),
            };
            println!("{text}");
            return Ok(ExitCode::SUCCESS);
        }
        Command::Vault { action } => {
            // An agent or a script gets English.
            let language = terminal::Terminal::of_a_command().language();
            let said = match action {
                VaultAction::Allow { entry, app, agent } => {
                    let person = own::person();
                    logins::allow(
                        &dir,
                        &OnePassword,
                        person.as_ref(),
                        &entry,
                        &app,
                        agent.as_deref(),
                        language,
                    )
                    .await?
                }
                VaultAction::Share { app } => {
                    logins::share(&dir, own::person().as_ref(), &app, language)
                        .await?
                        .into()
                }
                VaultAction::List => logins::describe(&dir, language)?,
                VaultAction::Remove { entry } => logins::remove(&dir, &entry, language)?.into(),
            };
            println!("{said}");
            return Ok(ExitCode::SUCCESS);
        }
        Command::Labs { action } => {
            let (name, on) = match action {
                Some(LabsAction::On { name }) => (name, true),
                Some(LabsAction::Off { name }) => (name, false),
                None => {
                    println!("{}", labs::describe(&dir, labs::ALL)?);
                    return Ok(ExitCode::SUCCESS);
                }
            };
            labs::switch(&dir, labs::ALL, &name, on)?;
            println!("{name} is {}.", if on { "on" } else { "off" });
            return Ok(ExitCode::SUCCESS);
        }
        Command::History {
            action,
            limit,
            json,
        } => return show_history(&dir, action, limit, json),
        Command::Listening { action } => {
            listening::show_or_change(&dir, action.as_ref())?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Update { action } => {
            let terminal = Terminal::of_a_command();
            let said = match action {
                Some(UpdateAction::Off) => {
                    versions::switch(&dir, false)?;
                    Line::UpdateOff
                }
                Some(UpdateAction::On) => {
                    versions::switch(&dir, true)?;
                    Line::UpdateOn
                }
                None => {
                    update::run(&dir, &terminal).await?;
                    return Ok(ExitCode::SUCCESS);
                }
            };
            terminal.say(&said.into());
            return Ok(ExitCode::SUCCESS);
        }
        Command::Keep => {
            keeper::run().await?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Wait {
            event: None,
            name,
            kind,
            number,
            value,
            guide,
            focus,
            speak,
            timeout,
            json,
        } => {
            if guide
                && (!matches!(value.as_deref(), Some("on" | "off"))
                    || kind.is_some_and(|k| k != ElementKind::Switch))
            {
                return Err(Error::Invalid(
                    "--guide needs a switch and --value on or off".into(),
                ));
            }
            let mut named = Named::chosen(name, kind).map_err(|e| Error::Invalid(e.into()))?;
            named.number = number.map(usize::from);
            let address = saved_or(find(given)?)?;
            let at_most = Duration::from_secs(timeout.into());
            let request = if focus {
                Request::TrackedSwitch { name: named.name }
            } else if guide {
                Request::GuideSwitch { name: named.name }
            } else {
                Request::Glance { named }
            };
            return wait_for_element(
                &dir,
                &address,
                request,
                value,
                at_most,
                json,
                focus.then(|| match speak {
                    Some(language) => {
                        ReadySignal::Speech(language.unwrap_or_else(language_of_the_reader))
                    }
                    None => ReadySignal::Line,
                }),
            )
            .await;
        }
        Command::Wait {
            event: Some(event),
            timeout,
            json,
            ..
        } => {
            // Only the process with the connection knows.
            let address = match event {
                Kind::ScreenState => Some(saved_or(find(given)?)?),
                event if event.needs_the_connection() => Some(saved_or(find(given)?)?),
                _ => None,
            };
            return wait(&dir, address, event, timeout, json).await;
        }
        Command::State {
            json: as_json,
            watch: true,
        } => {
            let each = |state: &ScreenState| {
                let line = match as_json {
                    true => json(state)?,
                    false => state.line(),
                };
                writeln!(std::io::stdout(), "{line}")
                    .map_err(|e| Error::Invalid(format!("cannot print: {e}")))
            };
            let address = saved_or(find(given)?)?;
            tokio::select! {
                ended = keeper::follow_state(&dir, &address, each) => ended?,
                _ = tokio::signal::ctrl_c() => {}
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::State { json: as_json, .. } => {
            let state = keeper::state(&dir, &saved_or(find(given)?)?).await?;
            match &state.reason {
                _ if as_json => println!("{}", json(&state)?),
                Some(why) => eprintln!("error: {}", why.message),
                None => println!("{}", state.text()),
            }
            return Ok(match state.reason {
                Some(_) => ExitCode::FAILURE,
                None => ExitCode::SUCCESS,
            });
        }
        Command::Events { json, speak, .. } => {
            let speaker = match speak {
                Some(language) => {
                    let language = language.unwrap_or_else(language_of_a_command);
                    Some(Speaker::start(language).await?)
                }
                None => None,
            };
            let each = |event: &serde_json::Value| {
                if let Some(speaker) = &speaker {
                    speaker.hear(event);
                }
                let line = if json {
                    event.to_string()
                } else {
                    event_line(event)
                };
                writeln!(std::io::stdout(), "{line}")
                    .map_err(|e| Error::Invalid(format!("cannot print: {e}")))
            };
            if handover::is_served(&Store::open(&dir)?) {
                eprintln!(
                    "`ohand serve` uses the iPhone, so this only shows who has control, and \
                     when ohand asks you something in a terminal. \
                     `ohand activity` shows what agents did."
                );
                let store = Store::open(&dir)?;
                let agents = async {
                    if let Some(speaker) = &speaker {
                        speaker.hear_agents(&store).await;
                    }
                    std::future::pending::<()>().await;
                };
                tokio::select! {
                    ended = follow(&dir, &each) => ended?,
                    ended = question::follow(&dir, &each) => ended?,
                    () = agents => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
                return Ok(ExitCode::SUCCESS);
            }
            let address = saved_or(find(given)?)?;
            tokio::select! {
                ended = question::follow(&dir, &each) => ended?,
                ended = keeper::watch(&dir, &address, &each) => {
                    ended?;
                    eprintln!("The connection was closed.");
                    if let Some(speaker) = speaker {
                        speaker.finish(News::Control(speak::CLOSED)).await;
                    }
                }
                _ = tokio::signal::ctrl_c() => {}
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Runs { json: as_json } => {
            let runs = runs::list(&dir)?;
            if as_json {
                println!("{}", json(&runs)?);
            } else if runs.is_empty() {
                println!("No runs yet. Give one a name with `ohand run steps.txt --name morning`.");
            }
            for run in runs.iter().filter(|_| !as_json) {
                println!("{}", run.line());
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Stats { action, json } => return show_times(&dir, action, json),
        Command::Forget => {
            drop(times::forget(&dir)?);
            println!("The times were deleted.");
            return Ok(ExitCode::SUCCESS);
        }
        Command::Net { action } => {
            return net::run(&dir, action, || saved_or(find(given)?)).await;
        }
        Command::Alias { action } => return change_aliases(&dir, action),
        Command::Grid { action } => return use_grid(&dir, action, || find(given)).await,
        Command::Skill { action } => return use_skill(&dir, action).await,
        Command::Note { action } => return use_notes(&dir, action).await,
        Command::Point { action } => return use_points(&dir, action, || configured(given)).await,
        Command::Zone { action } => return use_zones(&dir, action, || configured(given)).await,
        Command::Preset { action } => return use_preset(&dir, action, || find(given)).await,
        Command::Do {
            name,
            values,
            image,
            walk,
            out,
        } => {
            refuse_terminal(image.as_deref())?;
            let address = saved_or(find(given)?)?;
            let began = history::begin(&dir);
            let answer = match walk {
                true => walk_preset(&dir, &address, &name, &values, out.json).await,
                false => run_preset(&dir, &address, &name, &values, image.is_some()).await,
            };
            return finish(&dir, "do", answer, image.as_deref(), out, began);
        }
        Command::Check { save, compare, out } if save.is_some() || compare.is_some() => {
            // Before anything is asked.
            if let Some(file) = save.as_deref().filter(|file| file.exists()) {
                return Err(Error::Invalid(format!(
                    "{} is there already. Choose a new name",
                    file.display()
                )));
            }
            let before = compare.as_deref().map(read_report).transpose()?;
            let address = saved_or(find(given)?)?;
            let began = history::begin(&dir);
            let request = Request::Check { json: true };
            let answer = ask(&dir, &address, &request).await.and_then(|mut answer| {
                // It is empty when nothing was checked.
                if let Some(text) = answer.text.take().filter(|text| !text.is_empty()) {
                    answer.text = Some(use_report(&text, save.as_deref(), before, out.json)?);
                }
                Ok(answer)
            });
            let kind = history::kind(&request);
            return finish(&dir, kind, answer, None, out, began);
        }
        Command::Tap {
            at: Some(Target::Beside(place, by)),
            y: None,
            name: None,
            double,
            hold,
            wait,
            look,
            out,
            ..
        } => {
            let address = saved_or(configured(given.clone())?)?;
            let request = Request::TapBeside {
                spot: Points::load(&dir)?.get(&address, &place)?,
                by,
                press: Press::from_options(double, hold),
                wait,
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Tap {
            at: Some(Target::Place(place)),
            y: None,
            name: None,
            double,
            hold,
            wait,
            look,
            out,
            ..
        } => {
            if look.capture.is_some() {
                return Err(Error::Invalid(
                    "a place needs no picture, so leave out --capture".into(),
                ));
            }
            let address = saved_or(configured(given.clone())?)?;
            let request = Request::TapSpot {
                spot: Points::load(&dir)?.get(&address, &place)?,
                press: Press::from_options(double, hold),
                wait,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Swipe {
            path,
            zone: Some(zone),
            look,
            out,
            ..
        } => {
            let answer::Path::Way(way) = swipe_path(&path, None, None)? else {
                return Err(Error::Invalid("in a zone, swipe up or down".into()));
            };
            let address = saved_or(configured(given.clone())?)?;
            let zones = Zones::load(&dir)?.named(&address, &zone)?;
            let request = Request::Swipe {
                path: answer::Path::In { way, zones },
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Run {
            file,
            check,
            look,
            out,
            ..
        } => {
            let mut places = None;
            let place = |name: &str| {
                let (points, address) = match &mut places {
                    Some(known) => known,
                    none => {
                        let address = saved_or(configured(given.clone())?)?;
                        none.insert((Points::load(&dir)?, address))
                    }
                };
                points.get(address, name)
            };
            let zone = |name: &str| {
                let address = saved_or(configured(given.clone())?)?;
                Zones::load(&dir)?.bounds(&address, name)
            };
            let (each, mut request, image) = batch(&file, check, look, place, zone)?;
            lines = each;
            use_aliases(&dir, &mut request)?;
            (request, image, out)
        }
        command => {
            let mut asked = request(command)?;
            use_aliases(&dir, &mut asked.0)?;
            asked
        }
    };
    // Before anything is sent.
    refuse_terminal(image.as_deref())?;
    let waits = OnlyWaits::of(&request);
    let by = match waits {
        Some(waits) if !waits.show => By::Itself(waits),
        waits => {
            let address = saved_or(find(given)?)?;
            if let Some(zone) = inside {
                request = request.inside(Zones::load(&dir)?.bounds(&address, &zone)?)?;
            }
            By::Iphone(address, waits)
        }
    };
    let began = history::begin(&dir);
    let mut answer = match named {
        Some((name, once_per)) => run_named(&dir, &by, &request, out.timing, &name, once_per).await,
        None => by.carry_out(&dir, &request, out.timing, &|| {}).await,
    };
    if let Ok(answer) = &mut answer
        && let Some(check) = &mut answer.check
    {
        check.in_lines(&lines);
    }
    let kind = history::kind(&request);
    let after = match &request {
        Request::Login { entry, .. } => {
            let language = terminal::Terminal::of_a_command().language();
            logins::after(&dir, entry, &answer, language)
        }
        _ => None,
    };
    // Beside the answer, so that what reads it gets the same as before.
    let is_unseen = !out.json && request.watches() && answer.as_ref().is_ok_and(Answer::is_unseen);
    let ended = finish(&dir, kind, answer, image.as_deref(), out, began);
    if is_unseen {
        let terminal = Terminal::of_a_command();
        eprintln!("{}", terminal.text(&Line::ChangeNotSeen.into()));
    }
    if let Some(after) = after {
        eprintln!("{after}");
    }
    ended
}

/// What the owner should know about a newly saved iPhone.
struct Chosen {
    /// A running server goes on with its own.
    is_served: bool,
    /// From [`zones::left_behind`].
    left_behind: Vec<String>,
}

/// From now on, commands without options use this iPhone.
async fn choose(dir: &Path, address: &Address) -> Result<Chosen> {
    let before = Address::load(dir).ok().flatten();
    let left_behind = before.map(|before| zones::left_behind(dir, &before, address));
    // It may be connected to the iPhone that was saved before.
    let stopped = keeper::stop_unless_served(dir).await?;
    // The server can go on measuring the one from before, so nothing may be noted
    // until the new one is saved.
    let mut _unnoted = None;
    if !address.is_saved_in(dir) {
        _unnoted = Some(times::forget(dir)?);
        cause::LastFailure::forget(dir);
    }
    address.save(dir)?;
    Ok(Chosen {
        is_served: matches!(stopped, keeper::Stopped::Refused(_)),
        left_behind: left_behind.unwrap_or_default(),
    })
}

/// Notes the command in the history while its answer is printed.
fn finish(
    dir: &Path,
    kind: &str,
    answer: Result<Answer>,
    image: Option<&Path>,
    out: Out,
    began: history::Began,
) -> Result<ExitCode> {
    let noting = history::note(dir, kind, answer.as_ref().ok(), began);
    let ended = answer.and_then(|answer| present(&answer, image, out, began.at));
    noting.finish();
    ended
}

fn show_history(
    dir: &Path,
    action: Option<HistoryAction>,
    limit: usize,
    as_json: bool,
) -> Result<ExitCode> {
    match action {
        Some(HistoryAction::Clear) => {
            history::clear(dir)?;
            println!("The history was deleted.");
        }
        Some(HistoryAction::Off) => {
            history::switch(dir, false)?;
            println!("The history was deleted, and nothing is noted any more.");
        }
        Some(HistoryAction::On) => {
            history::switch(dir, true)?;
            println!("Commands are noted from now on.");
        }
        None => {
            let entries = history::list(dir, limit)?;
            for entry in &entries {
                println!("{}", if as_json { json(entry)? } else { entry.line() });
            }
            if !history::is_on(dir) {
                eprintln!("The history is off. `ohand history on` turns it on.");
            } else if entries.is_empty() {
                eprintln!("Nothing is noted yet.");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn show_times(dir: &Path, action: Option<StatsAction>, as_json: bool) -> Result<ExitCode> {
    match action {
        Some(StatsAction::Off) => {
            times::switch(dir, false)?;
            println!("The times were deleted, and nothing is measured any more.");
        }
        Some(StatsAction::On) => {
            times::switch(dir, true)?;
            println!("Times are measured from now on.");
        }
        None => {
            let apps = times::list(dir)?;
            let tasks = times::tasks::list(dir, |name| own::steps_of(dir, name));
            if as_json {
                #[derive(serde::Serialize)]
                #[serde(untagged)]
                enum Row<'a> {
                    App(&'a times::App),
                    Task(&'a times::tasks::Seen),
                }
                let apps = apps.iter().map(Row::App);
                let rows: Vec<_> = apps.chain(tasks.iter().map(Row::Task)).collect();
                println!("{}", json(&rows)?);
            } else {
                apps.iter()
                    .flat_map(times::App::lines)
                    .chain(tasks.iter().map(times::tasks::Seen::line))
                    .for_each(|line| println!("{line}"));
            }
            if !times::is_on(dir) {
                eprintln!("Measuring is off. `ohand stats on` turns it on.");
            } else if apps.is_empty() && tasks.is_empty() {
                eprintln!("Nothing was measured yet.");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// A run whose steps do nothing but wait. The iPhone has no part in that.
struct OnlyWaits {
    steps: usize,
    seconds: f64,
    /// They want a picture after it.
    show: bool,
}

impl OnlyWaits {
    fn of(request: &Request) -> Option<Self> {
        let (steps, show) = match request {
            Request::Batch { steps, show, .. } => (steps, *show),
            Request::CheckRun { steps, .. } => (steps, false),
            _ => return None,
        };
        let each = steps.iter().map(|step| match step {
            answer::Move::Wait { seconds } => Some(*seconds),
            _ => None,
        });
        Some(Self {
            steps: steps.len(),
            seconds: each.sum::<Option<f64>>()?,
            show,
        })
    }

    /// What is wrong with the limits of every run.
    fn problem(&self) -> Option<Why> {
        let (steps, most) = (Limits::default().batch_steps, session::batch_time());
        if self.steps > steps {
            let why = format!("a batch has between 1 and {steps} steps");
            return Some(Why::new(Code::Invalid, why));
        }
        if self.seconds > most.as_secs_f64() {
            let why = format!("a batch can take at most {} seconds", most.as_secs());
            return Some(Why::new(Code::Invalid, why));
        }
        None
    }

    fn check(&self) -> Answer {
        let problem = self.problem().map(|why| Problem {
            step: 1,
            line: None,
            why,
        });
        Answer::checked(Checked {
            problems: problem.into_iter().collect(),
            not_checked: Vec::new(),
        })
    }

    async fn wait(&self, began: &(dyn Fn() + Sync)) -> Answer {
        if let Some(why) = self.problem() {
            return Answer::new(Ending::NotSent, Some(why));
        }
        began();
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs_f64(self.seconds)) => {}
            // Nothing was sent, so it can be repeated.
            _ = tokio::signal::ctrl_c() => {
                let why = Why::new(Code::Stopped, "you stopped it");
                return Answer::new(Ending::NotSent, Some(why));
            }
        }
        let mut answer = Answer::new(Ending::Ok, None);
        answer.done = Some(self.steps);
        answer
    }
}

/// Who carries out a request.
enum By {
    /// First it may only wait, and then a picture is asked for.
    Iphone(Address, Option<OnlyWaits>),
    Itself(OnlyWaits),
}

impl By {
    async fn carry_out(
        &self,
        dir: &Path,
        request: &Request,
        timing: bool,
        began: &(dyn Fn() + Sync),
    ) -> Result<Answer> {
        let asked = keeper::Along {
            timing,
            ..Default::default()
        };
        match self {
            Self::Itself(waits) if matches!(request, Request::CheckRun { .. }) => Ok(waits.check()),
            Self::Itself(waits) => Ok(waits.wait(began).await),
            Self::Iphone(address, None) => ask_since(dir, address, request, asked, began).await,
            Self::Iphone(address, Some(waits)) => {
                let waited = waits.wait(began).await;
                if waited.outcome != Ending::Ok {
                    return Ok(waited);
                }
                let mut answer = ask(dir, address, &Request::Screen).await?;
                answer.done = waited.done;
                Ok(answer)
            }
        }
    }
}

/// Only when no run with this name stands in the way.
async fn run_named(
    dir: &Path,
    by: &By,
    request: &Request,
    timing: bool,
    name: &str,
    once_per: Option<std::time::Duration>,
) -> Result<Answer> {
    // Without the iPhone, or before one more picture, there is only waiting.
    let iphone = match by {
        By::Iphone(address, None) => Some(address.clone()),
        _ => None,
    };
    let run = match Run::start(dir, None, name, once_per)? {
        Ok(run) => Mutex::new(run.timed_on(iphone)),
        Err(why) => return Ok(Answer::refused(request, why)),
    };
    let held = || run.lock().unwrap_or_else(PoisonError::into_inner);
    let begins = || held().begins();
    let answer = by.carry_out(dir, request, timing, &begins).await;
    // Without an answer, dropping it says how far it came.
    if let Ok(answer) = &answer {
        let run = run.into_inner().unwrap_or_else(PoisonError::into_inner);
        run.finish(answer.outcome.into());
    }
    answer
}

async fn ask(dir: &Path, address: &Address, request: &Request) -> Result<Answer> {
    ask_since(dir, address, request, keeper::Along::default(), &|| {}).await
}

/// For a command that asks several times. Once the owner took control, none of the later
/// requests is carried out, even if control was returned before it.
struct Asker<'a> {
    dir: &'a Path,
    address: &'a Address,
    /// How often the owner had taken control when the first request came.
    since: Option<u64>,
    /// The labs that the requests used.
    labs: BTreeSet<String>,
}

impl<'a> Asker<'a> {
    fn new(dir: &'a Path, address: &'a Address) -> Self {
        Self {
            dir,
            address,
            since: None,
            labs: BTreeSet::new(),
        }
    }

    async fn ask(&mut self, request: &Request) -> Result<Answer> {
        if self.since.is_none() {
            match Rules::in_folder(self.dir.to_owned()).arrive() {
                Ok(since) => self.since = Some(since),
                Err(why) => return Ok(Answer::refused(request, why)),
            }
        }
        let asked = keeper::Along {
            since: self.since,
            ..Default::default()
        };
        let answer = ask_since(self.dir, self.address, request, asked, &|| {}).await?;
        self.labs.extend(answer.labs.iter().cloned());
        Ok(answer)
    }

    /// For the answer to all requests together.
    fn labs(&self) -> Vec<String> {
        self.labs.iter().cloned().collect()
    }
}

async fn ask_since(
    dir: &Path,
    address: &Address,
    request: &Request,
    asked: keeper::Along,
    began: &(dyn Fn() + Sync),
) -> Result<Answer> {
    let say = |message: &str| eprintln!("{message}");
    let stop = CancellationToken::new();
    let asked = keeper::ask_until(&stop, dir, address, request, asked, &say, began);
    let stops = async {
        let _ = tokio::signal::ctrl_c().await;
        stop.cancel();
        std::future::pending().await
    };
    tokio::select! {
        answer = asked => answer,
        () = stops => unreachable!("never ends"),
    }
}

fn refuse_terminal(image: Option<&Path>) -> Result<()> {
    if image == Some(Path::new("-")) && std::io::stdout().is_terminal() {
        return Err(Error::Invalid(
            "a PNG would fill the terminal; send it to a file or a program".into(),
        ));
    }
    Ok(())
}

/// The command that a name stands for, with what came after the name.
pub fn aliased(words: &[String], root: &clap::Command) -> Result<Command> {
    let (name, rest) = words
        .split_first()
        .ok_or_else(|| Error::Invalid("give a command".into()))?;
    let aliases = Aliases::load(&saved::folder()?)?;
    let line = aliases
        .command(name)
        .ok_or_else(|| help::unknown(root, name))?;
    script::command_with(line, rest)
}

/// Nothing else reads the file, so a damaged one stops no other command. Bundle
/// IDs have a dot, and names never do.
fn use_aliases(dir: &Path, request: &mut Request) -> Result<()> {
    let mut apps: Vec<&mut String> = match request {
        Request::Open { app, .. } | Request::Follow { app, .. } => vec![app],
        Request::Batch { steps, .. }
        | Request::Taps { steps, .. }
        | Request::CheckRun { steps, .. } => {
            let each = steps.iter_mut().filter_map(|step| match step {
                answer::Move::Open { app, .. } => Some(app),
                _ => None,
            });
            each.collect()
        }
        _ => return Ok(()),
    };
    apps.retain(|app| !app.contains('.'));
    if !apps.is_empty() {
        let aliases = Aliases::load(dir)?;
        for app in apps {
            *app = aliases.app(app);
        }
    }
    Ok(())
}

async fn use_points(
    dir: &Path,
    action: PointAction,
    address: impl FnOnce() -> Result<Option<Address>>,
) -> Result<ExitCode> {
    let address = saved_or(address()?)?;
    match action {
        PointAction::Set {
            place,
            name,
            kind,
            number,
        } => {
            let place = place.trim_start_matches('@');
            // Before the iPhone is asked.
            if !matches!(format!("@{place}").parse()?, Target::Place(_)) {
                return Err(Error::Invalid("this place always is the center".into()));
            }
            let named = Named {
                name,
                kind,
                number: number.map(usize::from),
                screen: None,
            };
            let address = address.for_connection()?;
            let began = history::begin(dir);
            let answer = ask(dir, &address, &Request::Spot { named }).await?;
            let Some(spot) = answer.spot.clone() else {
                let out = Out::default();
                return finish(dir, "point", Ok(answer), None, out, began);
            };
            let app = spot.app.clone();
            Points::change(dir, |points| points.add(&address, place, spot))?;
            println!("Saved @{place} for {app}. Use it like this: ohand tap @{place}");
        }
        PointAction::List => {
            for (place, spot) in Points::load(dir)?.list(&address) {
                println!("@{place}{}{}", plain::gap(), spot.app);
            }
        }
        PointAction::Remove { place } => {
            let place = place.trim_start_matches('@');
            Points::change(dir, |points| points.remove(&address, place))?;
            println!("Removed.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn use_zones(
    dir: &Path,
    action: ZoneAction,
    address: impl FnOnce() -> Result<Option<Address>>,
) -> Result<ExitCode> {
    let address = saved_or(address()?)?;
    match action {
        ZoneAction::Set {
            name,
            cells,
            size,
            off_limits,
        } => {
            let made = Grid::wanted(dir, size, None).and_then(|grid| {
                let area = Area {
                    is_off_limits: off_limits,
                    ..grid.area(&cells)?
                };
                Ok((grid.app, area))
            });
            let (app, area) = made.map_err(|why| Error::Invalid(why.message))?;
            let app = app
                .filter(|app| crate::serve::state::is_bundle_id(app))
                .ok_or_else(|| {
                    Error::Invalid(
                    "a zone belongs to an app. Open it, and take a picture with `ohand grid screen`"
                        .into(),
                )
                })?;
            let zone = Zone {
                app: app.clone(),
                area,
            };
            Zones::change(dir, |zones| zones.add(&address, &name, zone))?;
            if off_limits {
                println!("Saved. No finger of ohand touches this part of {app} from now on.");
            } else {
                println!("Saved {name} for {app}. Use it like this: ohand swipe up --in {name}");
            }
        }
        ZoneAction::List => {
            for (app, name, area) in Zones::load(dir)?.list(&address) {
                let percent = |part: f64| (part * 100.0).round();
                let gap = plain::gap();
                println!(
                    "{name}{gap}{app}{gap}{}-{}% across, {}-{}% down{}",
                    percent(area.left),
                    percent(area.right),
                    percent(area.top),
                    percent(area.bottom),
                    if area.is_off_limits {
                        ", off limits"
                    } else {
                        ""
                    }
                );
            }
        }
        ZoneAction::Remove { name, app } => {
            let terminal = Terminal::of_a_command();
            let asks = Zones::load(dir)?.is_off_limits(&address, &name, app.as_deref());
            if asks {
                let person = own::person().ok_or_else(zones::only_the_owner)?;
                let question = own::touch_again(&name, person.language());
                if !own::agrees(&person, question).await {
                    terminal.say(&Line::NothingRemoved.into());
                    return Ok(ExitCode::SUCCESS);
                }
            }
            // It may have become off limits since then.
            Zones::change(dir, |zones| {
                zones.remove(&address, &name, app.as_deref(), asks)
            })?;
            terminal.say(&Line::Removed.into());
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn change_aliases(dir: &Path, action: AliasAction) -> Result<ExitCode> {
    match action {
        AliasAction::Add {
            name,
            target,
            command,
        } => {
            let alias = if command {
                Alias::Command(target)
            } else {
                Alias::App(target)
            };
            let is_app = matches!(alias, Alias::App(_));
            Aliases::change(dir, |aliases| aliases.add(&name, alias))?;
            println!("Saved.");
            if is_app {
                println!("{}", alias::SEEN);
            }
        }
        AliasAction::List => {
            for (name, alias, built_in) in Aliases::load(dir)?.list() {
                let gap = plain::gap();
                let what = match alias {
                    Alias::App(app) => format!("app{gap}{app}"),
                    Alias::Command(line) => format!("command{gap}{line}"),
                };
                let note = if built_in {
                    format!("{gap}(built in)")
                } else {
                    String::new()
                };
                println!("{name}{gap}{what}{note}");
            }
        }
        AliasAction::Remove { name } => {
            Aliases::change(dir, |aliases| match aliases.remove(&name) {
                true => Ok(()),
                false => Err(Error::Invalid("you have no alias with that name".into())),
            })?;
            println!("Removed.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Turns cells into points. Everything after that is the same as for other inputs.
async fn use_grid(
    dir: &Path,
    action: GridAction,
    find: impl FnOnce() -> Result<Option<Address>>,
) -> Result<ExitCode> {
    let began = history::begin(dir);
    let (made, image, out, kind) = match action {
        GridAction::Screen { image, size, out } => (
            Ok((Request::Screen, size, None)),
            Some(image),
            out,
            "screen",
        ),
        GridAction::Tap {
            cell,
            double,
            hold,
            wait,
            size,
            look,
            out,
        } => {
            let made = Grid::wanted(dir, size, look.capture.as_deref()).and_then(|grid| {
                let (x, y) = grid.point(&cell)?;
                let request = Request::Tap {
                    x,
                    y,
                    press: Press::from_options(double, hold),
                    wait,
                    capture: Some(grid.capture),
                    show: look.image.is_some(),
                };
                Ok((request, grid.size.columns, Some(grid.size)))
            });
            (made, look.image, out, "tap")
        }
        GridAction::Swipe {
            from,
            to,
            time,
            hold,
            size,
            look,
            out,
        } => {
            let made = Grid::wanted(dir, size, look.capture.as_deref()).and_then(|grid| {
                let request = Request::Swipe {
                    path: answer::Path::Points {
                        from: grid.point(&from)?,
                        to: grid.point(&to)?,
                        seconds: time,
                        hold,
                    },
                    capture: Some(grid.capture),
                    show: look.image.is_some(),
                };
                Ok((request, grid.size.columns, Some(grid.size)))
            });
            (made, look.image, out, "swipe")
        }
    };
    refuse_terminal(image.as_deref())?;
    let address = saved_or(find()?)?;
    let answer = match made {
        Ok((request, columns, size)) => ask(dir, &address, &request).await.map(|mut answer| {
            answer.grid = size;
            grid::put_on(dir, &mut answer, columns);
            answer
        }),
        Err(why) => Ok(Answer::new(Ending::NotSent, Some(why))),
    };
    finish(dir, kind, answer, image.as_deref(), out, began)
}

async fn use_skill(dir: &Path, action: SkillAction) -> Result<ExitCode> {
    match action {
        SkillAction::Draft { name } => {
            skill::check_new(dir, &name)?;
            skill::save(dir, &name, &keeper::draft(dir, &name).await?)?;
            println!("{}", skill::show(dir, &name)?);
            println!("The owner can accept it at a terminal: ohand skill accept {name}");
        }
        SkillAction::List => {
            for (name, about) in skill::list(dir) {
                println!("{name}{}{about}", plain::gap());
            }
            if let Some(hint) = own::hint(dir) {
                println!("{hint}");
            }
        }
        SkillAction::Show { name } => println!("{}", skill::show(dir, &name)?),
        SkillAction::Accept { name } => {
            let person = own::person();
            // Nobody else may hear the names that were left out.
            let kept = match person {
                Some(_) => keeper::left_out(dir, &name).await,
                None => None,
            };
            let is_saved = skill::accept(dir, &name, kept, person.as_ref()).await?;
            Terminal::of_a_command().say(&match is_saved {
                true => Words::with(Line::DraftSaved, name),
                false => Line::DraftNotSaved.into(),
            });
        }
        SkillAction::Edit { name } => {
            let person = own::person();
            let is_saved = skill::edit(dir, &name, &skill::editor(), person.as_ref()).await?;
            Terminal::of_a_command().say(&match is_saved {
                true => Words::with(Line::DraftSaved, name),
                false => Line::NothingChanged.into(),
            });
        }
        SkillAction::Remove { name } => {
            say_removed(skill::remove(dir, &name, own::person().as_ref()).await?);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn say_removed(is_removed: bool) {
    let line = match is_removed {
        true => Line::Removed,
        false => Line::NothingRemoved,
    };
    Terminal::of_a_command().say(&line.into());
}

async fn use_notes(dir: &Path, action: NoteAction) -> Result<ExitCode> {
    match action {
        NoteAction::Add { app, text } => {
            let app = Aliases::load(dir)?.app(&app);
            let person = own::person();
            let saved = notes::add(dir, &app, &text, person.as_ref()).await?;
            Terminal::of_a_command().say(&match saved {
                Some(name) => Words::with(Line::NoteSaved, name),
                None => Line::NothingSaved.into(),
            });
        }
        NoteAction::List { away } => {
            let drafts = match away {
                true => Ok(Vec::new()),
                false => notes::list_drafts(dir),
            };
            let notes = notes::list(dir, away);
            // One damaged file does not hide the other.
            for (name, about) in drafts.iter().chain(&notes).flatten() {
                println!("{name}{}{about}", plain::gap());
            }
            if !away && let Ok(Some(hint)) = notes::hint(dir) {
                println!("{hint}");
            }
            if let (Err(why), Err(_)) = (&drafts, &notes) {
                complain!("{why}");
            }
            notes.and(drafts)?;
        }
        NoteAction::Show { name } => println!("{}", notes::show(dir, &name)?),
        NoteAction::Accept { name } => {
            let saved = notes::accept(dir, &name, own::person().as_ref()).await?;
            Terminal::of_a_command().say(&match saved {
                Some(name) => Words::with(Line::NoteAccepted, name),
                None => Line::DraftNotSaved.into(),
            });
        }
        NoteAction::Restore { name } => match notes::restore(dir, &name)? {
            true => println!("It is back in the list, and agents get it again."),
            false => println!("Agents are no longer told to check it."),
        },
        NoteAction::Remove { name } => {
            say_removed(notes::remove(dir, &name, own::person().as_ref()).await?);
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn use_preset(
    dir: &Path,
    action: PresetAction,
    find: impl FnOnce() -> Result<Option<Address>>,
) -> Result<ExitCode> {
    match action {
        PresetAction::List { away: true } => {
            for (name, about) in own::list_away(dir) {
                println!("{name}{}{about}", plain::gap());
            }
        }
        PresetAction::Restore { name } => match own::restore(dir, &name)? {
            true => println!("It is back in the list, and agents see its name and its app again."),
            false => println!("It is back in the list."),
        },
        PresetAction::List { away: false } => {
            for (name, about) in preset::list()? {
                println!("{name}{}{about}", plain::gap());
            }
            for link in &links::ALL {
                println!("{}{}{}", link.name, plain::gap(), link.about);
            }
            for (name, about) in own::list_with_uses(dir) {
                println!("{name}{}{about}", plain::gap());
            }
            if let Some(hint) = own::hint(dir) {
                println!("{hint}");
            }
        }
        PresetAction::Show { name } if !preset::is_built_in(&name) => {
            println!("{}", own::show(dir, &name)?);
        }
        PresetAction::Show { name } => println!(
            "{}",
            match links::find(&name) {
                Some(link) => link.describe(),
                None => preset::load(&name)?.describe(),
            }
        ),
        PresetAction::Save { name, file, app } => {
            let made = own::Own::read(&app, &read_file(&file)?)?;
            let is_saved = own::save(dir, &name, made, own::person().as_ref()).await?;
            Terminal::of_a_command().say(&match is_saved {
                true => Words::with(Line::DraftSaved, name),
                false => Line::NothingSaved.into(),
            });
        }
        PresetAction::Remove { name } => {
            say_removed(own::remove(dir, &name, own::person().as_ref()).await?);
        }
        PresetAction::Reveal { name } => {
            let is_shown = revealed::reveal(dir, &name, own::person().as_ref()).await?;
            Terminal::of_a_command().say(&match is_shown {
                true => Words::with(Line::PresetShown, name),
                false => Line::PresetNotShown.into(),
            });
        }
        PresetAction::Hide { name } => {
            revealed::hide(dir, &name)?;
            Terminal::of_a_command().say(&Line::PresetHidden.into());
        }
        PresetAction::Check { name } if !preset::is_built_in(&name) => {
            let began = history::begin(dir);
            let preset = own::Own::load(dir, &name)?;
            let looked = own::look(dir, &saved_or(find()?)?, &preset).await;
            let answer = looked.map(|(answer, steps)| {
                print!("{}", steps.unwrap_or_default());
                answer
            });
            return finish(dir, "preset", answer, None, Out::default(), began);
        }
        PresetAction::Check { name } => {
            let began = history::begin(dir);
            let preset = preset::load(&name)?;
            let looked = preset::look(dir, &saved_or(find()?)?, &preset).await;
            let answer = looked.map(|(answer, keys)| {
                print!("{}", keys.unwrap_or_default());
                answer
            });
            return finish(dir, "preset", answer, None, Out::default(), began);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Every part is a request of its own with the usual checks.
async fn run_preset(
    dir: &Path,
    address: &Address,
    name: &str,
    values: &[String],
    show: bool,
) -> Result<Answer> {
    if !preset::is_built_in(name) {
        let own = own::Own::load(dir, name)?;
        return own::run(dir, address, &own, values, show, own::person().as_ref()).await;
    }
    if let Some(link) = links::find(name) {
        return ask(dir, address, &link.request(values, show)?).await;
    }
    preset::run(dir, address, &preset::load(name)?, values, show).await
}

async fn walk_preset(
    dir: &Path,
    address: &Address,
    name: &str,
    values: &[String],
    as_json: bool,
) -> Result<Answer> {
    if preset::is_built_in(name) {
        return Err(Error::Invalid(format!(
            "{name} is built in and does not go by names. Make a preset of your own, see `ohand help preset`"
        )));
    }
    let own = own::Own::load(dir, name)?;
    let person = own::person();
    let (mut answer, walked) = own::walk::walk(dir, address, &own, values, person.as_ref()).await?;
    answer.text = Some(if as_json {
        let broken = |e: serde_json::Error| Error::Invalid(e.to_string());
        let mut value = serde_json::to_value(&answer).map_err(broken)?;
        value["walk"] = serde_json::to_value(&walked).map_err(broken)?;
        if let Some(next) = next_of(&answer) {
            value["next"] = next.into();
        }
        value.to_string()
    } else {
        format!("{}\n{}", own::walk::plain(&walked), describe(&answer))
    });
    Ok(answer)
}

/// Reads commands until the end of the input. It ends like the last command.
async fn shell(given: Option<Address>) -> Result<ExitCode> {
    let (lines, mut typed) = tokio::sync::mpsc::channel(1);
    // Waiting for a line cannot be stopped, so it gets a thread of its own.
    std::thread::spawn(move || {
        for line in terminal::typed_lines(std::io::stdin().lock()) {
            if lines.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let asks = std::io::stdin().is_terminal();
    if asks {
        eprintln!(
            "Commands without `ohand`, for example: tap 0.5 0.5. `help` lists them, `exit` ends."
        );
    }
    let mut last = ExitCode::SUCCESS;
    // Keep listening while a line is parsed and while its command runs.
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    loop {
        if asks {
            eprint!("ohand> ");
        }
        let line = tokio::select! {
            biased;
            _ = &mut interrupted => None,
            line = typed.recv() => line,
        };
        let Some(line) = line else { break };
        if matches!(line.trim(), "exit" | "quit") {
            break;
        }
        if let Some(topic) = line.trim().strip_prefix("help") {
            println!("{}", shell_help(topic)?);
            continue;
        }
        let done = match script::command(&line) {
            Ok(None) => continue,
            Ok(Some(command)) if command.reads_input() => Err(Error::Invalid(
                "this does not work inside of `ohand shell`".into(),
            )),
            // keeper::net sends Enough on Ctrl-C and waits for the final report.
            // Dropping it here would leave net listen with nothing to save.
            Ok(Some(command @ Command::Net { .. })) => carry_out(command, given.clone()).await,
            Ok(Some(command)) => tokio::select! {
                biased;
                done = carry_out(command, given.clone()) => done,
                _ = &mut interrupted => return Ok(ExitCode::from(130)),
            },
            Err(e) => Err(e),
        };
        last = done.unwrap_or_else(|e| {
            eprintln!("{e}");
            ExitCode::FAILURE
        });
    }
    Ok(last)
}

/// The same pages as `ohand help`, for the commands that work in the shell.
fn shell_help(topic: &str) -> Result<String> {
    let root = help::dress(script::line_command());
    let page = help::text(&root, &saved::folder()?, &script::words(topic)?);
    Ok(page.unwrap_or_else(|e| e.to_string()))
}

fn saved_or(address: Option<Address>) -> Result<Address> {
    address.ok_or_else(|| {
        Error::Invalid(
            "no iPhone is saved. Run: ohand use <Tailscale IP> --pairing-file <FILE>".into(),
        )
    })
}

/// Hands every notice to `each`, also without a connection to the iPhone. Never ends
/// by itself.
async fn follow(dir: &Path, mut each: impl FnMut(&serde_json::Value) -> Result<()>) -> Result<()> {
    let feed = Feed::new(dir, CancellationToken::new());
    let mut notices = feed.listen();
    let _following = AbortOnDropHandle::new(tokio::spawn(feed.follow()));
    // A gap in `seq` shows that some were missed.
    loop {
        match notices.recv().await {
            Ok(notice) => each(&serde_json::json!(notice))?,
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return Ok(()),
        }
    }
}

/// The exit code is 0 when it happened, 4 when nobody knows and 6 when the time ran
/// out.
async fn wait(
    dir: &Path,
    address: Option<Address>,
    kind: Kind,
    seconds: u32,
    as_json: bool,
) -> Result<ExitCode> {
    let at_most = Duration::from_secs(seconds.into());
    let feed = Feed::new(dir, CancellationToken::new());
    let _following = AbortOnDropHandle::new(tokio::spawn(feed.clone().follow()));
    let waiting = async {
        match &address {
            Some(address) if kind.needs_the_connection() => {
                keeper::wait_for_event(dir, address, kind, at_most).await
            }
            _ => Ok(feed.wait(kind, at_most).await.into()),
        }
    };
    let telling = async {
        let Some(address) = address.as_ref().filter(|_| kind == Kind::ScreenState) else {
            return std::future::pending().await;
        };
        // What was known before is no news.
        let mut known: Option<ScreenState> = None;
        let each = |state: &ScreenState| {
            match &mut known {
                Some(known) => {
                    if known.learns(state) {
                        feed.tell(kind);
                    }
                }
                None => known = Some(state.clone()),
            }
            Ok(())
        };
        keeper::follow_state(dir, address, each).await
    };
    let told = tokio::select! {
        biased;
        told = waiting => told?,
        ended = telling => return ended.map(|()| ExitCode::FAILURE),
    };
    if as_json {
        println!("{}", json(&told)?);
    }
    let (name, why) = (kind.name(), told.reason.clone().unwrap_or_default());
    let (line, code) = match (told.outcome, &told.event) {
        (notices::Outcome::Came, Some(event)) => (event_line(&serde_json::json!(event)), 0),
        // Nobody saw when.
        (notices::Outcome::Came, None) => (name.to_owned(), 0),
        (notices::Outcome::Already, _) => (format!("{name}{}(already)", plain::gap()), 0),
        (notices::Outcome::TimedOut, _) => (
            format!("timed_out: no {name} was noticed in {seconds} s"),
            6,
        ),
        (notices::Outcome::Unknown, _) => (format!("unknown: {why}. It may have happened"), 4),
    };
    if !as_json {
        println!("{line}");
    }
    Ok(ExitCode::from(code))
}

#[derive(Clone, Copy)]
enum ReadySignal {
    Line,
    Speech(elements::Language),
}

/// Never returns a value or other text from the screen. Only --focus sends a request for focus.
async fn wait_for_element(
    dir: &Path,
    address: &Address,
    request: Request,
    value: Option<String>,
    at_most: Duration,
    as_json: bool,
    prompt: Option<ReadySignal>,
) -> Result<ExitCode> {
    let mut rules = Rules::in_folder(dir.to_owned());
    let (tell, news) = tokio::sync::watch::channel(());
    let guide = matches!(
        request,
        Request::GuideSwitch { .. } | Request::TrackedSwitch { .. }
    );
    let until = tokio::time::Instant::now() + at_most;
    let start = rules
        .permit()
        .and_then(|policy| policy.wait_start(dir, guide, prompt.is_some()));
    let permit = |rules: &Rules| {
        if guide {
            start.as_ref().map_err(Clone::clone)?.1.check(rules)
        } else {
            rules.permit().map(|_| ())
        }
    };
    let ask = async || {
        let answer = if prompt.is_some() {
            keeper::ask_quietly(dir, address, &request, None).await
        } else {
            let say = |message: &str| eprintln!("{message}");
            keeper::ask(dir, address, &request, &say, &|| {}).await
        };
        answer.map_err(|e| Why::new(Code::Iphone, e.to_string()))
    };
    let empty = || Why::new(Code::BadData, "the answer says nothing");
    let speaking = std::sync::atomic::AtomicBool::new(false);
    let mut waited = match start.clone() {
        Err(why) => Waited::stopped(why),
        Ok((asked, lease)) => {
            // From now on, taking control ends it, even if the owner returned it by then.
            rules.asked_at(asked);
            let observe = async {
                let rules = &rules;
                if let Request::GuideSwitch { name } | Request::TrackedSwitch { name } = &request {
                    let until = if prompt.is_some() {
                        until
                    } else {
                        tokio::time::Instant::now() + at_most
                    };
                    let prepared = Mutex::new(None);
                    let look = async |before: Option<Box<answer::GuideSwitch>>| {
                        if let Some(before) = before {
                            permit(rules)?;
                            let cue = cue::Cue::prepare(prompt.ok_or_else(cue::failed)?).await?;
                            *prepared.lock().map_err(|_| cue::failed())? = Some(cue);
                            permit(rules)?;
                            if tokio::time::Instant::now() >= until {
                                return Err(Why::new(Code::Timeout, "the ready signal expired"));
                            }
                            let focus = Request::GuideFocus {
                                lease,
                                name: name.clone(),
                                before,
                            };
                            let sent = keeper::ask_quietly(dir, address, &focus, Some(asked))
                                .await
                                .map_err(|e| Why::new(Code::Iphone, e.to_string()))?;
                            if let Some(why) = sent.reason {
                                return Err(why);
                            }
                            if sent.outcome != Ending::Sent {
                                return Err(empty());
                            }
                            permit(rules)?;
                        }
                        permit(rules)?;
                        let answer = ask().await?;
                        permit(rules)?;
                        if let Some(why) = answer.reason {
                            return Err(why);
                        }
                        answer.guide_switch.ok_or_else(empty)
                    };
                    let ready = prompt.map(|_| async {
                        let cue = prepared
                            .lock()
                            .map_err(|_| cue::failed())?
                            .take()
                            .ok_or_else(cue::failed)?;
                        let words = if matches!(
                            prompt,
                            Some(ReadySignal::Speech(elements::Language::Korean))
                        ) {
                            "준비됐습니다."
                        } else {
                            "Ready."
                        };
                        speaking.store(true, std::sync::atomic::Ordering::Relaxed);
                        let sent = cue.deliver(words, until, || permit(rules)).await;
                        if sent.is_ok() {
                            speaking.store(false, std::sync::atomic::Ordering::Relaxed);
                        }
                        sent
                    });
                    waiting::until_switched(value.as_deref() == Some("on"), until, look, ready)
                        .await
                } else {
                    let look = async || {
                        let answer = ask().await?;
                        answer
                            .glance
                            .ok_or_else(|| answer.reason.unwrap_or_else(empty))
                    };
                    waiting::until_changed(value.as_deref(), at_most, news, look).await
                }
            };
            let ended = async {
                loop {
                    if let Err(why) = permit(&rules) {
                        return why;
                    }
                    tokio::time::sleep(RULES).await;
                }
            };
            let waited = tokio::select! {
                biased;
                why = ended => Waited::stopped(why),
                _ = tokio::signal::ctrl_c() => {
                    Waited::stopped(Why::new(Code::Stopped, "you stopped it"))
                }
                waited = observe => waited,
                () = keeper::follow_moves(dir, address, tell), if !guide => unreachable!("never ends"),
            };
            permit(&rules).map_or_else(Waited::stopped, |_| waited)
        }
    };
    // A status announcement cannot restart observation or submit another cue.
    let observation = waited.outcome;
    let mut announcement = "not_attempted";
    let lab_off = start
        .as_ref()
        .is_err_and(|why| why.code == Code::Invalid.as_str());
    let unavailable = waited
        .reason
        .as_ref()
        .is_some_and(|why| why.code == Code::Invalid.as_str());
    if let Some(signal @ ReadySignal::Speech(language)) = prompt
        && !unavailable
        && (!speaking.load(std::sync::atomic::Ordering::Relaxed)
            || waited
                .reason
                .as_ref()
                .is_some_and(|why| matches!(why.code.as_str(), "protected" | "taken_over")))
    {
        let changed = waited.outcome == End::Changed;
        let words = cue::result(&waited, language);
        let stop = tokio::time::Instant::now() + Duration::from_secs(4);
        let limit = if changed { until.min(stop) } else { stop };
        let check = || if changed { permit(&rules) } else { Ok(()) };
        let announce = async {
            let voice = cue::Cue::prepare(signal).await?;
            voice.deliver(words, limit, check).await
        };
        let cancelled = async {
            loop {
                if let Err(why) = check() {
                    return why;
                }
                tokio::time::sleep(RULES).await;
            }
        };
        let result = tokio::select! {
            biased;
            why=cancelled=>Err(why),
            _=tokio::signal::ctrl_c()=>Err(Why::new(Code::Stopped,"you stopped it")),
            result=tokio::time::timeout_at(limit,announce)=>result.unwrap_or_else(|_|Err(cue::failed())),
        };
        if let Err(why) = result.and_then(|_| check()) {
            let failed = matches!(why.code.as_str(), "invalid" | "timeout");
            announcement = if failed { "failed" } else { "interrupted" };
            if changed {
                waited = Waited::stopped(if failed {
                    Why::new(
                        Code::Invalid,
                        "result announcement failed. Leave the setting as it is",
                    )
                } else {
                    why
                });
            }
        } else {
            announcement = "completed";
        }
    }
    if guide && waited.outcome == End::Changed {
        if let Err(why) = permit(&rules) {
            waited = Waited::stopped(why);
        } else if tokio::time::Instant::now() >= until && prompt.is_some() {
            waited = Waited::stopped(Why::new(Code::Timeout, "the guide expired"));
        }
    }
    let code = if guide && waited.outcome == End::Already {
        ExitCode::from(5)
    } else {
        ExitCode::from(waited.exit_code())
    };
    if as_json {
        if matches!(prompt, Some(ReadySignal::Speech(_))) {
            #[derive(serde::Serialize)]
            struct Spoken<'a> {
                #[serde(flatten)]
                waited: &'a Waited,
                observation: End,
                announcement: &'static str,
            }
            println!(
                "{}",
                json(&Spoken {
                    waited: &waited,
                    observation,
                    announcement
                })?
            );
        } else {
            println!("{}", json(&waited)?);
        }
        return Ok(code);
    }
    if prompt.is_some() {
        let language = language_of_the_reader();
        let line = if lab_off {
            if language == elements::Language::Korean {
                "초점 실험이 꺼져 있거나 상태를 확인할 수 없습니다. 설정은 그대로 두세요."
            } else {
                "The focus lab is off or unavailable. Leave the setting as it is."
            }
        } else if announcement == "failed" {
            if language == elements::Language::Korean {
                "결과 낭독을 마치지 못했습니다. 다시 누르지 마세요."
            } else {
                "Result announcement failed. Do not press again."
            }
        } else if unavailable {
            cue::unavailable(language)
        } else {
            cue::result(&waited, language)
        };
        println!("{line}");
        return Ok(code);
    }
    let why = waited
        .reason
        .map(|why| format!("{} ({})", why.message, why.code));
    let why = why.unwrap_or_default();
    match waited.outcome {
        End::Changed => println!("changed"),
        End::Already => println!("already"),
        End::TimedOut if guide && !why.is_empty() => println!("timed_out: {why}"),
        End::TimedOut => println!(
            "timed_out: no change was noticed in {} s",
            at_most.as_secs()
        ),
        End::Left => println!("left: {why}. It may have changed before"),
        End::Stopped => eprintln!("error: {why}"),
    }
    Ok(code)
}

/// For people. A kind that this version does not know still gets a line.
fn event_line(event: &serde_json::Value) -> String {
    let text = |key: &str| match &event[key] {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    };
    let mut parts = vec![
        text("at").unwrap_or_default(),
        text("type").unwrap_or_default(),
    ];
    parts.extend(text("input").map(|n| format!("#{n}")));
    parts.extend(text("state"));
    parts.extend(text("since_ms").map(|ms| format!("after {ms} ms")));
    parts.extend(text("app"));
    parts.extend(text("reason").map(|why| format!("({why})")));
    parts.join("  ")
}

/// For the runner, which has only simple commands. It does not say which app is
/// in front, so only pausing can be respected here.
pub async fn run_on(mut phone: impl Phone, command: Command) -> Result<()> {
    if let Command::Screen { image: None, .. } = command {
        permit()?;
        for node in phone.read().await? {
            println!("{node}");
        }
        return Ok(());
    }
    let (request, image, _) = request(command)?;
    let unsupported = |what| Err(Error::Unsupported(what, "runner"));
    if request.is_input() && image.is_some() {
        return unsupported("--image with an input");
    }
    permit()?;
    match request {
        Request::Screen => {
            let png = phone.screenshot().await?;
            let file = image.unwrap_or_default();
            if file == Path::new("-") {
                std::io::stdout().write_all(&png)
            } else {
                saved::write_private(&file, &png)
            }
            .map_err(|e| Error::Invalid(format!("cannot save the picture: {e}")))
        }
        Request::Tap {
            x,
            y,
            press: Press::Once,
            capture: None,
            ..
        } => phone.tap(Point::new(x, y)?).await,
        Request::Type {
            text,
            keep_words: false,
            multiline: false,
            paste: false,
            capture: None,
            ..
        } => phone.type_text(&text).await,
        Request::Open { app, .. } => phone.open(&app).await,
        _ => unsupported("this command or option"),
    }
}

fn permit() -> Result<()> {
    Rules::in_folder(saved::folder()?)
        .permit()
        .map(|_| ())
        .map_err(|why| Error::Invalid(why.message))
}

/// The steps of a file, and the line of each. `place` finds what a saved place stands for.
fn batch(
    file: &Path,
    check: bool,
    look: Look,
    place: impl FnMut(&str) -> Result<Spot>,
    zone: impl FnMut(&str) -> Result<Vec<Bounds>>,
) -> Result<(Vec<usize>, Request, Option<PathBuf>)> {
    let steps = script::steps(&read_file(file)?, check, place, zone)?;
    let (lines, steps) = steps.into_iter().unzip();
    let capture = look.capture;
    let request = match check {
        true => Request::CheckRun { steps, capture },
        false => Request::Batch {
            steps,
            capture,
            read: false,
            show: look.image.is_some(),
        },
    };
    Ok((lines, request, look.image))
}

type Asked = (Request, Option<PathBuf>, Out);

/// English for agents and scripts, whose output is no terminal.
fn language_of_the_reader() -> elements::Language {
    if std::io::stdout().is_terminal() {
        language_of_this_computer()
    } else {
        elements::Language::English
    }
}

fn language_of_this_computer() -> elements::Language {
    spoken(setup::words::Language::of_this_computer())
}

/// English unless somebody reads it in a terminal.
fn language_of_a_command() -> elements::Language {
    spoken(terminal::Terminal::of_a_command().language())
}

fn spoken(language: setup::words::Language) -> elements::Language {
    use setup::words::Language;
    match language {
        Language::Korean => elements::Language::Korean,
        Language::English => elements::Language::English,
    }
}

fn request(command: Command) -> Result<Asked> {
    Ok(match command {
        Command::Apps { out } => (Request::Apps, None, out),
        Command::Taps {
            open,
            names,
            read,
            image,
            out,
        } => {
            let most = Limits::default().batch_steps;
            if names.is_empty()
                || names.len() + usize::from(open.is_some()) > most
                || names.iter().any(|name| name.trim().is_empty())
            {
                return Err(Error::Invalid(format!(
                    "give at least one button name and at most {most} steps including --open"
                )));
            }
            let first = open
                .into_iter()
                .map(|app| answer::Move::Open { app, link: None });
            let taps = names.into_iter().map(|name| answer::Move::TapNamed {
                name,
                kind: None,
                press: Press::Once,
            });
            (
                Request::Taps {
                    steps: first.chain(taps).collect(),
                    show: image.is_some(),
                    read,
                },
                image,
                out,
            )
        }
        Command::Screen {
            image: None,
            ids,
            outline,
            section,
            summary,
            speak: _,
            no_speak: _,
            out,
        } => (
            Request::Read {
                json: out.json,
                ids,
                part: match (summary, section) {
                    (Some(language), _) => {
                        Part::Summary(language.unwrap_or_else(language_of_the_reader))
                    }
                    (None, Some(name)) => Part::Section(name),
                    (None, None) if outline => Part::Outline,
                    (None, None) => Part::All,
                },
            },
            None,
            out,
        ),
        Command::Screen { image, out, .. } => (Request::Screen, image, out),
        Command::Choices { goal, out } => (Request::Choices { goal }, None, out),
        Command::Pick {
            choice: (screen, number),
            look,
            goal,
            out,
        } => {
            let request = Request::Pick {
                screen,
                number,
                press: Press::Once,
                look,
                goal,
            };
            (request, None, out)
        }
        Command::Check { out, .. } => (Request::Check { json: out.json }, None, out),
        // Whoever knows the zones has taken it out before.
        Command::Tap { zone: Some(_), .. } => {
            return Err(Error::Invalid("a zone does not work here".into()));
        }
        Command::Tap {
            at,
            y,
            name,
            kind,
            number,
            screen,
            zone: _,
            double,
            hold,
            wait,
            look,
            out,
        } => {
            let press = Press::from_options(double, hold);
            let show = look.image.is_some();
            let request = match (at, y, name) {
                (None, _, name) => Request::TapNamed {
                    named: Named {
                        number: number.map(usize::from),
                        screen,
                        ..Named::chosen(name, kind).map_err(|why| Error::Invalid(why.into()))?
                    },
                    press,
                    wait,
                    show,
                },
                (Some(Target::Across(x)), Some(y), _) => Request::Tap {
                    x,
                    y,
                    press,
                    wait,
                    capture: look.capture,
                    show,
                },
                (Some(Target::Center), None, _) => Request::Tap {
                    x: 0.5,
                    y: 0.5,
                    press,
                    wait,
                    capture: look.capture,
                    show,
                },
                (Some(Target::Place(_) | Target::Beside(..)), None, _) => {
                    return Err(Error::Invalid("a place does not work here".into()));
                }
                _ => {
                    return Err(Error::Invalid(
                        "give two numbers, a place such as @calc.7, or --name".into(),
                    ));
                }
            };
            (request, look.image, out)
        }
        Command::Swipe {
            path,
            time,
            hold,
            screen,
            read,
            zone: _,
            look,
            out,
        } => {
            let path = swipe_path(&path, time, hold)?;
            let show = look.image.is_some();
            let request = match (screen, path) {
                (Some(screen), answer::Path::Way(way)) => Request::SwipeRead {
                    way,
                    screen,
                    show,
                    read,
                },
                (Some(_), _) => {
                    return Err(Error::Invalid(
                        "--screen is only for a swipe up or down. Between two points, a swipe \
                         needs a picture"
                            .into(),
                    ));
                }
                (None, path) => Request::Swipe {
                    path,
                    capture: look.capture,
                    show,
                },
            };
            (request, look.image, out)
        }
        Command::Pinch {
            x,
            y,
            zoom,
            time,
            look,
            out,
        } => (moving(pinch((x, y), zoom, time), &look), look.image, out),
        Command::Rotate {
            x,
            y,
            by,
            time,
            look,
            out,
        } => (moving(rotation((x, y), by, time), &look), look.image, out),
        Command::Focus { name, number, out } => {
            let named = Named {
                name,
                kind: None,
                number: number.map(usize::from),
                screen: None,
            };
            (Request::Focus { named }, None, out)
        }
        Command::Slide {
            name,
            to,
            number,
            out,
        } => {
            let named = Named {
                name,
                kind: None,
                number: number.map(usize::from),
                screen: None,
            };
            (Request::Slide { named, to }, None, out)
        }
        Command::Key { key, look, out } => {
            let request = Request::Key {
                key,
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Type {
            text,
            keyboard,
            screen,
            keep_words,
            multiline,
            paste,
            look,
            out,
        } => {
            let text = if text == "-" { read_text()? } else { text };
            let show = look.image.is_some();
            let request = match screen {
                Some(screen) => Request::TypeRead {
                    text,
                    screen,
                    keep_words,
                    show,
                },
                None => Request::Type {
                    text,
                    keyboard,
                    keep_words,
                    multiline,
                    paste,
                    capture: look.capture,
                    show,
                },
            };
            (request, look.image, out)
        }
        Command::Login {
            entry,
            submit,
            check,
            json,
        } => {
            // Without `--timing`, which would say how long the password is.
            let out = Out {
                json,
                ..Out::default()
            };
            let request = match check {
                true => Request::CheckLogin { entry },
                false => Request::Login { entry, submit },
            };
            (request, None, out)
        }
        Command::Open {
            app,
            link,
            check: false,
            image,
            out,
        } => {
            let show = image.is_some();
            let request = match link {
                Some(link) => Request::Follow { app, link, show },
                None => Request::Open { app, show },
            };
            (request, image, out)
        }
        Command::Home { image, out } => {
            let request = Request::Go {
                to: Go::Home,
                show: image.is_some(),
            };
            (request, image, out)
        }
        Command::Back { image, out } => {
            let request = Request::Go {
                to: Go::Back,
                show: image.is_some(),
            };
            (request, image, out)
        }
        Command::Recents { image, out } => {
            let request = Request::Go {
                to: Go::Recents,
                show: image.is_some(),
            };
            (request, image, out)
        }
        Command::Run {
            file,
            check,
            look,
            out,
            ..
        } => {
            let no_place = |_: &str| Err(Error::Invalid("a place does not work here".into()));
            let no_zone = |_: &str| Err(Error::Invalid("a zone does not work here".into()));
            let (_, request, image) = batch(&file, check, look, no_place, no_zone)?;
            (request, image, out)
        }
        Command::Open { check: true, .. }
        | Command::Devices { .. }
        | Command::Use { .. }
        | Command::Shell
        | Command::Events { .. }
        | Command::State { .. }
        | Command::Wait { .. }
        | Command::Net { .. }
        | Command::Labs { .. }
        | Command::Vault { .. }
        | Command::History { .. }
        | Command::Update { .. }
        | Command::Listening { .. }
        | Command::Alias { .. }
        | Command::Point { .. }
        | Command::Zone { .. }
        | Command::Stats { .. }
        | Command::Forget
        | Command::Do { .. }
        | Command::Runs { .. }
        | Command::Preset { .. }
        | Command::Skill { .. }
        | Command::Note { .. }
        | Command::Grid { .. }
        | Command::Stop
        | Command::Keep => {
            return Err(Error::Invalid("this command does not work here".into()));
        }
    })
}

/// At the limits, the fingers begin or end a fifth of [`WIDE`] apart. The control module
/// takes them down to a tenth of the width.
fn zoom(text: &str) -> std::result::Result<f64, String> {
    let zoom: f64 = text.parse().map_err(|_| "not a number".to_owned())?;
    if (0.2..=5.0).contains(&zoom) && zoom != 1.0 {
        Ok(zoom)
    } else {
        Err("give a number from 0.2 to 5, but not 1".into())
    }
}

fn pinch(around: (f64, f64), zoom: f64, seconds: f64) -> answer::Path {
    let (from, to) = if zoom > 1.0 {
        (WIDE / zoom, WIDE)
    } else {
        (WIDE, WIDE * zoom)
    };
    answer::Path::Two {
        around,
        from,
        to,
        turn: 0.0,
        seconds,
    }
}

fn rotation(around: (f64, f64), by: f64, seconds: f64) -> answer::Path {
    answer::Path::Two {
        around,
        from: WIDE,
        to: WIDE,
        turn: by,
        seconds,
    }
}

fn moving(path: answer::Path, look: &Look) -> Request {
    Request::Swipe {
        path,
        capture: look.capture.clone(),
        show: look.image.is_some(),
    }
}

fn swipe_path(words: &[String], seconds: Option<f64>, hold: Option<f64>) -> Result<answer::Path> {
    let wrong = |text: &str| Error::Invalid(text.into());
    if let [way] = words {
        let way = <Way as clap::ValueEnum>::from_str(way, false)
            .map_err(|_| why::SWIPE_WHERE.error(&[]))?;
        if seconds.is_some() || hold.is_some() {
            return Err(wrong(
                "--time and --hold are only for a swipe between two points",
            ));
        }
        return Ok(answer::Path::Way(way));
    }
    let numbers: Vec<f64> = words.iter().map_while(|word| word.parse().ok()).collect();
    let [x1, y1, x2, y2] = numbers[..] else {
        return Err(wrong("a swipe between two points needs four numbers"));
    };
    Ok(answer::Path::Points {
        from: (x1, y1),
        to: (x2, y2),
        seconds: seconds.unwrap_or(SWIPE_SECONDS),
        hold: hold.unwrap_or(0.0),
    })
}

fn read_file(file: &Path) -> Result<String> {
    if file == Path::new("-") {
        return read_text();
    }
    std::fs::read_to_string(file)
        .map_err(|e| Error::Invalid(format!("cannot read {}: {e}", file.display())))
}

/// A report that `ohand check --save` made.
fn read_report(file: &Path) -> Result<Report> {
    // Far more than any screen needs.
    const MOST: u64 = 16 * 1024 * 1024;
    let broken = |why: String| Error::Invalid(format!("cannot use {}: {why}", file.display()));
    let mut text = String::new();
    std::fs::File::open(file)
        .and_then(|file| file.take(MOST).read_to_string(&mut text))
        .map_err(|e| broken(e.to_string()))?;
    compare::read(&text).map_err(|why| broken(why.plain(Language::English).into()))
}

/// Saves the report in `text`, and says what to print.
fn use_report(
    text: &str,
    save: Option<&Path>,
    before: Option<Report>,
    json: bool,
) -> Result<String> {
    let unlike = |why: Unlike| {
        let why = why.plain(Language::English);
        Error::Invalid(format!("nothing was compared: {why}"))
    };
    let now = compare::read(text).map_err(unlike)?;
    if let Some(file) = save {
        if !now.complete {
            return Err(Error::Invalid(
                "nothing was saved, because part of the screen did not arrive. Try again".into(),
            ));
        }
        let format = Format::of(file.extension().and_then(|ending| ending.to_str()));
        let content = match format {
            Format::Json => text.to_owned(),
            _ => now.file(format, Language::English),
        };
        saved::write_new(file, content.as_bytes())
            .map_err(|e| Error::Invalid(format!("cannot save {}: {e}", file.display())))?;
    }
    Ok(match before {
        Some(before) => {
            let compared = compare::compare(before, now).map_err(|why| match save {
                Some(file) => {
                    let saved = format!("The new report was saved in {}", file.display());
                    Error::Invalid(format!("{}. {saved}", unlike(why)))
                }
                None => unlike(why),
            })?;
            if json {
                compared.json()
            } else {
                compared.plain(Language::English)
            }
        }
        None if json => text.to_owned(),
        None => now.plain(Language::English),
    })
}

/// Without the line break that `echo` and most editors add at the end.
fn read_text() -> Result<String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| Error::Invalid(format!("cannot read the text: {e}")))?;
    let end = text.strip_suffix('\n').unwrap_or(&text);
    Ok(end.strip_suffix('\r').unwrap_or(end).to_owned())
}

pub fn json(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::Invalid(e.to_string()))
}

fn answer_json(answer: &Answer, timing: bool) -> Result<serde_json::Value> {
    let mut value = serde_json::to_value(answer).map_err(|e| Error::Invalid(e.to_string()))?;
    if !timing && let Some(fields) = value.as_object_mut() {
        // Strip the entire closed diagnostic vocabulary, including future additions.
        if let Some(skips) = serde_json::json!(answer.skips).as_object() {
            for name in skips.keys() {
                fields.remove(name);
            }
        }
    }
    Ok(value)
}

#[test]
fn device27_diagnostics_are_only_visible_with_timing() {
    use crate::control::UnclearKind;
    let mut answer = Answer::new(answer::Ending::Failed, None);
    let plain = answer_json(&answer, false).unwrap().to_string();
    answer.skips.display_why = Some(crate::control::DisplayWhy::KeypadChanged);
    answer.skips.permit_why = Some(crate::control::PermitWhy::DeadlineDynamic);
    answer.skips.row_why = Some(crate::control::RowWhy::LaunchMoving);
    answer.skips.video_skip = Some(crate::control::VideoSkip::RtcpOctets);
    answer.skips.stop_kind = Some(crate::control::StopKind::DispatchEpoch);
    answer.skips.stop_stage = Some(crate::control::StopStage::PreDown);
    answer.skips.broken_by = Some(crate::control::Break::Gap);
    answer.skips.read_again = Some(true);
    answer.skips.result_again = Some(false);
    answer.skips.broken_how = Some(crate::control::BreakHow::Suspended);
    answer.skips.broken_ms = Some(-12);
    answer.skips.broken_settled = Some(true);
    answer.skips.broken_then = Some(crate::control::BreakThen::None);
    answer.skips.after_result = Some(crate::control::AfterResult::Unknown);
    answer.skips.after_unknown = Some(crate::control::UnknownWhy::NoDisplay);
    let part = crate::control::PartDiff {
        max: 16,
        faint: 7,
        strong: 1,
    };
    let pad = crate::control::PadTrace {
        last: Some(crate::control::PadDiff {
            keys: 2,
            strong_keys: 1,
            on_keys: part,
            above: part,
            between: part,
            below: part,
        }),
        fades: Some(true),
        waited_ms: Some(300),
        end: Some(crate::control::ClearEnd::Moving),
        ..Default::default()
    };
    answer.skips.pad_saved = Some(pad);
    answer.skips.pad_settle = Some(pad);
    answer.skips.pad_clear = Some(pad);
    answer.skips.repeat_why = Some(crate::control::RepeatWhy::NoPicture);
    answer.skips.pad_gone = Some(crate::control::PadGone::ClearTimeout);
    answer.skips.pad_file = Some(crate::control::PadFile::SizeOnly);
    answer.skips.launch = Some(crate::control::LaunchTrace {
        stop: Some(crate::control::LaunchStop::TimeLimit),
        waited_for: Some(crate::control::LaunchWait::Picture),
        ..Default::default()
    });
    answer.skips.map = Some(crate::control::MapTrace {
        kept: Some(crate::control::MapKept::WithPicture),
        unused: Some(crate::control::MapUnused::Late),
        primed_ms: Some(120),
        stop: Some(crate::control::MapStop::Differs),
        differs: Some(crate::control::MapDiffers {
            place: true,
            moved_clear: Some(crate::control::Moved {
                count: 1,
                tenths: 25,
            }),
            ..Default::default()
        }),
    });
    answer.skips.unsure = Some(crate::control::UnsureTrace {
        why: crate::control::UnsureWhy::Moved,
        moved_ms: Some(40),
        key_ms: Some(-15),
        key_by: Some(crate::control::KeyBy::Tap),
    });
    answer.skips.unsure_again = answer.skips.unsure;
    answer.skips.result_unread = Some(crate::control::ResultUnread::NotStill);
    for (kind, code) in [
        (UnclearKind::NoMarker, "no_marker"),
        (UnclearKind::MultiApp, "multi_app"),
        (UnclearKind::MultiNonapp, "multi_nonapp"),
        (UnclearKind::MultiUnknownKind, "multi_unknown_kind"),
    ] {
        answer.skips.unclear_kind = Some(kind);
        let with = answer_json(&answer, true).unwrap();
        let without = answer_json(&answer, false).unwrap();
        assert_eq!(with["display_why"], "keypad_changed");
        assert_eq!(with["permit_why"], "deadline_dynamic");
        assert_eq!(with["row_why"], "launch_moving");
        assert_eq!(without.to_string(), plain);
        assert_eq!(with["video_skip"], "rtcp_octets");
        assert_eq!(with["unclear_kind"], code);
        assert_eq!(with["stop_kind"], "dispatch_epoch");
        assert_eq!(with["stop_stage"], "pre_down");
        assert_eq!(with["broken_by"], "gap");
        assert_eq!(with["read_again"], true);
        assert_eq!(with["result_again"], false);
        assert_eq!(with["broken_how"], "suspended");
        assert_eq!(with["broken_ms"], -12);
        assert_eq!(with["broken_settled"], true);
        assert_eq!(with["broken_then"], "none");
        assert_eq!(with["after_result"], "unknown");
        assert_eq!(with["after_unknown"], "no_display");
        let part = serde_json::json!({"max": 16, "faint": 7, "strong": 1});
        let pad = serde_json::json!({"fades": true, "waited_ms": 300, "end": "moving",
            "last": {"keys": 2, "strong_keys": 1, "on_keys": part, "above": part,
                "between": part, "below": part}});
        for name in ["pad_saved", "pad_settle", "pad_clear"] {
            assert_eq!(with[name], pad);
        }
        assert_eq!(with["repeat_why"], "no_picture");
        assert_eq!(with["pad_gone"], "clear_timeout");
        assert_eq!(with["pad_file"], "size_only");
        assert_eq!(with["launch"]["stop"], "time_limit");
        assert_eq!(with["launch"]["waited_for"], "picture");
        let map = serde_json::json!({"kept": "with_picture", "unused": "late",
            "primed_ms": 120, "stop": "differs",
            "differs": {"place": true, "moved_clear": {"count": 1, "tenths": 25}}});
        assert_eq!(with["map"], map);
        let unsure = serde_json::json!({"why": "moved", "moved_ms": 40,
            "key_ms": -15, "key_by": "tap"});
        assert_eq!(with["unsure"], unsure);
        assert_eq!(with["unsure_again"], unsure);
        assert_eq!(with["result_unread"], "not_still");
        for name in [
            "video_skip",
            "unclear_kind",
            "stop_kind",
            "stop_stage",
            "broken_by",
            "read_again",
            "result_again",
            "broken_how",
            "broken_ms",
            "broken_settled",
            "broken_then",
            "after_result",
            "pad_saved",
            "pad_settle",
            "pad_clear",
            "repeat_why",
            "pad_gone",
            "pad_file",
            "launch",
            "map",
            "unsure",
            "unsure_again",
            "result_unread",
        ] {
            assert!(without.get(name).is_none());
        }
    }
}

/// Prints an answer and says how the program ends.
fn present(answer: &Answer, image: Option<&Path>, out: Out, began: Instant) -> Result<ExitCode> {
    let to_stdout = image == Some(Path::new("-"));
    let mut lost = None;
    if let (Some(png), Some(file)) = (&answer.png, image) {
        let saved = if to_stdout {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(png).and_then(|()| stdout.flush())
        } else {
            saved::write_private(file, png)
        };
        lost = saved.err();
    } else if let Some(file) = image
        && !to_stdout
        && answer.outcome != Ending::NotSent
        && forget_picture(file)
    {
        eprintln!("The old picture was removed, because it does not show the screen any more.");
    }
    let read = answer.text.as_ref().filter(|text| !text.is_empty());
    let text = if let Some(text) = read {
        text.trim_end().to_owned()
    } else if out.json {
        let mut value = answer_json(answer, out.timing)?;
        if let Some(next) = next_of(answer) {
            value["next"] = next.into();
        }
        value.to_string()
    } else {
        let language = Terminal::of_a_command().language();
        let told = told_in(answer, language);
        match &told.check {
            Some(check) => describe_check(check, &told, language),
            None => describe(&told),
        }
    };
    // Standard output belongs to the picture then.
    if to_stdout {
        let _ = writeln!(std::io::stderr(), "{text}");
    } else {
        // Losing the reader cannot change what reached the iPhone.
        let _ = writeln!(std::io::stdout(), "{text}");
    }
    if out.timing {
        show_timing(answer, began);
    }
    if let Some(count) = answer.repeated.filter(|_| !out.json) {
        let words = Words::with(Line::TaskRepeated, count.to_string());
        eprintln!("{}", Terminal::of_a_command().text(&words));
    }
    if let Some(e) = lost {
        eprintln!("error: the picture could not be saved: {e}");
        // An input that went out stays sent, so that nobody repeats it.
        if !to_stdout && answer.outcome == Ending::Ok {
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::from(answer.outcome.exit_code()))
}

fn next_of(answer: &Answer) -> Option<String> {
    // A check opened nothing. Advice to leave or open an app would be a new action.
    if answer.check.is_some()
        && let Some(why) = &answer.reason
        && (why.code == Code::Protected.as_str() || why.code == Code::LinkNotAllowed.as_str())
    {
        return None;
    }
    if let Some(recovery) = &answer.recovery {
        return Some(match recovery.korean {
            true => "입력을 더 보내기 전에 `ohand screen`으로 결과를 확인하세요.".into(),
            false => {
                "Run `ohand screen` and verify what happened before sending any more input.".into()
            }
        });
    }
    if answer.screen.is_some() && answer.outcome == Ending::NotSent {
        return Some(reason::CHOOSE_AGAIN.into());
    }
    if answer.list.is_some() && answer.outcome == Ending::NotSent {
        return Some(reason::PICK_AGAIN.into());
    }
    let next = reason::next_for(answer.outcome, answer.reason.as_ref())?;
    // Cells only count in a picture with a grid.
    Some(match answer.grid {
        Some(_) => next.replace("`ohand screen ", "`ohand grid screen "),
        None => next.into(),
    })
}

/// Someone could take an old picture for the result, and repeat what they did.
/// Only removes a picture, because a mistyped name may be another file.
fn forget_picture(file: &Path) -> bool {
    let mut start = [0; 8];
    let is_picture = std::fs::File::open(file)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut start))
        .is_ok_and(|()| start == *b"\x89PNG\r\n\x1a\n");
    is_picture && std::fs::remove_file(file).is_ok()
}

/// Translate reasons and recovery guidance. Machine-readable codes stay the same.
fn told_in(answer: &Answer, language: setup::words::Language) -> Answer {
    let mut answer = answer.clone();
    if language != setup::words::Language::Korean {
        return answer;
    }
    if let Some(recovery) = &mut answer.recovery {
        recovery.korean = true;
        recovery.advice =
            "같은 단계를 다시 실행하지 마세요. 화면이 바뀌어도 성공 여부는 알 수 없습니다.".into();
    }
    let mut texts: Vec<_> = answer
        .reason
        .iter_mut()
        .map(|why| &mut why.message)
        .collect();
    if let Some(check) = &mut answer.check {
        texts.extend(check.problems.iter_mut().map(|p| &mut p.why.message));
        texts.extend(check.not_checked.iter_mut().map(|n| &mut n.message));
    }
    for text in texts {
        if let Some(korean) = why::in_korean(text) {
            *text = korean;
        }
    }
    answer
}

/// A line for each problem, and one for steps in a row that nobody could check for the same
/// reason. It never says that the steps will work.
fn describe_check(check: &Checked, answer: &Answer, language: setup::words::Language) -> String {
    use setup::words::Language;
    let is_korean = language == Language::Korean;
    let gap = plain::gap();
    let count = check.problems.len();
    let mut text = match (count, is_korean) {
        (0, true) => format!("ok{gap}지금 알 수 있는 문제는 없습니다. 아무것도 보내지 않았습니다."),
        (0, false) => format!("ok{gap}no problem is known now, and nothing was sent"),
        (_, true) => format!("failed{gap}문제가 있는 단계: {count}개. 아무것도 보내지 않았습니다."),
        (1, false) => format!("failed{gap}1 step has a problem, and nothing was sent"),
        (_, false) => format!("failed{gap}{count} steps have a problem, and nothing was sent"),
    };
    let place = |from: (usize, Option<usize>), to: (usize, Option<usize>)| {
        let numbers = |a: usize, b: usize| match a == b {
            true => a.to_string(),
            false => format!("{a}-{b}"),
        };
        let steps = numbers(from.0, to.0);
        let lines = from.1.zip(to.1).map(|(a, b)| numbers(a, b));
        match (lines, is_korean) {
            (Some(lines), true) => format!("{steps}단계({lines}번째 줄)"),
            (None, true) => format!("{steps}단계"),
            (Some(lines), false) => format!("step {steps} (line {lines})"),
            (None, false) => format!("step {steps}"),
        }
    };
    for Problem { step, line, why } in &check.problems {
        let at = place((*step, *line), (*step, *line));
        text += &format!("\n{at}: {}: {}", why.code, why.message);
    }
    let same = |a: &Unchecked, b: &Unchecked| {
        let follows = a.step.zip(b.step).is_some_and(|(a, b)| a + 1 == b);
        follows && a.message == b.message
    };
    for row in check.not_checked.chunk_by(same) {
        let (first, last) = (&row[0], &row[row.len() - 1]);
        let at = first.step.zip(last.step);
        let at = at.map(|(a, b)| format!(", {}", place((a, first.line), (b, last.line))));
        let not_checked = if is_korean {
            "확인하지 못함"
        } else {
            "not checked"
        };
        text += &format!(
            "\n{not_checked}{}: {}",
            at.unwrap_or_default(),
            first.message
        );
    }
    if let Some(next) = next_of(answer) {
        text += &format!("\nNext: {}", cause::by_line(&next));
    }
    text += match is_korean {
        true => "\n실제로 할 때는 처음부터 모두 다시 확인합니다.",
        false => "\nThis is no promise. The real command checks everything again.",
    };
    text
}

pub(crate) fn describe(answer: &Answer) -> String {
    if let Some(apps) = &answer.apps {
        let lines = apps
            .iter()
            .map(|a| format!("{}{}{}", a.bundle_id, plain::gap(), a.name));
        return lines.collect::<Vec<_>>().join("\n");
    }
    let gap = plain::gap();
    let mut text = match answer.outcome {
        Ending::Ok if answer.list.is_some() => "",
        Ending::Ok => "ok",
        Ending::Failed => "failed",
        Ending::Sent => "sent",
        Ending::NotSent => "not_sent",
        Ending::Unknown => "unknown",
        Ending::Partial => "partial",
    }
    .to_owned();
    let korean = answer.recovery.as_ref().is_some_and(|r| r.korean);
    if let Some(done) = answer.done {
        if korean {
            text += &format!("{gap}완료한 단계 수 {done}");
        } else {
            text += &format!("{gap}steps done: {done}");
        }
    }
    if let Some(recovery) = &answer.recovery
        && korean
    {
        let delivery = match recovery.delivery {
            answer::Delivery::Sent => "탭을 보냈습니다.",
            answer::Delivery::Uncertain => "입력이 전송됐는지 알 수 없습니다.",
        };
        let screen = match recovery.screen {
            answer::Comparison::Changed => "화면이 바뀌었습니다.",
            answer::Comparison::NoChangeSeen => "화면 변화를 관찰하지 못했습니다.",
            answer::Comparison::NotCompared => "화면을 비교할 수 없습니다.",
        };
        text += &format!(
            "{gap}{}단계 결과 미확정. {delivery} {screen}",
            recovery.step
        );
        if recovery.more_uncertain > 0 {
            text += &format!(
                "{gap}이후 탭 {}회도 결과를 알 수 없습니다.",
                recovery.more_uncertain
            );
        }
        text += &format!("{gap}{}", recovery.advice);
    } else if let Some(recovery) = &answer.recovery {
        let delivery = match recovery.delivery {
            answer::Delivery::Sent => "the tap was sent",
            answer::Delivery::Uncertain => "the input may have been sent",
        };
        let screen = match recovery.screen {
            answer::Comparison::Changed => "the screen changed",
            answer::Comparison::NoChangeSeen => "no screen change was noticed",
            answer::Comparison::NotCompared => "the screen could not be compared",
        };
        text += &format!("{gap}step {}: {delivery}, {screen}", recovery.step);
        if recovery.more_uncertain > 0 {
            text += &format!(
                "{gap}later taps also uncertain: {}",
                recovery.more_uncertain
            );
        }
        text += &format!("{gap}{}", recovery.advice);
    }
    match answer.state {
        Some(Noticed::Seen) => text += &format!("{gap}the screen changed"),
        Some(Noticed::NoChange) => text += &format!("{gap}no change was noticed"),
        None => {}
    }
    if let Some(value) = answer.value {
        text += &format!("{gap}value: {value}%");
    }
    if let Some(app) = &answer.app
        && answer.list.is_none()
    {
        text += &format!("{gap}app: {app}");
    }
    if let Some(capture) = &answer.capture {
        text += &format!("{gap}capture: {capture}");
    }
    if let Some(answer::Size { columns, rows }) = answer.grid {
        text += &format!("{gap}grid: {columns} x {rows}");
    }
    if let Some(why) = &answer.reason {
        text += &format!("{gap}{}: {}", why.code, why.message);
    }
    if !answer.labs.is_empty() {
        text += &format!("{gap}labs: {}", answer.labs.join(", "));
    }
    if let Some(name) = &answer.found_by_sound {
        text += &format!("{gap}found by sound: {name}");
    }
    if let Some(next) = next_of(answer) {
        if korean {
            text += &format!("\n{next}");
        } else {
            text += &format!("\nNext: {}", cause::by_line(&next));
        }
    }
    if let Some(screen) = &answer.screen {
        text += &format!("\nThe screen now: {}", screen.trim_end());
    }
    if let Some(list) = &answer.list {
        let list = list.text(
            "`ohand screen`",
            "`ohand tap --name`, or `--type` for a field without a name",
        );
        if !text.is_empty() {
            text.push('\n');
        }
        text += list.trim_end();
    }
    text
}

fn show_timing(answer: &Answer, began: Instant) {
    let gap = plain::gap();
    if answer.skips != calls::Skips::default() {
        eprintln!("{}", serde_json::json!(answer.skips));
    }
    for step in &answer.timing {
        eprintln!("{} ms{gap}{}", plain::right(step.ms, 8), step.step);
    }
    show_total(began);
    if !answer.calls.is_empty() {
        eprintln!("Calls to the iPhone, which can overlap:");
    }
    for call in &answer.calls {
        let ms = plain::right(call.ms, 8);
        eprintln!("{ms} ms{gap}{}, from {} ms", call.call, call.at_ms);
    }
}

fn show_total(began: Instant) {
    let ms = plain::right(began.elapsed().as_millis(), 8);
    eprintln!("{ms} ms{}total", plain::gap());
}

#[cfg(test)]
mod tests {
    use super::{setup::words::Language, *};

    #[test]
    fn the_shell_keeps_standard_input_for_its_own_lines() {
        let vault = |action| Command::Vault { action }.reads_input();
        assert!(vault(VaultAction::Share {
            app: "com.example.app".into(),
        }));
        assert!(!vault(VaultAction::List));
        let update = |action| Command::Update { action }.reads_input();
        assert!(update(None));
        assert!(!update(Some(UpdateAction::On)));
        assert!(!update(Some(UpdateAction::Off)));
    }

    #[test]
    fn only_a_single_named_tap_defaults_to_sent() {
        use clap::Parser;
        #[derive(Parser)]
        struct Args {
            #[command(subcommand)]
            command: Command,
        }
        for (args, expected) in [
            ("--name Open", Wait::Sent),
            ("--name Open --wait seen", Wait::Seen),
            ("--name Open --screen old", Wait::Seen),
            ("--name Open --double", Wait::Seen),
            ("--name Open --hold 2", Wait::Seen),
            ("0.5 0.5", Wait::Seen),
        ] {
            let args =
                Args::parse_from(["ohand", "tap"].into_iter().chain(args.split_whitespace()));
            let Command::Tap { wait, .. } = args.command else {
                unreachable!()
            };
            assert_eq!(wait, expected);
        }
    }

    #[test]
    fn a_sent_tap_can_still_have_an_unknown_result() {
        use crate::control::{Change, Front, StoppedTap};
        for (change, label, korean) in [
            (Change::Changed, "changed", "화면이 바뀌었습니다."),
            (
                Change::Same,
                "no_change_seen",
                "화면 변화를 관찰하지 못했습니다.",
            ),
            (
                Change::NotCompared,
                "not_compared",
                "화면을 비교할 수 없습니다.",
            ),
        ] {
            let tap = StoppedTap {
                sent: true,
                screen: Some((Front::App("com.example.private".into()), change)),
            };
            let mut result = Answer::new(Ending::Unknown, None);
            result.recovery = Some(answer::Recovery::new(2, 0, Some(&tap)));
            let plain = describe(&result);
            assert!(plain.contains("step 3: the tap was sent"));
            assert!(plain.contains("does not prove success"));
            assert!(!plain.contains("--image"));
            let told = told_in(&result, Language::Korean);
            let translated = describe(&told);
            assert!(translated.contains("3단계 결과 미확정. 탭을 보냈습니다."));
            assert!(translated.contains(korean));
            assert!(translated.contains("다시 실행하지 마세요"));
            assert!(translated.contains("성공 여부는 알 수 없습니다"));
            assert!(translated.contains("`ohand screen`으로 결과를 확인하세요"));
            assert!(!translated.contains("Next:"));
            let wire = serde_json::to_value(told).unwrap();
            assert_eq!(wire["recovery"]["screen"], label);
            assert!(wire["recovery"].get("korean").is_none());
            let json = serde_json::to_value(&result).unwrap();
            assert_eq!(json["outcome"], "unknown");
            assert_eq!(json["recovery"]["screen"], label);
            assert_eq!(json["recovery"]["delivery"], "sent");
            assert!(!json.to_string().contains("com.example.private"));
        }
    }

    #[test]
    fn uncertain_delivery_and_later_taps_are_explained_in_korean() {
        let reason = Why::from(&crate::control::Reason::SecondTapUnsafe);
        let mut answer = Answer::new(Ending::Unknown, Some(reason));
        answer.done = Some(1);
        answer.recovery = Some(answer::Recovery::new(1, 2, None));
        let translated = describe(&told_in(&answer, Language::Korean));
        for part in [
            "완료한 단계 수 1",
            "2단계 결과 미확정. 입력이 전송됐는지 알 수 없습니다.",
            "이후 탭 2회도 결과를 알 수 없습니다.",
            "두 번째 탭을 보류했습니다.",
            "같은 단계를 다시 실행하지 마세요.",
        ] {
            assert!(translated.contains(part), "{translated}");
        }
        assert!(!translated.contains("try again"));
    }

    #[test]
    fn a_check_is_told_line_by_line_and_promises_nothing() {
        let later = crate::control::Unsure::Later.as_str();
        let unchecked = |step, message: &str| Unchecked {
            step: Some(step),
            line: None,
            message: message.into(),
        };
        let mut check = Checked {
            problems: vec![Problem {
                step: 1,
                line: None,
                why: Why::new(Code::Protected, "the owner protects that app"),
            }],
            not_checked: vec![
                unchecked(2, later),
                unchecked(3, later),
                unchecked(4, "a check takes no picture"),
                unchecked(6, later),
            ],
        };
        check.in_lines(&[1, 3, 4, 5, 6, 9]);
        let told = |check: &Checked, language| {
            let answer = Answer::checked(check.clone());
            let told = told_in(&answer, language);
            describe_check(told.check.as_ref().unwrap(), &told, language)
        };
        let english = told(&check, Language::English);
        println!("{english}");
        for line in [
            "1 step has a problem, and nothing was sent",
            "step 1 (line 1): protected: the owner protects that app",
            "not checked, step 2-3 (line 3-4): an earlier step changes the screen first",
            "not checked, step 4 (line 5): a check takes no picture",
            "not checked, step 6 (line 9): an earlier step changes the screen first",
            "This is no promise. The real command checks everything again.",
        ] {
            assert!(english.contains(line), "{line}");
        }
        let korean = told(&check, Language::Korean);
        println!("{korean}");
        assert!(korean.contains("2-3단계(3-4번째 줄): 앞 단계가 먼저 화면을 바꿉니다."));
        assert!(!korean.contains(later), "{korean}");
        check.problems.clear();
        let good = told(&check, Language::English);
        assert!(good.starts_with("ok"), "{good}");
        assert!(good.contains("no problem is known now, and nothing was sent"));
        assert!(!good.contains("Next:"), "{good}");
    }
}
