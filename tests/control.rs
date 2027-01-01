//! Runs the control rules against a fake phone. Time is paused, so waits cost nothing.

#[macro_use]
#[path = "common/wait.rs"]
mod wait;

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use orchardhand::{
    control::{
        App, Asking, Basis, Batch, BatchReport, Button, Change, Changes, Condition, Connect,
        Control, Device, Direction, Expect, Fault, Field, Fingers, Front, FrontLog, Fronts, Gate,
        Gesture, Go, Halt, HandOver, Heard, Input, Key, KeyPress, Launch, Limits, Link, Listing,
        Look, Method, Moves, Naming, Next, Outcome, Picker, Press, Reading, Reason, Report, Say,
        Scene, Scroll, ShotId, SlideRead, Step, Swipe, SwipeRead, Tap, TapRead, Target, Touch,
        TreeReading, Turning, Type, TypeRead, Unpicked, Unsure, Wait,
        event::{Event as Told, Events, Evidence, Kind as EventKind, State},
        keys::{self, Layout, Verdict},
        screen::{Element, Frame, Kind, RawScreen, Selector},
        tree::{self, Aim, Orientation, Overlap, RawElement, RawTree, Read, Tree, Unread},
    },
    elements::{self, Named, Wanted},
    phone::Point,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

const STILL: Scene = Scene {
    is_still: true,
    changed: None,
    settled: None,
};
const APP: &str = "com.example.notes";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n....IEND\xAE\x42\x60\x82";

fn still_png() -> Vec<u8> {
    let mut png = Vec::new();
    let mut writer = png::Encoder::new(&mut png, 4, 8).write_header().unwrap();
    writer.write_image_data(&[0; 32]).unwrap();
    writer.finish().unwrap();
    png
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    Down,
    Move,
    Up,
    Key(u8, bool),
    Button(Button, bool),
    Paste,
}

#[derive(Clone, Copy, PartialEq)]
enum Break {
    Lose,
    Hang,
    Refuse,
    /// Nobody is there to answer any more.
    Panic,
}

type Then = fn(&mut Phone);

/// One call can take the same time whether it returns a tree or no data.
struct SlowRead {
    number: usize,
    quick: bool,
    elapsed: Duration,
    no_data: bool,
}

struct Phone {
    connected_at: Vec<Instant>,
    /// Answers to the next connections. When empty, connecting works.
    refusals: VecDeque<bool>,
    refuse_all: bool,
    /// Connecting waits this long for the owner.
    unlock_wait: Option<Duration>,

    front: Front,
    front_delay: Duration,
    /// Questions that arrive before then are answered with this app.
    lags: Option<(Front, Instant)>,
    /// How often it was asked what is in front.
    questions: usize,
    monitor_checks: usize,
    monitor_delay: Duration,
    release_checks: Vec<usize>,
    release_stalled: bool,
    check_release_delay: Duration,
    ask_lock_delay: Duration,
    /// The phone tells on its own what is in front.
    heard: Option<Publisher>,
    revision_delay: Option<Duration>,
    down_yields: usize,
    closed_fronts: Option<Fronts>,
    /// Front becomes this once a finger lifts.
    front_after_touch: Option<Front>,
    /// What happens once this many fingers have lifted.
    after_touches: Option<(usize, Then)>,

    elements: Vec<Element>,
    readable: bool,
    covered: Option<bool>,
    read_delay: Duration,
    reads: usize,
    during_read: Option<Then>,
    /// Rows move up by this much with each swipe.
    swipe_moves: f64,
    /// Each moment of several fingers.
    fingers: Vec<Fingers>,
    /// What reading the screen as text gives, and what happens meanwhile.
    tree: Result<RawTree, Unread>,
    trees_read: usize,
    tree_requests: usize,
    identifiers: Vec<Vec<u8>>,
    identifier: Option<&'static str>,
    during_identifier: Option<Then>,
    /// The iPhone starts AX before the caller awaits keyboard preparation.
    eager_tree: bool,
    /// A full AX response can arrive without any identifiers.
    omit_ids_at: Option<usize>,
    slow_read: Option<SlowRead>,
    /// On so many connections from now on, the first reading never ends.
    endless: usize,
    /// It did not on this connection.
    is_stuck: bool,
    during_tree: Option<Then>,
    during_second_tree: Option<Then>,
    /// At this one, counted from 1.
    during_later_tree: Option<(usize, Then)>,
    /// The keyboard that the screen shows as text, unless ours is connected.
    keyboard: Option<Layout>,
    /// The keyboard comes with its frame and the words it suggests, as on a real iPhone.
    has_board: bool,
    /// Caps Lock changes the keyboard. Else it locks the capitals.
    caps_switches: bool,
    caps_locked: bool,
    /// Letting go of Caps Lock takes this long.
    caps_late: Duration,
    /// When it was pressed last. A Shift too soon after it locks the capitals.
    caps_at: Option<Instant>,
    /// So many presses of Caps Lock do nothing.
    caps_lost: usize,
    /// A field that the text of the screen shows, with what the keys wrote into it.
    page: Option<Page>,
    /// The one that comes with [`show_page`], and what happens right after.
    next_page: Option<(Page, Then)>,
    /// Fields that get the keyboard when they are tapped, with what they hold.
    form: Vec<(&'static str, String)>,
    /// The keyboard on the screen moves them up by this much.
    form_rises: f64,
    /// Like the address bar of Safari: the keyboard also moves and narrows the field that
    /// gets it, and hiding it for ours does so once more.
    form_narrows: bool,
    /// The one of them that is in `page`.
    in_form: Option<usize>,
    /// Where the finger went down.
    finger: Point,
    downs: Vec<Point>,
    /// What happens whenever the phone gets ready for input, one each time.
    at_arm: VecDeque<Then>,
    during_clipboard: Option<Then>,
    /// The control module ends while it gets ready or opens an app.
    dies: bool,
    /// How often everything in the connection was ended, and how long that takes.
    cleared: usize,
    clear_delay: Duration,
    finished: bool,
    restless: bool,
    /// This comes to the front with the first key.
    front_after_keys: Option<Front>,
    /// The focused field holds this once a key other than a modifier is let go.
    field_after_keys: Option<String>,
    /// What the phone reports on releasing the final key of this text.
    after_typing: Option<(&'static str, Then)>,

    events: Vec<Event>,
    /// When each event came.
    times: Vec<Instant>,
    armed: bool,
    /// Our keyboard is connected, which hides the one on the screen.
    has_keys: bool,
    times_armed: usize,
    focus_requests: Vec<Vec<u8>>,
    /// How often only the keyboard was let go.
    unplugged: usize,
    /// What was told to whoever measures the calls.
    notes: Vec<String>,
    /// Letting go of only the keyboard does not work.
    keeps_keys: bool,
    /// How many events had come by the time of each release.
    released_after: Vec<usize>,
    release_delay: Duration,
    orientation_requests: usize,
    orientation_open: Duration,
    orientation_delay: Duration,
    during_orientation: Option<Then>,
    /// Getting ready takes this long.
    arm_delay: Duration,
    emoji_keyboard: bool,
    /// Tells when the screen changes, this long after a finger lifts.
    stream: Option<Arc<watch::Sender<Scene>>>,
    lock_checks: usize,
    cold_decoder: bool,
    tap_frame: Option<fn(&Phone) -> orchardhand::control::TapFrame>,
    on_frame_request: Option<Then>,
    video_since: Option<Instant>,
    video_until: Option<Instant>,
    change_delay: Option<Duration>,
    /// The stream may miss small changes.
    flickers: bool,
    /// More changes of the screen: from when to when, in milliseconds after an event.
    moves: Vec<(Event, u64, u64)>,
    /// Taking a picture takes this long. It shows the screen as it was at the end.
    picture_delay: Duration,
    pictured: Vec<Instant>,
    /// What to do instead of taking the event with this number.
    broken: Option<(usize, Break)>,
    /// Touches and keys get no answer at all.
    deaf: bool,
    /// The next question about the app in front loses the connection.
    front_lost: bool,
    image: Vec<u8>,
    captures: usize,
    /// Control said that it works, and an input came while it had not.
    works: bool,
    unannounced: usize,
    /// What happens right before the next picture is taken.
    before_picture: Option<Then>,
    apps: Vec<App>,
    /// Reading the list of apps takes this long.
    list_delay: Duration,
    /// How many such readings began, came to their end, and were cut off.
    lists: [usize; 3],
    /// Listing and opening apps gets no answer.
    apps_silent: bool,
    /// Happens at the next connection.
    at_connect: Option<Then>,
    launched: Vec<String>,
    launch_works: bool,
    on_launch: Option<Then>,
    launch_reply_delay: Duration,
    /// An app comes to the front this long after it was opened.
    launch_delay: Duration,
    /// The app switcher is open. The app from before still counts as in front.
    switcher: bool,
    under_switcher: Front,
}

type Shared = Arc<Mutex<Phone>>;

struct Fake(Shared);
struct Line(Shared);

/// A list of apps on its way. Counts whether it came to its end.
struct Reads(Shared, bool);

impl Drop for Reads {
    fn drop(&mut self) {
        self.0.lock().unwrap().lists[if self.1 { 1 } else { 2 }] += 1;
    }
}

impl Connect for Fake {
    type Device = Line;

    async fn connect(&mut self, say: Say<'_>) -> Result<Line, Fault> {
        let wait = self.0.lock().unwrap().unlock_wait.take();
        if let Some(wait) = wait {
            say("unlock it");
            sleep(wait).await;
        }
        let mut p = self.0.lock().unwrap();
        p.connected_at.push(Instant::now());
        if let Some(check) = p.at_connect.take() {
            check(&mut p);
        }
        if p.refuse_all || p.refusals.pop_front().unwrap_or(false) {
            return Err(Fault::Failed("refused".into()));
        }
        p.is_stuck = false;
        Ok(Line(self.0.clone()))
    }
}

impl Line {
    fn may_die(&self) {
        let dies = self.0.lock().unwrap().dies;
        assert!(!dies, "on purpose");
    }

    async fn take(&self, event: Event) -> Result<(), Fault> {
        let action = {
            let mut p = self.0.lock().unwrap();
            p.unannounced += usize::from(!p.works);
            let n = p.events.len();
            let action = p.broken.filter(|(at, _)| *at == n).map(|(_, b)| b);
            let action = action.or(p.deaf.then_some(Break::Hang));
            if action.is_some() {
                p.broken = None;
            } else {
                p.apply(event);
            }
            action
        };
        match action {
            None => Ok(()),
            Some(Break::Lose) => Err(Fault::Lost("cut".into())),
            Some(Break::Refuse) => Err(Fault::Failed("no".into())),
            Some(Break::Hang) => std::future::pending().await,
            Some(Break::Panic) => panic!("on purpose"),
        }
    }
}

impl Phone {
    fn apply(&mut self, event: Event) {
        self.events.push(event);
        self.times.push(Instant::now());
        for &(_, from, to) in self.moves.iter().filter(|(on, ..)| *on == event) {
            let stream = self.stream.clone().unwrap();
            tokio::spawn(async move {
                sleep(Duration::from_millis(from)).await;
                stream.send_replace(Scene {
                    is_still: false,
                    changed: Some(Instant::now()),
                    ..Scene::default()
                });
                sleep(Duration::from_millis(to - from)).await;
                stream.send_modify(|scene| {
                    scene.is_still = true;
                    scene.settled = Some(Instant::now());
                });
            });
        }
        match event {
            Event::Up => {
                self.tap_form();
                if let (Some(stream), Some(delay)) = (self.stream.clone(), self.change_delay) {
                    tokio::spawn(async move {
                        sleep(delay).await;
                        // An animation of half a second, unless one is on already.
                        if stream.borrow().is_still {
                            stream.send_replace(Scene {
                                is_still: false,
                                changed: Some(Instant::now()),
                                ..Scene::default()
                            });
                            sleep(Duration::from_millis(500)).await;
                            stream.send_modify(|scene| scene.is_still = true);
                        }
                    });
                }
                if self.events.iter().rev().nth(1) == Some(&Event::Move) {
                    for e in &mut self.elements {
                        e.frame.y -= self.swipe_moves;
                        e.visible = (0.0..1.0).contains(&e.frame.y);
                    }
                }
                if let Some(front) = self.front_after_touch.take() {
                    self.front = front;
                }
                let lifted = self.events.iter().filter(|e| **e == Event::Up).count();
                if let Some((_, change)) = self.after_touches.take_if(|(n, _)| *n == lifted) {
                    change(self);
                }
            }
            Event::Button(Button::Home, false) => {
                let n = self.events.len();
                let pressed = |i: usize| self.events.get(i) == Some(&event);
                let twice = n >= 4
                    && pressed(n - 3)
                    && self.times[n - 1] - self.times[n - 3] < Duration::from_millis(400);
                if twice {
                    self.switcher = true;
                    self.front = self.under_switcher.clone();
                } else if std::mem::take(&mut self.switcher) {
                    // Closes only the app switcher.
                } else {
                    self.under_switcher = std::mem::replace(&mut self.front, Front::Home);
                }
            }
            Event::Button(Button::Lock, false) => self.front = Front::Locked,
            Event::Paste => {
                if let Some(change) = self.during_clipboard.take() {
                    change(self);
                }
            }
            Event::Key(CAPS_LOCK, true) => {
                if let Some(page) = &mut self.page {
                    page.finish(self.keyboard);
                }
                if self.caps_lost > 0 {
                    self.caps_lost -= 1;
                } else if self.caps_switches {
                    self.keyboard = self.keyboard.map(other);
                    self.caps_at = Some(Instant::now());
                } else {
                    self.caps_locked = !self.caps_locked;
                }
            }
            Event::Key(usage, true) => {
                let is_soon = |at: Instant| at.elapsed() < Duration::from_millis(150);
                if usage == keys::LEFT_SHIFT && self.caps_at.is_some_and(is_soon) {
                    self.caps_locked = true;
                }
                let locked = self.caps_locked;
                if let Some(page) = &mut self.page {
                    page.press(usage, self.keyboard, locked);
                }
            }
            Event::Key(usage, false) if usage >= 0xE0 => {
                if let Some(page) = &mut self.page {
                    page.modifiers.retain(|m| *m != usage);
                    if page.switches {
                        page.switches = false;
                        self.keyboard = self.keyboard.map(other);
                    }
                }
            }
            Event::Key(_, false) => {
                if let Some(front) = self.front_after_keys.take() {
                    self.front = front;
                }
                if let Some(text) = &self.field_after_keys
                    && let Some(field) = self.elements.iter_mut().find(|e| e.focused)
                {
                    field.value = Some(text.clone());
                }
                if let Some((text, change)) = self.after_typing
                    && self
                        .page
                        .as_ref()
                        .is_some_and(|p| p.text(self.keyboard) == text)
                {
                    self.after_typing = None;
                    change(self);
                }
            }
            _ => {}
        }
    }
}

fn other(now: Layout) -> Layout {
    match now {
        Layout::Korean => Layout::English,
        Layout::English => Layout::Korean,
    }
}

impl Phone {
    /// The field of the next page, in the middle and without the keyboard.
    fn waiting(&self) -> Option<RawElement> {
        let (page, _) = self.next_page.as_ref()?;
        let mut field = page.element(None);
        if page.frame.is_none() {
            field.frame = field
                .frame
                .map(|[x, _, width, height]| [x, 380.0, width, height]);
        }
        field.traits = field.traits.map(|traits| traits & !(1 << 21));
        Some(field)
    }

    /// The keyboard on the screen moves the fields up.
    fn form_frame(&self, i: usize) -> [f64; 4] {
        let up = match self.keyboard.is_some() && !self.has_keys {
            true => self.form_rises,
            false => 0.0,
        };
        match self.form_narrows && self.in_form == Some(i) {
            true if self.has_keys => [60.0, 700.0, 280.0, 40.0],
            true => [36.0, 540.0, 268.0, 40.0],
            false => [20.0, 300.0 + 80.0 * i as f64 - up, 350.0, 40.0],
        }
    }

    fn tap_form(&mut self) {
        let y = self.finger.y() * 800.0;
        let hit = (0..self.form.len()).find(|&i| {
            let [_, top, _, height] = self.form_frame(i);
            (top..top + height).contains(&y)
        });
        if let Some(hit) = hit.filter(|hit| self.in_form != Some(*hit)) {
            self.focus(hit);
        }
    }

    fn focus(&mut self, i: usize) {
        self.leave_form();
        let (name, text) = self.form[i].clone();
        self.page = Some(Page {
            name: Some(name.into()),
            ..Page::holding(&text)
        });
        self.in_form = Some(i);
        self.keyboard = Some(Layout::Korean);
    }

    fn leave_form(&mut self) {
        if let (Some(i), Some(page)) = (self.in_form.take(), self.page.take()) {
            self.form[i].1 = page.text(self.keyboard);
        }
    }

    fn form_elements(&self) -> Vec<RawElement> {
        let field = |(i, (name, text)): (usize, &(&str, String))| {
            let focused = self.page.as_ref().filter(|_| self.in_form == Some(i));
            let mut element = match focused {
                Some(page) => page.element(self.keyboard),
                None => RawElement {
                    name: Some((*name).into()),
                    value: Some(text.clone()),
                    traits: Some(1 << 18),
                    ..RawElement::default()
                },
            };
            element.frame = Some(self.form_frame(i));
            element
        };
        self.form.iter().enumerate().map(field).collect()
    }
}

#[derive(Default)]
struct Page {
    name: Option<String>,
    /// Comes only in a reading that waits for it.
    identifier: Option<String>,
    is_password: bool,
    is_search: bool,
    is_web: bool,
    omits_value: bool,
    /// Only the reading with identifiers carries the value.
    quick_omits_value: bool,
    /// The phone can also omit the value on a single full reading.
    omit_value_at: Option<usize>,
    done: String,
    /// The first key replaces or deletes it.
    selected: String,
    /// So many of the next readings are empty.
    unread: usize,
    /// What is behind the cursor.
    behind: String,
    /// The app replaces this in what was written.
    replaces: Option<(&'static str, &'static str)>,
    /// iOS writes the last word like this when a space follows it right away.
    corrects: Option<(&'static str, &'static str)>,
    /// The cursor moved right after the last letter.
    has_moved: bool,
    /// The next press of the right arrow key does nothing.
    loses_right: bool,
    /// Since the last change of the keyboard.
    strokes: Vec<keys::Stroke>,
    modifiers: Vec<u8>,
    switches: bool,
    /// How far the app has moved the field in from the left and down.
    moved: f64,
    /// The same, but only down.
    lower: f64,
    frame: Option<[f64; 4]>,
    /// Its names while it is empty and while it holds something, in place of `name`.
    unnamed: Option<[Option<&'static str>; 2]>,
}

impl Page {
    fn holding(text: &str) -> Self {
        Self {
            done: text.into(),
            ..Self::default()
        }
    }

    fn finish(&mut self, keyboard: Option<Layout>) {
        let strokes = std::mem::take(&mut self.strokes);
        self.done += &keys::play(&strokes, keyboard.unwrap_or(Layout::English));
    }

    fn press(&mut self, usage: u8, keyboard: Option<Layout>, locked: bool) {
        if usage >= 0xE0 {
            self.modifiers.push(usage);
            return;
        }
        if self.modifiers.contains(&keys::LEFT_CONTROL) {
            self.finish(keyboard);
            self.switches = true;
            return;
        }
        let had_selection = !std::mem::take(&mut self.selected).is_empty();
        if usage == keys::Stroke::BACKSPACE.key {
            if had_selection {
                return;
            }
            // The last syllable goes letter by letter, and the ones before it at once.
            let count = |strokes: &[keys::Stroke]| {
                let keyboard = keyboard.unwrap_or(Layout::English);
                keys::play(strokes, keyboard).chars().count()
            };
            let whole = count(&self.strokes);
            self.strokes.pop();
            if whole == 0 {
                self.done.pop();
            } else if count(&self.strokes) < whole {
                self.finish(keyboard);
            }
            return;
        }
        let is_left = usage == keys::Stroke::LEFT.key;
        if is_left || usage == keys::Stroke::RIGHT.key {
            self.finish(keyboard);
            self.has_moved = true;
            if is_left && let Some(c) = self.done.pop() {
                self.behind.insert(0, c);
            } else if !is_left && !std::mem::take(&mut self.loses_right) && !self.behind.is_empty()
            {
                self.done.push(self.behind.remove(0));
            }
            return;
        }
        let has_moved = std::mem::take(&mut self.has_moved);
        if let Some((word, other)) = self.corrects
            && usage == keys::Stroke::SPACE.key
            && !has_moved
        {
            self.finish(keyboard);
            if let Some(before) = self.done.strip_suffix(word) {
                self.done = before.to_owned() + other;
            }
        }
        let has_shift = self.modifiers.contains(&keys::LEFT_SHIFT);
        let is_letter = (0x04..=0x1D).contains(&usage);
        let is_capital = has_shift || locked && is_letter && keyboard == Some(Layout::English);
        self.strokes.push(keys::Stroke {
            modifier: is_capital.then_some(keys::LEFT_SHIFT),
            key: usage,
        });
    }

    fn text(&self, keyboard: Option<Layout>) -> String {
        let rest = keys::play(&self.strokes, keyboard.unwrap_or(Layout::English));
        let text = self.done.clone() + &rest + &self.selected + &self.behind;
        self.replaces
            .map_or(text.clone(), |(a, b)| text.replace(a, b))
    }

    fn element(&self, keyboard: Option<Layout>) -> RawElement {
        let text = self.text(keyboard);
        let name = match self.unnamed {
            Some([empty, filled]) => {
                if text.is_empty() { empty } else { filled }.map(str::to_owned)
            }
            None => self.name.clone(),
        };
        RawElement {
            name,
            value: (!self.omits_value).then_some(text),
            frame: self.frame.or(Some([
                20.0 + self.moved,
                100.0 + self.moved + self.lower,
                300.0 - self.moved,
                40.0,
            ])),
            traits: Some(
                1 << if self.is_search { 10 } else { 18 }
                    | 1 << 21
                    | u64::from(self.is_web) << 17
                    | u64::from(self.is_password) << 24,
            ),
            identifier: self.identifier.clone(),
            ..RawElement::default()
        }
    }
}

impl Device for Line {
    async fn ask_lock(&mut self) -> Result<bool, Fault> {
        let delay = at(&self.0).ask_lock_delay;
        if !delay.is_zero() {
            sleep(delay).await;
        }
        let mut p = at(&self.0);
        p.lock_checks += 1;
        Ok(p.front == Front::Locked)
    }

    async fn confirm_release(&mut self) -> Result<(), Fault> {
        let (stalled, delay) = {
            let mut p = at(&self.0);
            let events = p.events.len();
            p.release_checks.push(events);
            (p.release_stalled, p.check_release_delay)
        };
        if !delay.is_zero() {
            sleep(delay).await;
        }
        if stalled {
            return std::future::pending().await;
        }
        Ok(())
    }

    fn confirm_front(&mut self) -> Asking {
        let phone = self.0.clone();
        if at(&phone).heard.is_none() {
            return self.ask_front();
        }
        let delay = {
            let mut p = at(&phone);
            p.monitor_checks += 1;
            p.monitor_delay
        };
        Box::pin(async move {
            sleep(delay).await;
            let p = at(&phone);
            // The monitor can miss a switch. Only ask_front can see the
            // independent process list when its report is stale.
            p.heard
                .as_ref()
                .and_then(|h| h.borrow().as_ref().map(|h| h.front.clone()))
                .ok_or(Fault::Slow)
        })
    }

    fn is_reading_stuck(&self) -> bool {
        self.0.lock().unwrap().is_stuck
    }

    fn has_emoji_keyboard(&self) -> bool {
        self.0.lock().unwrap().emoji_keyboard
    }

    fn ask_front(&mut self) -> Asking {
        let phone = self.0.clone();
        let delay = {
            let mut p = phone.lock().unwrap();
            p.questions += 1;
            if std::mem::take(&mut p.front_lost) {
                return Box::pin(async { Err(Fault::Lost("cut".into())) });
            }
            p.front_delay
        };
        Box::pin(async move {
            // From when the question arrives, not from when somebody wants to ask it.
            let front = {
                let p = phone.lock().unwrap();
                let old = p.lags.clone().filter(|(_, until)| Instant::now() < *until);
                old.map_or_else(|| p.front.clone(), |(front, _)| front)
            };
            sleep(delay).await;
            Ok(front)
        })
    }

    fn read(&mut self) -> Reading {
        let phone = self.0.clone();
        Box::pin(async move {
            let delay = phone.lock().unwrap().read_delay;
            sleep(delay).await;
            let mut p = phone.lock().unwrap();
            p.reads += 1;
            if let Some(change) = p.during_read.take() {
                change(&mut p);
            }
            // A phone hides its keyboard while a computer sends the keys.
            let has_keys = p.has_keys;
            if !p.readable {
                return Err(Fault::Unsupported);
            }
            if p.restless
                && let Some(e) = p.elements.first_mut()
            {
                e.value = Some(format!("{:?}", Instant::now()));
            }
            Ok(RawScreen {
                size: p
                    .tree
                    .as_ref()
                    .ok()
                    .and_then(|tree| tree.size)
                    .unwrap_or((400.0, 800.0)),
                elements: p
                    .elements
                    .iter()
                    .filter(|e| !(has_keys && e.kind == Kind::Key))
                    .cloned()
                    .collect(),
                covered: p.covered,
            })
        })
    }

    fn ask_orientation(&mut self, ready: tokio::sync::oneshot::Receiver<()>) -> Turning {
        at(&self.0).orientation_requests += 1;
        let phone = self.0.clone();
        Box::pin(async move {
            let open = at(&phone).orientation_open;
            sleep(open).await;
            ready.await.ok()?;
            // The phone can have answered before the worker reads the reply.
            let answer = at(&phone)
                .tree
                .as_ref()
                .map_or(Some(Orientation::Portrait), |tree| tree.orientation);
            let delay = at(&phone).orientation_delay;
            sleep(delay).await;
            let mut p = at(&phone);
            if let Some(change) = p.during_orientation.take() {
                change(&mut p);
            }
            answer
        })
    }

    async fn element_identifier(&mut self, handle: &[u8]) -> Option<String> {
        at(&self.0).identifiers.push(handle.to_owned());
        sleep(Duration::from_millis(240)).await;
        let mut p = at(&self.0);
        if let Some(change) = p.during_identifier.take() {
            change(&mut p);
        }
        p.identifier.map(String::from)
    }

    fn read_tree(&mut self, quick: bool) -> TreeReading {
        at(&self.0).tree_requests += 1;
        let eager = at(&self.0).eager_tree;
        let phone = self.0.clone();
        let reading = async move {
            let (delay, no_data) = {
                let mut p = phone.lock().unwrap();
                let number = p.trees_read + 1;
                match p.slow_read.take_if(|read| read.number == number) {
                    Some(read) => {
                        assert_eq!(quick, read.quick);
                        (read.elapsed, read.no_data)
                    }
                    None => (p.read_delay, false),
                }
            };
            sleep(delay).await;
            let mut p = phone.lock().unwrap();
            if p.is_stuck {
                return Err(Unread::CleanupUnconfirmed);
            }
            p.trees_read += 1;
            if no_data {
                return Err(Unread::NoData(Duration::from_secs(8)));
            }
            if let Some(change) = p.during_tree.take() {
                change(&mut p);
            }
            if p.trees_read == 2
                && let Some(change) = p.during_second_tree.take()
            {
                change(&mut p);
            }
            let read = p.trees_read;
            if let Some((_, change)) = p.during_later_tree.take_if(|(at, _)| *at == read) {
                change(&mut p);
            }
            let mut tree = p.tree.clone();
            if p.endless > 0 {
                (p.endless, p.is_stuck) = (p.endless - 1, true);
            }
            if let Ok(tree) = &mut tree {
                tree.has_ended &= !p.is_stuck;
                if let Some(page) = p.page.as_mut().filter(|page| page.unread > 0) {
                    page.unread -= 1;
                    // A temporarily empty screen still has its own stop result.
                    return Ok(RawTree {
                        has_ended: tree.has_ended,
                        ..RawTree::default()
                    });
                }
                let without_ids = quick || p.omit_ids_at == Some(read);
                tree.has_ids &= !without_ids;
                match p.form.is_empty() {
                    true => {
                        let shown = p.page.as_ref().map(|page| {
                            let mut field = page.element(p.keyboard);
                            if quick && page.quick_omits_value || page.omit_value_at == Some(read) {
                                field.value = None;
                            }
                            field
                        });
                        tree.elements.extend(shown.or_else(|| p.waiting()));
                    }
                    false => tree.elements.extend(p.form_elements()),
                }
                let letters = match p.keyboard.filter(|_| !p.has_keys) {
                    Some(Layout::Korean) => vec!["ㅁ", "ㄴ", "ㅇ"],
                    // Capitals at the start of a sentence.
                    Some(Layout::English) => vec!["A", "S", "D"],
                    None => vec![],
                };
                let board = |name: Option<&str>, frame, bit| RawElement {
                    name: name.map(Into::into),
                    frame: Some(frame),
                    traits: Some(bit),
                    ..RawElement::default()
                };
                let has_board = p.has_board && !letters.is_empty();
                if has_board {
                    let word = board(Some("I"), [0.0, 580.0, 200.0, 40.0], 1);
                    tree.elements.push(word);
                }
                tree.elements
                    .extend(letters.into_iter().map(|key| RawElement {
                        name: Some(key.into()),
                        frame: Some([40.0, 640.0, 40.0, 44.0]),
                        traits: Some(1 << 5),
                        ..RawElement::default()
                    }));
                if has_board {
                    let (width, height) = tree.size.unwrap();
                    let frame = [0.0, 620.0, width, height - 620.0];
                    tree.elements.push(board(None, frame, 0));
                }
                if without_ids {
                    tree.elements.iter_mut().for_each(|e| e.identifier = None);
                }
            }
            tree
        };
        if eager {
            // AX may have delivered the whole tree before arm() returns.
            let result = tokio::spawn(reading);
            Box::pin(async move { result.await.unwrap() })
        } else {
            Box::pin(reading)
        }
    }

    async fn clear(&mut self) {
        let delay = self.0.lock().unwrap().clear_delay;
        sleep(delay).await;
        let mut p = self.0.lock().unwrap();
        p.cleared += 1;
        (p.armed, p.has_keys) = (false, false);
    }

    async fn finish(&mut self) {
        self.0.lock().unwrap().finished = true;
    }

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        let delay = self.0.lock().unwrap().picture_delay;
        sleep(delay).await;
        let mut p = self.0.lock().unwrap();
        p.captures += 1;
        p.pictured.push(Instant::now());
        if let Some(change) = p.before_picture.take() {
            change(&mut p);
        }
        Ok(p.image.clone())
    }

    fn apps(&mut self) -> Listing {
        let phone = self.0.clone();
        Box::pin(async move {
            let delay = {
                let mut p = phone.lock().unwrap();
                p.lists[0] += 1;
                p.list_delay
            };
            let mut reading = Reads(phone.clone(), false);
            while phone.lock().unwrap().apps_silent {
                sleep(Duration::from_millis(100)).await;
            }
            sleep(delay).await;
            reading.1 = true;
            Ok(phone.lock().unwrap().apps.clone())
        })
    }

    fn home_names(&mut self) -> Naming {
        Box::pin(async { Vec::new() })
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        self.may_die();
        if self.0.lock().unwrap().apps_silent {
            std::future::pending::<()>().await;
        }
        let delay = at(&self.0).launch_reply_delay;
        if !delay.is_zero() {
            sleep(delay).await;
        }
        let mut p = self.0.lock().unwrap();
        p.launched.push(app.app.clone());
        if p.launch_works && p.launch_delay.is_zero() {
            p.front = Front::App(app.app.clone());
            p.switcher = false;
        } else if p.launch_works {
            let (phone, front, delay) =
                (self.0.clone(), Front::App(app.app.clone()), p.launch_delay);
            tokio::spawn(async move {
                sleep(delay).await;
                phone.lock().unwrap().front = front;
            });
        }
        if let Some(then) = p.on_launch.take() {
            then(&mut p);
        }
        Ok(())
    }

    async fn focus(&mut self, handle: &[u8]) -> Result<(), Fault> {
        at(&self.0).focus_requests.push(handle.to_vec());
        Ok(())
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        let delay = self.0.lock().unwrap().arm_delay;
        sleep(delay).await;
        self.may_die();
        let mut p = self.0.lock().unwrap();
        p.armed = true;
        p.has_keys |= input == Input::Keys;
        p.times_armed += 1;
        if let Some(change) = p.at_arm.pop_front() {
            change(&mut p);
        }
        Ok(())
    }

    async fn release(&mut self) {
        let delay = {
            let mut p = self.0.lock().unwrap();
            let events = p.events.len();
            p.released_after.push(events);
            p.release_delay
        };
        sleep(delay).await;
        let mut p = self.0.lock().unwrap();
        (p.armed, p.has_keys) = (false, false);
    }

    fn note(&mut self, what: String) {
        at(&self.0).notes.push(what);
    }

    async fn unplug_keys(&mut self) -> bool {
        let mut p = self.0.lock().unwrap();
        p.unplugged += 1;
        p.has_keys = p.keeps_keys;
        !p.keeps_keys
    }

    fn video_span(&self) -> Option<(Instant, Instant)> {
        let phone = at(&self.0);
        Some((phone.video_since?, phone.video_until?))
    }

    fn input_surface(&self) -> Option<(Front, orchardhand::control::tree::Size)> {
        let p = at(&self.0);
        let tree = p.tree.as_ref().ok()?;
        let (width, height) = tree.size?;
        Some((
            p.front.clone(),
            orchardhand::control::tree::Size {
                width: Some(width),
                height: Some(height),
                orientation: Some(tree.orientation?),
            },
        ))
    }

    fn tap_frame(&self) -> orchardhand::control::TapFrame {
        let p = at(&self.0);
        p.tap_frame
            .map_or(orchardhand::control::TapFrame::Unsupported, |sample| {
                sample(&p)
            })
    }

    fn tap_observer(&self) -> Option<orchardhand::control::TapObserver> {
        let phone = Arc::downgrade(&self.0);
        Some(Box::new(move || {
            let shared = phone.upgrade()?;
            let p = at(&shared);
            Some((p.tap_frame?(&p), p.heard.as_ref()?.log.revision()))
        }))
    }

    fn needs_tap_frame(&self) -> bool {
        at(&self.0).cold_decoder
    }

    fn request_tap_frame(&mut self, _: Instant) {
        let mut p = at(&self.0);
        if let Some(request) = p.on_frame_request.take() {
            request(&mut p);
        }
    }

    fn changes(&mut self) -> Option<Changes> {
        let p = self.0.lock().unwrap();
        p.stream.as_ref().map(|s| s.subscribe())
    }

    fn works(&mut self, is_busy: bool) {
        self.0.lock().unwrap().works = is_busy;
    }

    fn is_flickering(&mut self) -> bool {
        self.0.lock().unwrap().flickers
    }

    fn protect_apps(&mut self, apps: &[String]) {
        if let Some(heard) = &at(&self.0).heard {
            heard.log.protect_apps(apps.into());
        }
    }

    fn front_revision(&self) -> Option<orchardhand::control::FrontRevision> {
        let mut p = at(&self.0);
        if let Some(delay) = p.revision_delay.take() {
            advance_during_call(delay);
        }
        p.heard
            .as_ref()
            .filter(|h| !h.latest_only)
            .map(|h| h.log.revision())
    }

    fn fronts(&mut self) -> Option<Fronts> {
        let p = self.0.lock().unwrap();
        p.heard
            .as_ref()
            .map(|heard| heard.subscribe())
            .or_else(|| p.closed_fronts.clone())
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        if let Touch::Down(at) = touch {
            let mut phone = self.0.lock().unwrap();
            phone.finger = at;
            phone.downs.push(at);
        }
        if let Touch::Several(fingers) = touch {
            self.0.lock().unwrap().fingers.push(fingers);
        }
        self.take(match touch {
            Touch::Down(_) => Event::Down,
            Touch::Move(_) => Event::Move,
            Touch::Up(_) => Event::Up,
            Touch::Several(fingers) if fingers.are_down => Event::Move,
            Touch::Several(_) => Event::Up,
        })
        .await?;
        if matches!(touch, Touch::Down(_)) {
            let yields = at(&self.0).down_yields;
            for _ in 0..yields {
                tokio::task::yield_now().await;
            }
        }
        Ok(())
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        self.take(Event::Key(usage, down)).await
    }

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        let held = held_keys(&self.0);
        for &key in held.iter().filter(|k| !down.contains(k)) {
            if key == CAPS_LOCK {
                let late = at(&self.0).caps_late;
                sleep(late).await;
            }
            self.take(Event::Key(key, false)).await?;
        }
        for &key in down.iter().filter(|k| !held.contains(k)) {
            self.take(Event::Key(key, true)).await?;
        }
        Ok(())
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        self.take(Event::Button(button, down)).await
    }

    async fn set_clipboard(&mut self, _: &str) -> Result<(), Fault> {
        self.take(Event::Paste).await
    }
}

fn element(kind: Kind, name: &str, y: f64) -> Element {
    Element {
        kind,
        name: Some(name.into()),
        value: None,
        id: None,
        frame: Frame {
            x: 0.1,
            y,
            width: 0.8,
            height: 0.05,
        },
        visible: (0.0..1.0).contains(&y),
        enabled: Some(true),
        focused: false,
        secure: false,
        parent: None,
    }
}

/// A focused, empty field with the Korean keyboard up.
fn field() -> Vec<Element> {
    let mut field = element(Kind::Field, "메모", 0.1);
    field.focused = true;
    field.value = Some(String::new());
    let keys = ["ㅁ", "ㄴ", "ㅇ"].map(|k| element(Kind::Key, k, 0.8));
    [vec![field], keys.to_vec()].concat()
}

fn phone() -> Shared {
    Arc::new(Mutex::new(Phone {
        connected_at: Vec::new(),
        refusals: VecDeque::new(),
        refuse_all: false,
        unlock_wait: None,
        front: Front::App(APP.into()),
        front_delay: Duration::from_millis(50),
        lags: None,
        questions: 0,
        monitor_checks: 0,
        release_checks: Vec::new(),
        release_stalled: false,
        check_release_delay: Duration::ZERO,
        ask_lock_delay: Duration::ZERO,
        monitor_delay: Duration::from_millis(50),
        heard: None,
        revision_delay: None,
        down_yields: 0,
        closed_fronts: None,
        front_after_touch: None,
        after_touches: None,
        elements: vec![
            element(Kind::Button, "확인", 0.2),
            element(Kind::Button, "열기", 0.4),
            element(Kind::Button, "열기", 0.6),
        ],
        readable: true,
        covered: Some(false),
        read_delay: Duration::from_millis(100),
        reads: 0,
        during_read: None,
        swipe_moves: 0.0,
        fingers: Vec::new(),
        tree: Ok(RawTree {
            size: Some((400.0, 800.0)),
            orientation: Some(Orientation::Portrait),
            app_name: Some("메모".into()),
            elements: vec![RawElement {
                name: Some("확인".into()),
                identifier: Some("ok".into()),
                frame: Some([40.0, 160.0, 320.0, 44.0]),
                traits: Some(1),
                ..RawElement::default()
            }],
            has_ids: true,
            has_ended: true,
            ..RawTree::default()
        }),
        trees_read: 0,
        tree_requests: 0,
        identifiers: Vec::new(),
        identifier: None,
        during_identifier: None,
        eager_tree: false,
        omit_ids_at: None,
        slow_read: None,
        endless: 0,
        is_stuck: false,
        during_tree: None,
        during_second_tree: None,
        during_later_tree: None,
        keyboard: None,
        caps_switches: true,
        has_board: false,
        caps_locked: false,
        caps_late: Duration::ZERO,
        caps_at: None,
        caps_lost: 0,
        page: None,
        next_page: None,
        form: Vec::new(),
        form_rises: 80.0,
        form_narrows: false,
        in_form: None,
        finger: Point::new(0.0, 0.0).unwrap(),
        downs: Vec::new(),
        at_arm: VecDeque::new(),
        during_clipboard: None,
        dies: false,
        cleared: 0,
        clear_delay: Duration::ZERO,
        finished: false,
        restless: false,
        field_after_keys: None,
        after_typing: None,
        front_after_keys: None,
        events: Vec::new(),
        times: Vec::new(),
        armed: false,
        has_keys: false,
        times_armed: 0,
        focus_requests: Vec::new(),
        unplugged: 0,
        notes: Vec::new(),
        keeps_keys: false,
        released_after: Vec::new(),
        release_delay: Duration::ZERO,
        orientation_requests: 0,
        orientation_open: Duration::ZERO,
        orientation_delay: Duration::ZERO,
        during_orientation: None,
        arm_delay: Duration::ZERO,
        emoji_keyboard: false,
        stream: Some(Arc::new(watch::Sender::new(STILL))),
        video_since: None,
        video_until: None,
        change_delay: None,
        flickers: false,
        moves: Vec::new(),
        picture_delay: Duration::ZERO,
        lock_checks: 0,
        cold_decoder: false,
        tap_frame: None,
        on_frame_request: None,
        pictured: Vec::new(),
        broken: None,
        deaf: false,
        front_lost: false,
        image: PNG.to_vec(),
        captures: 0,
        works: false,
        unannounced: 0,
        before_picture: None,
        apps: Vec::new(),
        list_delay: Duration::ZERO,
        lists: [0; 3],
        apps_silent: false,
        at_connect: None,
        launched: Vec::new(),
        launch_works: true,
        on_launch: None,
        launch_reply_delay: Duration::ZERO,
        launch_delay: Duration::ZERO,
        switcher: false,
        under_switcher: Front::Home,
    }))
}

fn start(phone: &Shared) -> Control {
    Control::start(Fake(phone.clone()), Limits::default())
}

fn at(phone: &Shared) -> MutexGuard<'_, Phone> {
    phone.lock().unwrap()
}

fn here() -> Option<Expect> {
    Some(Expect::App(APP.into()))
}

fn tap_on(target: Target) -> Tap {
    Tap {
        expect: here(),
        seen: None,
        target,
        press: Press::Once,
        wait: Wait::Settled,
    }
}

fn middle() -> Tap {
    tap_on(Target::Point(Point::new(0.5, 0.5).unwrap()))
}

fn named(name: &str) -> Tap {
    tap_on(Target::Element(Selector::name(name)))
}

fn typing(text: &str) -> Type {
    Type {
        expect: here(),
        seen: None,
        text: text.into(),
        field: Field::Read,
        method: Method::Keys,
        clear: false,
        submit: false,
    }
}

async fn look(control: &Control) -> Look {
    control.look(None, Duration::from_secs(5)).await.unwrap()
}

#[track_caller]
fn assert_not_sent(report: &Report, phone: &Shared) {
    assert_eq!(report.outcome, Outcome::NotSent, "{:?}", report.reason);
    assert_eq!(at(phone).events, [], "{:?}", report.reason);
}

// --- Outcomes ---

#[tokio::test(start_paused = true)]
async fn a_tap_goes_out_once_and_brings_the_new_screen() {
    let phone = phone();
    let report = start(&phone).tap(named("확인")).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(report.change, Change::Same);
    assert_eq!(report.settled, Some(true));
    assert_eq!(report.front_changed, Some(false));
    assert!(report.screen.is_some());
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_tap_is_unknown_and_blocks_input_until_someone_looks() {
    for broken_at in 0..2 {
        for how in [Break::Lose, Break::Hang, Break::Refuse] {
            let phone = phone();
            at(&phone).broken = Some((broken_at, how));
            let control = start(&phone);
            assert_eq!(control.tap(middle()).await.outcome, Outcome::Unknown);
            let downs = |p: &Phone| p.events.iter().filter(|e| **e == Event::Down).count();
            assert!(downs(&at(&phone)) <= 1);
            if how != Break::Lose {
                assert_eq!(at(&phone).events.last(), Some(&Event::Up), "not lifted");
            }

            // Reconnecting and waiting must not send anything either.
            sleep(Duration::from_secs(300)).await;
            let before = at(&phone).events.clone();
            for report in [
                control.tap(middle()).await,
                control.type_text(typing("가")).await,
                control
                    .open(Launch {
                        app: APP.into(),
                        fresh: true,
                        ..Launch::default()
                    })
                    .await,
            ] {
                assert_eq!(report.outcome, Outcome::NotSent);
                assert_eq!(report.reason, Some(Reason::LookFirst));
            }
            assert_eq!(at(&phone).events, before);

            control.capture().await.unwrap();
            assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_input_that_nothing_answers_afterwards_is_unknown() {
    let phone = phone();
    let control = start(&phone);
    let watcher = phone.clone();
    tokio::spawn(async move {
        wait_while!(at(&watcher).events.is_empty());
        at(&watcher).front_delay = Duration::from_secs(3600);
    });
    let report = control.tap(middle()).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
}

// --- The app in front ---

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_unless_the_expected_app_is_in_front() {
    for front in [
        Front::App("com.example.bank".into()),
        Front::Home,
        Front::Locked,
        Front::Unclear("two".into()),
    ] {
        let phone = phone();
        at(&phone).front = front.clone();
        let report = start(&phone).tap(middle()).await;
        assert_not_sent(&report, &phone);
        assert_eq!(
            report.reason,
            Some(Reason::WrongApp {
                expected: here().unwrap(),
                actual: front
            })
        );
        // Getting ready alone already shows on the phone.
        assert_eq!(at(&phone).times_armed, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn the_app_read_last_is_expected_but_the_home_screen_must_be_named() {
    let phone = phone();
    let control = start(&phone);
    let unnamed = || Tap {
        expect: None,
        ..middle()
    };
    let report = control.tap(unnamed()).await;
    assert_eq!(report.reason, Some(Reason::NoExpectedApp));

    look(&control).await;
    assert_eq!(control.tap(unnamed()).await.outcome, Outcome::Sent);

    at(&phone).front = Front::Home;
    look(&control).await;
    let sent = at(&phone).events.len();
    let report = control.tap(unnamed()).await;
    assert_eq!(report.reason, Some(Reason::NoExpectedApp));
    assert_eq!(at(&phone).events.len(), sent);
    let home = Tap {
        expect: Some(Expect::Home),
        ..middle()
    };
    assert_eq!(control.tap(home).await.outcome, Outcome::Sent);
}

/// One of every input that touches the screen or the keyboard.
async fn each_input(control: &Control, expect: Expect, seen: Option<ShotId>) -> [Report; 3] {
    let expect = Some(expect);
    let tap = Tap {
        expect: expect.clone(),
        seen,
        ..middle()
    };
    let scroll = Scroll {
        expect: expect.clone(),
        seen,
        ..scroll_to(None)
    };
    let text = Type {
        expect,
        seen,
        field: Field::Vouched(Layout::Korean),
        ..typing("가")
    };
    [
        control.tap(tap).await,
        control.scroll(scroll).await,
        control.type_text(text).await,
    ]
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_to_a_locked_phone() {
    let phone = phone();
    at(&phone).front = Front::Locked;
    let control = start(&phone);
    for expect in [Expect::Home, here().unwrap()] {
        for report in each_input(&control, expect, None).await {
            assert_not_sent(&report, &phone);
            let locked = matches!(
                report.reason,
                Some(Reason::WrongApp {
                    actual: Front::Locked,
                    ..
                })
            );
            assert!(locked, "{:?}", report.reason);
        }
    }
    assert_eq!(at(&phone).times_armed, 0);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_while_the_system_covers_the_app() {
    let phone = phone();
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    at(&phone).covered = Some(true);
    // What the screen says beats what the caller says.
    for report in each_input(&control, here().unwrap(), seen).await {
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::CoveredBySystem));
    }
    assert_eq!(at(&phone).times_armed, 0);
}

#[tokio::test(start_paused = true)]
async fn a_screen_that_cannot_tell_needs_a_capture_the_caller_looked_at() {
    let setups: [fn(&mut Phone); 3] = [
        |p| p.readable = false,
        |p| p.covered = None,
        |p| p.elements = vec![element(Kind::Application, "메모", 0.0)],
    ];
    for setup in setups {
        let phone = phone();
        setup(&mut at(&phone));
        let control = start(&phone);
        for report in each_input(&control, here().unwrap(), None).await {
            assert_not_sent(&report, &phone);
            assert_eq!(report.reason, Some(Reason::MayBeCovered));
        }
        assert_eq!(at(&phone).times_armed, 0);

        let seen = Some(control.capture().await.unwrap().id);
        let report = control.tap(Tap { seen, ..middle() }).await;
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        assert_eq!(report.basis, Some(Basis::Capture));
    }
}

#[tokio::test(start_paused = true)]
async fn only_the_newest_capture_counts_and_not_for_long() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let old = Some(control.capture().await.unwrap().id);
    let new = Some(control.capture().await.unwrap().id);
    let quick = |seen| Tap {
        seen,
        wait: Wait::Checked,
        ..middle()
    };
    assert_not_sent(&control.tap(quick(old)).await, &phone);
    sleep(Duration::from_secs(60)).await;
    let late = control.tap(quick(new)).await;
    assert_eq!(late.outcome, Outcome::NotSent);
    assert_eq!(late.reason, Some(Reason::MayBeCovered));
}

#[tokio::test(start_paused = true)]
async fn an_unknown_input_uses_up_the_capture_before_it() {
    let phone = phone();
    at(&phone).covered = None;
    at(&phone).broken = Some((1, Break::Refuse));
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(report.basis, Some(Basis::Capture));
    look(&control).await;
    let again = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!(again.outcome, Outcome::NotSent);
    assert_eq!(again.reason, Some(Reason::MayBeCovered));
}

#[tokio::test(start_paused = true)]
async fn a_readable_screen_needs_no_capture() {
    let phone = phone();
    let control = start(&phone);
    let tap = control.tap(named("확인")).await;
    let scroll = control.scroll(scroll_to(None)).await;
    at(&phone).elements = field();
    let text = control.type_text(typing("가")).await;
    for report in [tap, scroll, text] {
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        assert_eq!(report.basis, Some(Basis::Tree));
        assert_eq!(report.checked, Some(Basis::Tree));
        assert_eq!(report.capture, None);
    }
    assert_eq!(at(&phone).captures, 0);
}

#[tokio::test(start_paused = true)]
async fn without_a_readable_screen_the_result_is_a_capture_for_the_next_input() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let mut seen = Some(control.capture().await.unwrap().id);
    for _ in 0..2 {
        let report = control.tap(Tap { seen, ..middle() }).await;
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        assert_eq!(report.checked, Some(Basis::Capture));
        seen = report.capture.map(|shot| shot.id);
    }
    // A capture that fails does not change what is known about the input.
    at(&phone).image.clear();
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!((report.outcome, report.checked), (Outcome::Sent, None));
}

/// A phone that never says which app is in front.
fn hidden(phone: &Shared) -> Control {
    at(phone).front = Front::Hidden;
    at(phone).readable = false;
    start(phone)
}

#[tokio::test(start_paused = true)]
async fn a_hidden_app_gets_no_input() {
    let phone = phone();
    at(&phone).front = Front::Hidden;
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    for report in each_input(&control, here().unwrap(), seen).await {
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::AppHidden));
    }
    assert_eq!(at(&phone).times_armed, 0);
}

#[tokio::test(start_paused = true)]
async fn opening_a_hidden_app_is_shown_by_a_capture() {
    let phone = phone();
    let control = hidden(&phone);
    // The fake phone would otherwise say that the app is in front now.
    at(&phone).launch_works = false;
    let report = control.open(launch(APP)).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert_eq!(report.reason, Some(Reason::AppNotChecked));
    assert_eq!(report.checked, Some(Basis::Capture));
    let seen = report.capture.map(|shot| shot.id);
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::AppHidden));

    // The same in a batch, also with a condition.
    let front = Step::Check(Condition::Front(here().unwrap()));
    for next in [point(), front] {
        let seen = Some(control.capture().await.unwrap().id);
        let batch = Batch {
            seen,
            ..steps([Step::Open(launch(APP)), next])
        };
        let report = control.batch(batch).await;
        assert_eq!(stop(&report), (1, Outcome::NotSent, Reason::AppHidden));
    }
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_opens_another_app_says_so_and_drops_the_old_expectation() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).front_after_touch = Some(Front::App("com.example.web".into()));
    let report = control.tap(middle()).await;
    assert_eq!(report.front, Some(Front::App("com.example.web".into())));
    assert_eq!(report.front_changed, Some(true));
    let report = control
        .tap(Tap {
            expect: None,
            ..middle()
        })
        .await;
    assert_eq!(report.reason, Some(Reason::NoExpectedApp));
}

#[tokio::test(start_paused = true)]
async fn slow_answers_about_the_app_are_too_old_to_act_on() {
    let phone = phone();
    at(&phone).front_delay = Duration::from_secs(4);
    let report = start(&phone).tap(middle()).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::TooSlow));
}

#[tokio::test(start_paused = true)]
async fn the_phone_is_released_soon_after_the_last_input() {
    let phone = phone();
    let control = start(&phone);
    for _ in 0..3 {
        control.tap(middle()).await;
        sleep(Duration::from_secs(25)).await;
        assert!(at(&phone).armed, "released between two inputs");
    }
    sleep(Duration::from_secs(6)).await;
    assert!(!at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn typing_right_after_a_tap_still_sees_the_keyboard() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).field_after_keys = Some("가".into());
    let control = start(&phone);
    control.tap(middle()).await;
    let report = control.type_text(typing("가")).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
}

// --- Order and waiting ---

#[tokio::test(start_paused = true)]
async fn requests_run_one_at_a_time() {
    let phone = phone();
    let control = start(&phone);
    let (a, b, c) = tokio::join!(
        control.tap(middle()),
        control.tap(middle()),
        control.tap(middle())
    );
    for report in [a, b, c] {
        assert_eq!(report.outcome, Outcome::Sent);
    }
    assert_eq!(at(&phone).events, [Event::Down, Event::Up].repeat(3));
}

#[tokio::test(start_paused = true)]
async fn a_tap_queued_before_a_disconnect_is_not_sent_afterwards() {
    let phone = phone();
    let control = start(&phone);
    control.front().await.unwrap();
    at(&phone).front_lost = true;

    // Both requests enter the channel before the worker gets its turn.
    let (lost, queued) = tokio::join!(biased; control.front(), control.tap(middle()));
    assert!(matches!(lost, Err(Reason::Phone(Fault::Lost(_)))));
    assert_not_sent(&queued, &phone);
    assert!(matches!(queued.reason, Some(Reason::NotConnected(_))));

    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
    assert_eq!(at(&phone).connected_at.len(), 2);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
}

#[tokio::test(start_paused = true)]
async fn a_new_picture_after_an_interrupted_tap_does_not_authorize_an_old_tap() {
    let phone = phone();
    let control = start(&phone);
    control.front().await.unwrap();
    at(&phone).broken = Some((1, Break::Lose));

    let (running, picture, queued) = tokio::join!(biased;
        control.tap(middle()), control.capture(), control.tap(middle())
    );
    assert_eq!(running.outcome, Outcome::Unknown);
    picture.unwrap();
    assert_eq!(at(&phone).connected_at.len(), 2);
    assert_eq!(queued.outcome, Outcome::NotSent);
    // Only the release of the first finger can cross the break.
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up].repeat(2));
}

#[tokio::test(start_paused = true)]
async fn a_request_whose_caller_left_never_runs() {
    let phone = phone();
    at(&phone).refusals = [true, true, true].into();
    let control = start(&phone);
    let left = tokio::time::timeout(Duration::from_secs(1), control.tap(middle())).await;
    assert!(left.is_err());
    sleep(Duration::from_secs(600)).await;
    assert_eq!(control.link(), Link::Up);
    assert_eq!(at(&phone).events, []);
}

#[tokio::test(start_paused = true)]
async fn leaving_during_a_long_press_lifts_the_finger_early() {
    let phone = phone();
    let control = start(&phone);
    let long = Tap {
        press: Press::Long(Duration::from_secs(9)),
        wait: Wait::Checked,
        ..middle()
    };
    let left = tokio::time::timeout(Duration::from_secs(2), control.tap(long)).await;
    assert!(left.is_err());
    sleep(Duration::from_millis(100)).await;
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    // Nobody got the result, so somebody has to look first.
    assert_eq!(control.tap(middle()).await.reason, Some(Reason::LookFirst));
}

#[tokio::test(start_paused = true)]
async fn waiting_has_a_limit_and_says_why() {
    let phone = phone();
    at(&phone).refuse_all = true;
    let control = start(&phone);
    let asked = Instant::now();
    let report = control.tap(middle()).await;
    assert_not_sent(&report, &phone);
    assert!(matches!(report.reason, Some(Reason::NotConnected(_))));
    assert_eq!(asked.elapsed(), Limits::default().queue);
}

#[tokio::test(start_paused = true)]
async fn a_look_can_wait_shorter_for_its_turn() {
    let phone = phone();
    let control = start(&phone);
    let busy = {
        let control = control.clone();
        let pause = steps([Step::Pause(Duration::from_secs(5))]);
        tokio::spawn(async move { control.batch(pause).await })
    };
    sleep(Duration::from_secs(1)).await;
    let asked = Instant::now();
    let turn = Duration::from_secs(2);
    let reason = control.front_and_power(turn).await.err();
    assert_eq!((reason, asked.elapsed()), (Some(Reason::Waited), turn));
    busy.await.unwrap();
    assert!(control.front_and_power(turn).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_refuses_at_once() {
    let phone = phone();
    at(&phone).refuse_all = true;
    let limits = Limits {
        queue_length: 2,
        ..Limits::default()
    };
    let control = Control::start(Fake(phone.clone()), limits);
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let control = control.clone();
            tokio::spawn(async move { control.tap(middle()).await.reason })
        })
        .collect();
    let mut busy = 0;
    for task in tasks {
        busy += u32::from(task.await.unwrap() == Some(Reason::Busy));
    }
    assert!((16..20).contains(&busy), "{busy}");
    // Those who gave up waiting make room again.
    let reason = control.tap(middle()).await.reason;
    assert!(
        matches!(reason, Some(Reason::NotConnected(_))),
        "{reason:?}"
    );
}

// --- Connection ---

#[tokio::test(start_paused = true)]
async fn retries_wait_longer_each_time_up_to_a_limit() {
    let phone = phone();
    at(&phone).refuse_all = true;
    let control = start(&phone);
    sleep(Duration::from_secs(400)).await;
    let times = at(&phone).connected_at.clone();
    let gaps: Vec<u64> = times.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
    assert_eq!(gaps[..8], [1, 2, 4, 8, 16, 32, 60, 60]);
    assert!(matches!(control.link(), Link::Down { .. }));
}

#[tokio::test(start_paused = true)]
async fn callers_learn_that_the_owner_has_to_act_and_the_queue_keeps_moving() {
    let phone = phone();
    at(&phone).unlock_wait = Some(Duration::from_secs(300));
    let limits = Limits {
        queue_length: 2,
        ..Limits::default()
    };
    let control = Control::start(Fake(phone.clone()), limits);
    for _ in 0..5 {
        let reason = control.tap(middle()).await.reason;
        assert_eq!(reason, Some(Reason::NotConnected("unlock it".into())));
    }
    sleep(Duration::from_secs(200)).await;
    assert_eq!(control.link(), Link::Up);
    assert_eq!(
        at(&phone).events,
        [],
        "an abandoned tap ran after unlocking"
    );
}

#[tokio::test(start_paused = true)]
async fn a_quiet_connection_is_kept_while_new_ones_are_refused() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).refuse_all = true;
    at(&phone).front_delay = Duration::from_secs(3600);
    sleep(Duration::from_secs(240)).await;
    assert_eq!(control.link(), Link::Quiet);
    assert_eq!(at(&phone).connected_at.len(), 1, "gave up too early");
    sleep(Duration::from_secs(600)).await;
    assert!(
        at(&phone).connected_at.len() > 1,
        "never looked for a new one"
    );

    at(&phone).front_delay = Duration::from_millis(50);
    sleep(Duration::from_secs(120)).await;
    assert_eq!(control.link(), Link::Up);
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_stays_quiet_is_replaced_once_a_new_one_works() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).front_delay = Duration::from_secs(3600);
    wait_while!(at(&phone).connected_at.len() < 2, Duration::from_secs(1));
    at(&phone).front_delay = Duration::from_millis(50);
    assert_eq!(control.link(), Link::Up);
    // What was read over the old connection no longer counts.
    let report = control
        .tap(Tap {
            expect: None,
            ..middle()
        })
        .await;
    assert_eq!(report.reason, Some(Reason::NoExpectedApp));
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
}

#[tokio::test(start_paused = true)]
async fn a_tap_queued_while_replacing_a_quiet_connection_needs_the_original() {
    for refused in [false, true] {
        let phone = phone();
        let control = start(&phone);
        control.front().await.unwrap();
        at(&phone).front_delay = Duration::from_secs(3600);
        at(&phone).refusals.push_back(refused);
        at(&phone).unlock_wait = Some(Duration::from_secs(5));
        wait_while!(at(&phone).unlock_wait.is_some(), Duration::from_secs(1));
        at(&phone).front_delay = Duration::ZERO;
        let queued = control.tap(middle()).await;
        assert_eq!(at(&phone).connected_at.len(), 2);
        if refused {
            assert_eq!(queued.outcome, Outcome::Sent);
        } else {
            assert_not_sent(&queued, &phone);
            assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
        }
        assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_runs_in_a_quiet_connection_while_a_new_one_is_made() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).front_delay = Duration::from_secs(3600);
    at(&phone).at_connect = Some(|p| {
        assert_eq!(p.cleared, 1);
        assert!(!p.armed);
    });
    wait_while!(at(&phone).connected_at.len() < 2, Duration::from_secs(1));
    assert!(at(&phone).at_connect.is_none());
    assert_eq!(at(&phone).cleared, 1);

    // One that is dead does not hold up the new one for long.
    let phone = quiet_and_dead(&phone, &control).await;
    let began = Instant::now();
    wait_while!(
        at(&phone).connected_at.len() < 3,
        Duration::from_millis(100)
    );
    assert!(
        began.elapsed() < Duration::from_secs(200),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(at(&phone).cleared, 1);
}

/// The phone answers again and then neither answers nor lets anything be ended.
async fn quiet_and_dead(phone: &Shared, control: &Control) -> Shared {
    at(phone).front_delay = Duration::from_millis(50);
    assert_eq!(control.front().await, Ok(Front::App(APP.into())));
    at(phone).front_delay = Duration::from_secs(3600);
    at(phone).clear_delay = Duration::from_secs(3600);
    assert!(control.front().await.is_err());
    phone.clone()
}

// --- The list of apps ---

const SECOND: Duration = Duration::from_secs(1);

/// Stops waiting for the list of apps after a second, while the phone still sends it.
async fn leave_listing(phone: &Shared, control: &Control) {
    let left = tokio::time::timeout(SECOND, control.apps()).await;
    assert!(left.is_err());
    assert_eq!(at(phone).lists, [1, 0, 0]);
}

#[tokio::test(start_paused = true)]
async fn an_iphone_that_is_silent_only_about_apps_is_noticed() {
    let phone = phone();
    let control = start(&phone);
    at(&phone).apps_silent = true;
    for _ in 0..2 {
        assert_eq!(control.apps().await, Err(Reason::AppsUnlisted));
        assert!(!control.are_apps_silent(), "apps may still open");
        assert_eq!(control.link(), Link::Up);
    }
    let by_name = control.open(launch("Maps")).await;
    assert_eq!(by_name.outcome, Outcome::NotSent);
    assert_eq!(by_name.reason, Some(Reason::AppsUnlisted));
    // The rest works.
    assert_eq!(control.front().await, Ok(Front::App(APP.into())));
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
    // Nobody knows if the phone still opens it.
    let report = control.open(launch("com.example.maps")).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(report.reason, Some(Reason::AppsSilent));

    // Any answer about apps ends it.
    at(&phone).apps_silent = false;
    sleep(SECOND).await;
    assert!(!control.are_apps_silent());
    assert!(control.apps().await.is_ok());
    assert_eq!(at(&phone).connected_at.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn opening_alone_also_shows_it_and_ends_it() {
    let phone = phone();
    let control = start(&phone);
    at(&phone).apps_silent = true;
    let report = control.open(launch("com.example.maps")).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(report.reason, Some(Reason::AppsSilent));
    assert!(control.are_apps_silent());
    at(&phone).apps_silent = false;
    let report = control.open(launch("com.example.maps")).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert!(!control.are_apps_silent());
}

#[tokio::test(start_paused = true)]
async fn an_iphone_that_is_silent_or_locked_is_not_taken_for_that() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).apps_silent = true;
    at(&phone).front_delay = Duration::from_secs(3600);
    assert_eq!(control.apps().await, Err(Reason::Phone(Fault::Slow)));
    assert_eq!(control.link(), Link::Quiet);
    at(&phone).front_delay = Duration::from_millis(50);
    at(&phone).front = Front::Locked;
    assert_eq!(control.apps().await, Err(Reason::Phone(Fault::Slow)));
    assert!(!control.are_apps_silent());

    // It was opened, and only the answer is missing.
    at(&phone).front = Front::App(APP.into());
    let arrives = async {
        sleep(10 * SECOND).await;
        at(&phone).front = Front::App("com.example.maps".into());
    };
    let (report, ()) = tokio::join!(control.open(launch("com.example.maps")), arrives);
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(report.reason, Some(Reason::Phone(Fault::Slow)));
    assert!(!control.are_apps_silent());
}

#[tokio::test(start_paused = true)]
async fn a_list_of_apps_is_not_cut_off_when_nobody_waits() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).list_delay = 50 * SECOND;
    leave_listing(&phone, &control).await;
    // The next one joins it, and other requests run meanwhile.
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
    assert_eq!(control.apps().await, Err(Reason::AppsUnlisted));
    assert!(control.apps().await.is_ok());
    assert!(!control.are_apps_silent());
    assert_eq!(at(&phone).lists, [1, 1, 0]);
}

#[tokio::test(start_paused = true)]
async fn a_list_that_comes_at_the_last_moment_counts() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).list_delay = 31 * SECOND;
    at(&phone).front_delay = 2 * SECOND;
    assert!(control.apps().await.is_ok());
    assert!(!control.are_apps_silent());
}

#[tokio::test(start_paused = true)]
async fn stopping_and_taking_over_do_not_wait_for_a_list_of_apps() {
    for takes_over in [false, true] {
        let phone = phone();
        let control = start(&phone);
        look(&control).await;
        at(&phone).list_delay = 20 * SECOND;
        let ends = async {
            sleep(SECOND).await;
            let began = Instant::now();
            if takes_over {
                let done = control.hand_over("taken").await;
                assert!(done.lifted && done.at_rest);
            } else {
                assert!(control.stop().await);
            }
            began.elapsed()
        };
        let (apps, took) = tokio::join!(control.apps(), ends);
        assert!(apps.is_err());
        assert!(took < Duration::from_millis(100), "{took:?}");
        assert_eq!(at(&phone).lists, [1, 0, 0]);
        sleep(30 * SECOND).await;
        assert_eq!(at(&phone).lists, [1, 1, 0]);
    }
}

#[tokio::test(start_paused = true)]
async fn closing_waits_for_a_list_of_apps_only_for_a_moment() {
    // It is a second old then.
    for (delay, lists, most) in [(1500, [1, 1, 0], 600), (600_000, [1, 0, 1], 1200)] {
        let phone = phone();
        let control = start(&phone);
        look(&control).await;
        at(&phone).list_delay = Duration::from_millis(delay);
        leave_listing(&phone, &control).await;
        let began = Instant::now();
        assert!(control.close().await);
        let took = began.elapsed();
        assert!(took < Duration::from_millis(most), "{took:?}");
        // Before the connection is closed.
        assert!(at(&phone).finished);
        assert_eq!(at(&phone).lists, lists);
    }

    // One that hangs is not waited for at all.
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).apps_silent = true;
    assert_eq!(control.apps().await, Err(Reason::AppsUnlisted));
    let began = Instant::now();
    assert!(control.close().await);
    assert!(began.elapsed() < Duration::from_millis(200));
    assert_eq!(at(&phone).lists, [1, 0, 1]);
}

#[tokio::test(start_paused = true)]
async fn there_is_no_second_connection_while_apps_are_listed() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).apps_silent = true;
    at(&phone).front_delay = Duration::from_secs(3600);
    at(&phone).at_connect = Some(|p| {
        assert_eq!(p.lists, [1, 0, 1]);
    });
    assert!(control.apps().await.is_err());
    while at(&phone).connected_at.len() < 2 {
        assert_eq!(at(&phone).lists[0], 1);
        sleep(SECOND).await;
    }
    assert!(at(&phone).at_connect.is_none());
    assert_eq!(control.link(), Link::Up);
    assert!(!control.are_apps_silent());
}

#[tokio::test(start_paused = true)]
async fn a_list_that_never_comes_does_not_block_a_later_one() {
    let phone = phone();
    let control = start(&phone);
    look(&control).await;
    at(&phone).list_delay = Duration::from_secs(3600);
    assert_eq!(control.apps().await, Err(Reason::AppsUnlisted));
    at(&phone).list_delay = Duration::ZERO;
    // Apps open all the same, and the next list is not asked for at once.
    let report = control.open(launch("com.example.maps")).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert_eq!(control.apps().await, Err(Reason::AppsUnlisted));
    sleep(31 * SECOND).await;
    assert!(control.apps().await.is_ok());
    assert_eq!(at(&phone).lists, [2, 1, 1]);
}

#[tokio::test(start_paused = true)]
async fn a_name_from_an_earlier_list_opens_without_another() {
    let phone = phone();
    let app = |name: &str, id: &str| App {
        name: name.into(),
        bundle_id: id.into(),
        ..App::default()
    };
    at(&phone).apps = vec![
        app("Maps", "com.example.maps"),
        app("Twin", "com.example.a"),
        app("Twin", "com.example.b"),
    ];
    let control = start(&phone);
    assert!(control.known_apps().is_empty());
    assert!(control.apps().await.is_ok());
    assert_eq!(control.known_apps().len(), 3);
    at(&phone).list_delay = Duration::from_secs(3600);
    let began = Instant::now();
    let report = control.open(launch("Maps")).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert!(began.elapsed() < 5 * SECOND);
    assert_eq!(at(&phone).lists, [1, 1, 0]);
    // Two of that name, and one that nobody knows.
    for name in ["Twin", "New"] {
        let report = control.open(launch(name)).await;
        assert_eq!(report.outcome, Outcome::NotSent);
        assert_eq!(report.reason, Some(Reason::AppsUnlisted), "{name}");
    }
    assert_eq!(at(&phone).launched, ["com.example.maps"]);
}

#[tokio::test(start_paused = true)]
async fn a_list_that_was_cut_off_is_asked_for_again_later_each_time() {
    let phone = phone();
    let control = start(&phone);
    at(&phone).apps_silent = true;
    let mut begun = Vec::new();
    while begun.len() < 5 {
        let before = at(&phone).lists[0];
        // Refused in either case, without a second list next to the first.
        assert_eq!(control.apps().await, Err(Reason::AppsUnlisted));
        let [all, came, cut] = at(&phone).lists;
        assert!(all - came - cut <= 1);
        if all > before {
            begun.push(Instant::now());
        }
        sleep(SECOND).await;
    }
    let gaps: Vec<u64> = begun.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
    assert!(gaps.windows(2).all(|w| w[0] + 25 < w[1]), "{gaps:?}");

    // A quick answer ends the waiting.
    at(&phone).apps_silent = false;
    sleep(400 * SECOND).await;
    for _ in 0..3 {
        assert!(control.apps().await.is_ok());
    }
}

// --- Finding elements ---

#[tokio::test(start_paused = true)]
async fn two_matches_are_offered_in_order_and_the_nth_is_the_one_tapped() {
    let phone = phone();
    let control = start(&phone);
    let report = control.tap(named("열기")).await;
    assert_not_sent(&report, &phone);
    let Some(Reason::Ambiguous(offered)) = report.reason else {
        panic!("{:?}", report.reason)
    };
    assert_eq!(
        offered.iter().map(|c| c.frame.y).collect::<Vec<_>>(),
        [0.4, 0.6]
    );
    let second = Selector {
        nth: Some(2),
        ..Selector::name("열기")
    };
    let report = control.tap(tap_on(Target::Element(second))).await;
    assert_eq!(report.outcome, Outcome::Sent);
    let third = Selector {
        nth: Some(3),
        ..Selector::name("열기")
    };
    let report = control.tap(tap_on(Target::Element(third))).await;
    assert!(matches!(report.reason, Some(Reason::NotFound { .. })));
}

#[tokio::test(start_paused = true)]
async fn missing_covered_and_disabled_elements_are_not_tapped() {
    let phone = phone();
    let control = start(&phone);
    let report = control.tap(named("없음")).await;
    let Some(Reason::NotFound { on_screen }) = &report.reason else {
        panic!("{:?}", report.reason)
    };
    assert_eq!(on_screen.len(), 3);

    at(&phone).elements[0].enabled = Some(false);
    let report = control.tap(named("확인")).await;
    assert_eq!(report.reason, Some(Reason::Disabled));

    at(&phone).elements[0].enabled = None;
    at(&phone).elements.push(element(Kind::Alert, "알림", 0.2));
    let report = control.tap(named("확인")).await;
    assert_eq!(report.reason, Some(Reason::Covered));
    assert_not_sent(&report, &phone);
}

#[tokio::test(start_paused = true)]
async fn marks_work_only_for_the_newest_screen_and_an_unmoved_element() {
    let phone = phone();
    let control = start(&phone);
    let mark = |look: Look| {
        let Look::Ready { screen, .. } = look else {
            panic!()
        };
        let (mark, _) = screen.visible().next().unwrap();
        tap_on(Target::Element(Selector {
            mark: Some(mark),
            ..Selector::default()
        }))
    };
    let old = mark(look(&control).await);
    let new = mark(look(&control).await);
    let report = control.tap(old).await;
    assert_eq!(report.reason, Some(Reason::OldMark));

    at(&phone).elements[0].frame.y = 0.3;
    let report = control.tap(new).await;
    assert_eq!(report.reason, Some(Reason::Moved));
    assert_not_sent(&report, &phone);

    let fresh = mark(look(&control).await);
    assert_eq!(control.tap(fresh).await.outcome, Outcome::Sent);
}

// --- Reading and capturing ---

#[tokio::test(start_paused = true)]
async fn a_late_screen_is_pending_and_can_be_waited_for_while_capturing() {
    let phone = phone();
    at(&phone).read_delay = Duration::from_secs(30);
    let control = start(&phone);
    let Look::Pending(ticket) = look(&control).await else {
        panic!()
    };
    assert_eq!(control.capture().await.unwrap().png, PNG);
    let look = control.look(Some(ticket), Duration::from_secs(60)).await;
    let Ok(Look::Ready {
        screen, outdated, ..
    }) = look
    else {
        panic!("{look:?}")
    };
    assert_eq!((screen.elements.len(), outdated), (3, false));
    let again = control.look(Some(ticket), Duration::from_secs(1)).await;
    assert!(matches!(again, Err(Reason::Invalid(_))));
}

#[tokio::test(start_paused = true)]
async fn a_screen_overtaken_by_a_newer_one_is_marked_outdated() {
    let phone = phone();
    at(&phone).read_delay = Duration::from_secs(30);
    let control = start(&phone);
    let Look::Pending(ticket) = look(&control).await else {
        panic!()
    };
    at(&phone).read_delay = Duration::from_millis(100);
    assert_eq!(control.tap(named("확인")).await.outcome, Outcome::Sent);
    let look = control.look(Some(ticket), Duration::from_secs(60)).await;
    assert!(
        matches!(look, Ok(Look::Ready { outdated: true, .. })),
        "{look:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_reading_from_before_an_unknown_input_does_not_allow_the_next() {
    let phone = phone();
    at(&phone).read_delay = Duration::from_secs(10);
    let control = start(&phone);
    let Look::Pending(ticket) = look(&control).await else {
        panic!()
    };
    at(&phone).broken = Some((0, Break::Hang));
    let quick = Tap {
        wait: Wait::Checked,
        ..middle()
    };
    assert_eq!(control.tap(quick).await.outcome, Outcome::Unknown);
    control
        .look(Some(ticket), Duration::from_secs(60))
        .await
        .unwrap();
    assert_eq!(control.tap(middle()).await.reason, Some(Reason::LookFirst));
    control.look(None, Duration::from_secs(60)).await.unwrap();
    assert_ne!(control.tap(middle()).await.reason, Some(Reason::LookFirst));
}

#[tokio::test(start_paused = true)]
async fn an_empty_screen_is_read_again_and_then_flagged() {
    let phone = phone();
    at(&phone).elements = vec![element(Kind::Application, "메모", 0.0)];
    let Look::Ready { empty, .. } = look(&start(&phone)).await else {
        panic!()
    };
    assert!(empty);
}

#[tokio::test(start_paused = true)]
async fn a_cut_off_image_is_an_error() {
    let phone = phone();
    let control = start(&phone);
    for image in [&PNG[..PNG.len() - 1], b"", b"\xFF\xD8jpeg"] {
        at(&phone).image = image.to_vec();
        assert!(matches!(control.capture().await, Err(Reason::Phone(_))));
    }
}

// --- Scrolling ---

fn scroll_to(name: Option<&str>) -> Scroll {
    Scroll {
        expect: here(),
        seen: None,
        direction: Direction::Down,
        until: name.map(Selector::name),
        max_steps: 10,
    }
}

fn swipes(phone: &Shared) -> usize {
    at(phone).events.iter().filter(|e| **e == Event::Up).count()
}

#[tokio::test(start_paused = true)]
async fn scrolls_one_step_or_until_the_element_shows() {
    let phone = phone();
    at(&phone).elements = (0..20)
        .map(|i| element(Kind::Cell, &format!("줄 {i}"), f64::from(i) * 0.2))
        .collect();
    at(&phone).swipe_moves = 0.4;
    let control = start(&phone);
    let report = control.scroll(scroll_to(None)).await;
    assert_eq!(
        (report.outcome, report.change),
        (Outcome::Sent, Change::Changed)
    );
    assert_eq!(swipes(&phone), 1);

    let report = control.scroll(scroll_to(Some("줄 12"))).await;
    let scrolled = report.scrolled.unwrap();
    assert_eq!(report.outcome, Outcome::Sent);
    assert!(scrolled.found.is_some());
    assert_eq!(scrolled.steps as usize, swipes(&phone) - 1);

    let before = swipes(&phone);
    let report = control.scroll(scroll_to(Some("줄 12"))).await;
    assert_eq!((report.outcome, report.reason), (Outcome::NotSent, None));
    assert!(report.scrolled.unwrap().found.is_some());
    assert_eq!(swipes(&phone), before);
}

#[tokio::test(start_paused = true)]
async fn a_search_ends_at_the_end_of_the_list_or_at_the_limit() {
    let phone = phone();
    let control = start(&phone);
    let report = control.scroll(scroll_to(Some("없음"))).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert!(matches!(report.reason, Some(Reason::NotFound { .. })));
    assert_eq!(report.scrolled.unwrap().steps, 2);

    // A screen that never rests cannot be compared, so the count is the limit.
    at(&phone).restless = true;
    let began = Instant::now();
    let report = control.scroll(scroll_to(Some("없음"))).await;
    assert_eq!(report.change, Change::NotCompared);
    assert_eq!(report.scrolled.unwrap().steps, 10);
    assert!(began.elapsed() <= Limits::default().action);
}

#[tokio::test(start_paused = true)]
async fn a_swipe_cut_anywhere_is_unknown_and_the_finger_is_lifted() {
    for broken_at in [0, 1, 12, 25] {
        let phone = phone();
        at(&phone).broken = Some((broken_at, Break::Hang));
        let report = start(&phone).scroll(scroll_to(Some("없음"))).await;
        assert_eq!(report.outcome, Outcome::Unknown);
        assert_eq!(at(&phone).events.last(), Some(&Event::Up));
        assert_eq!(swipes(&phone), 1);
    }
}

// --- Typing ---

fn held_keys(phone: &Shared) -> Vec<u8> {
    let mut held = Vec::new();
    for event in &at(phone).events {
        match *event {
            Event::Key(k, true) => held.push(k),
            Event::Key(k, false) => held.retain(|h| *h != k),
            _ => {}
        }
    }
    held
}

const CAPS_LOCK: u8 = 0x39;
const RETURN: Event = Event::Key(0x28, true);

#[tokio::test(start_paused = true)]
async fn typed_text_is_read_back_before_return() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).field_after_keys = Some("안녕 wifi".into());
    let request = Type {
        submit: true,
        ..typing("안녕 wifi")
    };
    let report = start(&phone).type_text(request).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    let typed = report.typed.unwrap();
    assert_eq!(typed.before.as_deref(), Some(""));
    assert_eq!(typed.after.as_deref(), Some("안녕 wifi"));
    assert_eq!((typed.verdict, typed.returned), (Verdict::Exact, true));
    assert_eq!(typed.layout, Some(Layout::English));
    assert!(!at(&phone).has_keys, "the keyboard is still plugged in");
    assert_eq!(
        at(&phone).events.iter().filter(|e| **e == RETURN).count(),
        1
    );
    assert!(held_keys(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_space_waits_after_a_change_of_keyboard() {
    let phone = phone();
    at(&phone).elements = field();
    start(&phone).type_text(typing("가 ab 나 다 1 2")).await;
    let p = at(&phone);
    let (mut control, mut switched) = (false, None);
    let mut waits = Vec::new();
    for (event, time) in p.events.iter().zip(&p.times) {
        match *event {
            Event::Key(0xE0, down) => control = down,
            Event::Key(0x2C, true) if control => switched = Some(*time),
            Event::Key(0x2C, true) => waits.extend(switched.map(|at| *time - at)),
            _ => {}
        }
    }
    // Two changes, and spaces after "ab", "나", "다" and "1".
    assert_eq!(waits.len(), 4);
    assert!(
        waits.iter().all(|w| *w >= Duration::from_millis(2500)),
        "{waits:?}"
    );
}

/// The keys that went down, without modifiers.
fn pressed(phone: &Shared) -> Vec<u8> {
    let down = |e: &Event| match e {
        Event::Key(key, true) if *key < 0xE0 => Some(*key),
        _ => None,
    };
    at(phone).events.iter().filter_map(down).collect()
}

#[tokio::test(start_paused = true)]
async fn caps_lock_changes_the_keyboard_after_one_check() {
    let phone = phone();
    at(&phone).keyboard = Some(Layout::Korean);
    let control = start(&phone);
    let text = |text, layout| Type {
        field: Field::Vouched(layout),
        ..typing(text)
    };
    let report = control.type_text(text("가 a", Layout::Korean)).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert_eq!(report.typed.unwrap().layout, Some(Layout::English));
    // The check left the English keyboard on, so the text starts with a change.
    let typed = [CAPS_LOCK, CAPS_LOCK, 0x15, 0x0E, 0x2C, CAPS_LOCK, 0x04];
    assert_eq!(pressed(&phone), typed);
    assert_eq!(at(&phone).keyboard, Some(Layout::English));
    // Two for the check, and one before it and after it, for the field.
    let trees = at(&phone).trees_read;
    assert_eq!(trees, 4);
    let report = control.type_text(text("b 나", Layout::English)).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert_eq!(at(&phone).trees_read, trees + 1, "it was checked again");
    assert_eq!(at(&phone).keyboard, Some(Layout::Korean));
    assert!(held_keys(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_lost_press_of_caps_lock_does_not_fail_the_check() {
    let phone = phone();
    at(&phone).keyboard = Some(Layout::Korean);
    at(&phone).caps_lost = 1;
    let request = Type {
        field: Field::Vouched(Layout::Korean),
        ..typing("a")
    };
    start(&phone).type_text(request).await;
    assert_eq!(pressed(&phone), [CAPS_LOCK, CAPS_LOCK, 0x04]);
}

#[tokio::test(start_paused = true)]
async fn control_space_changes_the_keyboard_where_caps_lock_does_not() {
    // Without a keyboard on the screen, nobody could tell what Caps Lock did.
    for (keyboard, caps) in [(Some(Layout::Korean), 2), (None, 0)] {
        let phone = phone();
        at(&phone).keyboard = keyboard;
        at(&phone).caps_switches = false;
        let control = start(&phone);
        for _ in 0..2 {
            let request = Type {
                field: Field::Vouched(Layout::Korean),
                ..typing("a")
            };
            let report = control.type_text(request).await;
            assert_eq!(report.outcome, Outcome::Sent);
        }
        let pressed = pressed(&phone);
        assert_eq!(pressed.iter().filter(|k| **k == CAPS_LOCK).count(), caps);
        assert_eq!(pressed[caps..], [0x2C, 0x04, 0x2C, 0x04]);
        assert!(!at(&phone).caps_locked, "the capitals stay locked");
    }
}

fn vouched(text: &str, layout: Layout, seen: ShotId) -> Type {
    Type {
        seen: Some(seen),
        field: Field::Vouched(layout),
        ..typing(text)
    }
}

/// The phone shows a field that can be read, with this keyboard.
async fn on_a_page(page: Page, keyboard: Layout) -> (Shared, Control, ShotId) {
    let phone = phone();
    at(&phone).readable = false;
    at(&phone).page = Some(page);
    at(&phone).keyboard = Some(keyboard);
    let control = start(&phone);
    let seen = control.capture().await.unwrap().id;
    (phone, control, seen)
}

fn written(phone: &Shared) -> String {
    let p = at(phone);
    p.page.as_ref().unwrap().text(p.keyboard)
}

fn caps_presses(phone: &Shared) -> usize {
    let is_caps = |e: &&Event| **e == Event::Key(CAPS_LOCK, true);
    at(phone).events.iter().filter(is_caps).count()
}

#[tokio::test(start_paused = true)]
async fn what_was_typed_is_compared_with_the_field_and_not_passed_on() {
    let (phone, control, seen) = on_a_page(Page::holding("전에 "), Layout::Korean).await;
    let report = control
        .type_text(vouched("가 a 나", Layout::Korean, seen))
        .await;
    assert_eq!(
        (report.outcome, report.reason),
        (Outcome::Sent, Some(Reason::TextAdded))
    );
    assert_eq!(written(&phone), "전에 가 a 나");
    // The first letters after Caps Lock said that it works.
    assert_eq!(caps_presses(&phone), 2);
    let typed = report.typed.unwrap();
    assert_eq!(typed.verdict, Verdict::Exact);
    assert_eq!((typed.before, typed.after), (None, None));
    assert_eq!(typed.layout, Some(Layout::Korean));
}

/// As measured on an iPhone, where `HELLO` came out.
#[tokio::test(start_paused = true)]
async fn a_capital_after_a_change_of_keyboard_locks_no_capitals() {
    for (text, before) in [
        ("Hello 안녕 ok", Layout::Korean),
        ("Hello 안녕 Ok", Layout::English),
        ("안녕 iPhone 있다", Layout::Korean),
    ] {
        let (phone, control, seen) = on_a_page(Page::default(), before).await;
        let report = control.type_text(vouched(text, before, seen)).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(written(&phone), text);
        assert!(!at(&phone).caps_locked);
    }
}

#[tokio::test(start_paused = true)]
async fn shift_waits_from_caps_lock_release_even_across_a_quick_field_check() {
    for (text, before, delay) in [
        ("Hello 안녕 ok", Layout::Korean, 20),
        // The check ends at a space or after six keys. The next Shift is
        // in a new sequence, but the same keyboard is still connected.
        ("안녕 a Hello ok", Layout::Korean, 0),
        ("안녕 abcdefGit ok", Layout::Korean, 0),
        ("hi 가 까 ok", Layout::English, 0),
    ] {
        let (phone, control, seen) = on_a_page(Page::default(), before).await;
        at(&phone).caps_late = Duration::from_millis(delay);
        at(&phone).read_delay = Duration::ZERO;
        at(&phone).front_delay = Duration::ZERO;
        let report = control.type_text(vouched(text, before, seen)).await;
        assert_eq!(written(&phone), text);
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(report.typed.unwrap().verdict, Verdict::Exact);
        assert!(held_keys(&phone).is_empty());
        let p = at(&phone);
        assert!(!p.caps_locked);
        let mut events = p.events.iter().zip(&p.times);
        let (_, up) = events
            .find(|(e, _)| **e == Event::Key(CAPS_LOCK, false))
            .unwrap();
        let (_, shift) = events
            .find(|(e, _)| **e == Event::Key(keys::LEFT_SHIFT, true))
            .unwrap();
        assert!(*shift - *up >= Limits::default().caps_to_shift, "{text}");
    }
}

fn backspaces(phone: &Shared) -> usize {
    let deleted = Event::Key(keys::Stroke::BACKSPACE.key, true);
    at(phone).events.iter().filter(|e| **e == deleted).count()
}

#[tokio::test(start_paused = true)]
async fn when_the_first_change_of_the_keyboard_gets_lost_its_letters_are_typed_again() {
    for (start, text, most) in [
        (Layout::Korean, "나무 tree 각하", 4),
        (Layout::English, "tree 나무 a", 4),
    ] {
        let (phone, control, seen) = on_a_page(Page::holding("앞"), start).await;
        at(&phone).page.as_mut().unwrap().behind = " 뒤".into();
        at(&phone).caps_lost = 1;
        let report = control.type_text(vouched(text, start, seen)).await;
        assert_eq!(written(&phone), format!("앞{text} 뒤"));
        assert_eq!(
            (report.outcome, report.reason),
            (Outcome::Sent, Some(Reason::TextAdded))
        );
        assert!((1..=most).contains(&backspaces(&phone)));
        assert!(!report.text_deleted && !report.keyboard_left);
        assert_eq!(report.typed.unwrap().layout, at(&phone).keyboard);
    }
}

#[tokio::test(start_paused = true)]
async fn deleting_stops_before_it_reaches_the_text_of_another_field() {
    // Two are enough for these letters.
    for after in 1..=2 {
        let (phone, control, seen) = on_a_page(Page::holding("앞"), Layout::Korean).await;
        at(&phone).caps_lost = 1;
        let watched = phone.clone();
        tokio::spawn(async move {
            wait_while!(backspaces(&watched) < after, Duration::from_millis(1));
            at(&watched).page = Some(Page {
                name: Some("Other".into()),
                ..Page::holding("다른 칸의 글")
            });
        });
        let report = control
            .type_text(vouched("가 abcd", Layout::Korean, seen))
            .await;
        assert_eq!(written(&phone), "다른 칸의 글", "{after}");
        assert_eq!(backspaces(&phone), after);
        assert_eq!(report.outcome, Outcome::Unknown);
        assert_eq!(report.reason, Some(Reason::FieldChanged));
        assert!(report.text_deleted);
    }
}

#[tokio::test(start_paused = true)]
async fn a_hint_in_an_empty_field_is_not_taken_for_text() {
    let search = |text: &str| Page {
        name: Some("Search".into()),
        ..Page::holding(text)
    };
    for (page, text, reason) in [
        // The first key replaces the hint.
        (
            Page {
                selected: "Search".into(),
                ..search("")
            },
            "가 a",
            None,
        ),
        // Whether this is the hint or the text, nobody can tell.
        (
            Page {
                selected: "Search".into(),
                ..search("")
            },
            "Search",
            Some(Reason::NotConfirmed),
        ),
        (search(""), "Search", None),
    ] {
        let (_phone, control, seen) = on_a_page(page, Layout::English).await;
        let report = control
            .type_text(vouched(text, Layout::English, seen))
            .await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, reason));
    }
}

#[tokio::test(start_paused = true)]
async fn a_missing_starting_value_cannot_turn_partial_or_lost_letters_into_an_exact_match() {
    for (before, sent) in [("a", "aabc"), ("abc", "abcabc")] {
        for (search, omitted) in [(false, false), (true, false), (false, true), (true, true)] {
            let page = Page {
                quick_omits_value: true,
                omits_value: omitted,
                is_search: search,
                replaces: Some((sent, "abc")),
                ..Page::holding(before)
            };
            let (phone, control, seen) = on_a_page(page, Layout::English).await;
            at(&phone).during_second_tree = Some(|p| p.page.as_mut().unwrap().omits_value = false);
            let report = control
                .type_text(vouched("abc", Layout::English, seen))
                .await;
            assert_eq!(written(&phone), "abc");
            assert_eq!(report.reason, Some(Reason::NotConfirmed));
            assert_eq!(report.typed.unwrap().verdict, Verdict::NotCompared);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_starting_value_permits_neither_a_probe_nor_a_deletion() {
    let page = Page {
        omits_value: true,
        ..Page::holding("abc")
    };
    let (phone, control, seen) = on_a_page(page, Layout::English).await;
    let report = control
        .type_text(vouched("a 가 and more", Layout::English, seen))
        .await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::NotConfirmed));
    assert_eq!(written(&phone), "abc");

    let page = Page {
        omits_value: true,
        ..address()
    };
    let (phone, control, mut batch) = safari_bar(true, page).await;
    batch.steps.push(Step::Key(Key::Backspace));
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::NotConfirmed);
}

#[tokio::test(start_paused = true)]
async fn a_full_read_after_a_keyboard_switch_can_reveal_a_secure_field() {
    for reading in [2, 3] {
        let (phone, control, seen) = on_a_page(Page::default(), Layout::English).await;
        at(&phone).during_second_tree = Some(|p| {
            p.page.as_mut().unwrap().quick_omits_value = true;
        });
        at(&phone).during_later_tree = Some((reading, |p| {
            p.page.as_mut().unwrap().identifier = Some("login_pin".into());
        }));
        let report = control
            .type_text(vouched("a 가 and more", Layout::English, seen))
            .await;
        assert_eq!(written(&phone), "a 가");
        assert_eq!(backspaces(&phone), 0);
        assert_eq!(report.outcome, Outcome::Unknown);
        assert_eq!(report.reason, Some(Reason::SecureField));
        assert_eq!(at(&phone).trees_read, reading);
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_identifier_on_the_final_read_overrules_an_exact_value() {
    let secret: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    let other: Then = |p| p.page.as_mut().unwrap().identifier = Some("other".into());
    let incomplete: Then = |p| tree_of(p).has_ids = false;
    for (change, why) in [
        (secret, Reason::SecureField),
        (other, Reason::FieldChanged),
        (incomplete, Reason::FieldUnclear),
    ] {
        let page = Page {
            identifier: None,
            quick_omits_value: false,
            ..address()
        };
        let (phone, control, batch) = safari_bar(true, page).await;
        at(&phone).during_later_tree = Some((4, change));
        let report = control.batch(batch).await;
        assert_eq!(written(&phone), "서울");
        assert_eq!(at(&phone).trees_read, 4);
        assert_eq!(stop(&report), (1, Outcome::Unknown, why));
        assert!(report.stopped.unwrap().report.typed.is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_without_an_identifier_can_still_be_confirmed_in_four_readings() {
    for quick_omits_value in [false, true] {
        let page = Page {
            identifier: None,
            quick_omits_value,
            ..address()
        };
        let (phone, control, batch) = safari_bar(true, page).await;
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None);
        assert_eq!(
            report.done[1].typed.as_ref().unwrap().verdict,
            Verdict::Exact
        );
        assert_eq!(at(&phone).trees_read, 4);
    }
}

#[tokio::test(start_paused = true)]
async fn a_full_retry_for_a_missing_value_must_check_the_new_identifier() {
    let secret: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    let other: Then = |p| p.page.as_mut().unwrap().identifier = Some("other".into());
    for (change, why) in [(secret, Reason::SecureField), (other, Reason::FieldChanged)] {
        let page = Page {
            omit_value_at: Some(4),
            identifier: None,
            ..address()
        };
        let (phone, control, mut batch) = safari_bar(true, page).await;
        batch.steps.push(Step::Key(Key::Left));
        at(&phone).during_later_tree = Some((5, change));
        let report = control.batch(batch).await;
        assert_eq!(stop(&report), (1, Outcome::Unknown, why));
        assert_eq!(presses(&phone, keys::Stroke::LEFT), 0);
        assert_eq!(at(&phone).trees_read, 5);
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_that_shows_only_dots_gets_no_key_whatever_its_name() {
    let page = Page {
        name: Some("••••".into()),
        ..Page::holding("••••")
    };
    let (phone, control, seen) = on_a_page(page, Layout::English).await;
    let report = control.type_text(vouched("a", Layout::English, seen)).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::SecureField));
}

#[tokio::test(start_paused = true)]
async fn an_empty_screen_for_a_moment_does_not_stop_typing() {
    let hide: Then = |p| p.page.as_mut().unwrap().unread = 4;
    // Before the first key, after the first letters and at the end.
    for reading in 0..=2 {
        let (phone, control, seen) = on_a_page(Page::default(), Layout::Korean).await;
        at(&phone).read_delay = Duration::from_millis(200);
        match reading {
            0 => hide(&mut at(&phone)),
            reading => at(&phone).during_later_tree = Some((reading + 1, hide)),
        }
        let report = control
            .type_text(vouched("가 a 나", Layout::Korean, seen))
            .await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(report.typed.unwrap().verdict, Verdict::Exact);
        assert_eq!(written(&phone), "가 a 나");
        assert_eq!(at(&phone).page.as_ref().unwrap().unread, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn deleting_stops_when_a_syllable_comes_apart_in_another_way() {
    let (phone, control, seen) = on_a_page(Page::holding("앞"), Layout::Korean).await;
    at(&phone).page.as_mut().unwrap().behind = " 뒤".into();
    at(&phone).caps_lost = 1;
    let report = control
        .type_text(vouched("가ab", Layout::Korean, seen))
        .await;
    assert_eq!(written(&phone), "앞가ㅁ 뒤");
    assert_eq!(backspaces(&phone), 1);
    assert!(report.is_partial() && report.text_deleted);
}

#[tokio::test(start_paused = true)]
async fn when_a_later_change_of_the_keyboard_gets_lost_nothing_is_deleted() {
    let (phone, control, seen) = on_a_page(Page::holding("앞"), Layout::Korean).await;
    let report = control
        .type_text(vouched("가 a", Layout::Korean, seen))
        .await;
    assert_eq!(report.reason, Some(Reason::TextAdded));
    at(&phone).caps_lost = 1;
    let seen = control.capture().await.unwrap().id;
    let report = control
        .type_text(vouched(" 나", Layout::English, seen))
        .await;
    assert_eq!(written(&phone), "앞가 a sk");
    assert_eq!(report.reason, Some(Reason::OtherText));
    assert!(report.is_partial() && report.keyboard_left);
    assert_eq!(report.typed.unwrap().layout, None);
    assert_eq!(backspaces(&phone), 0);
}

/// What a person, the iPhone or the app does to the field while it is typed into.
const OTHERS: [(&str, Then); 4] = [
    ("the 글", |p| edit(p, |text| text.replace("teh", "the"))),
    ("사람 teh 글", |p| edit(p, |text| format!("사람 {text}"))),
    ("새로 쓴 글", |p| edit(p, |_| "새로 쓴 글".into())),
    (" 이어 쓴 글", |p| edit(p, |text| text + " 이어 쓴 글")),
];

fn edit(p: &mut Phone, change: impl FnOnce(String) -> String) {
    let keyboard = p.keyboard;
    let page = p.page.as_mut().unwrap();
    page.finish(keyboard);
    page.done = change(std::mem::take(&mut page.done));
}

#[tokio::test(start_paused = true)]
async fn what_others_wrote_is_never_deleted() {
    let phones: [fn(&mut Phone); 3] = [|_| {}, |p| p.caps_lost = 1, |p| p.caps_switches = false];
    let texts = [
        (Layout::Korean, "가 ab 나"),
        (Layout::English, "a 나무 b"),
        (Layout::English, "plain"),
    ];
    for (set_up, (start, text)) in phones.iter().flat_map(|p| texts.map(|t| (p, t))) {
        for (theirs, change) in OTHERS {
            // At every reading that may come, until one is too late.
            for reading in 2.. {
                let page = Page::holding("teh 글");
                let (phone, control, seen) = on_a_page(page, start).await;
                set_up(&mut at(&phone));
                at(&phone).during_later_tree = Some((reading, change));
                let report = control.type_text(vouched(text, start, seen)).await;
                let now = written(&phone);
                if at(&phone).during_later_tree.is_some() {
                    assert_eq!(
                        (now, report.reason),
                        (format!("teh 글{text}"), Some(Reason::TextAdded))
                    );
                    assert!(reading > 2);
                    break;
                }
                let case = format!("{theirs}, {text}, {reading}: {now}, {report:?}");
                assert!(now.contains(theirs), "{case}");
                assert_eq!(report.reason, Some(Reason::OtherText), "{case}");
                assert!(report.is_partial(), "{case}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_selected_text_that_the_letters_replaced_costs_no_more() {
    for lost in 0..=1 {
        for (start, text) in [(Layout::Korean, "가 ab"), (Layout::English, "ab")] {
            let page = Page {
                selected: "세상".into(),
                ..Page::holding("안녕 ")
            };
            let (phone, control, seen) = on_a_page(page, start).await;
            at(&phone).caps_lost = lost;
            let report = control.type_text(vouched(text, start, seen)).await;
            assert!(written(&phone).starts_with("안녕 "));
            assert_eq!(report.reason, Some(Reason::OtherText));
            assert!(report.is_partial());
            assert_eq!(backspaces(&phone), 0);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn deleting_stops_at_once_when_the_cursor_is_somewhere_else() {
    let (phone, control, seen) = on_a_page(Page::holding("앞"), Layout::Korean).await;
    at(&phone).caps_lost = 1;
    // The text stays the same, but the cursor is not behind it any more.
    at(&phone).during_later_tree = Some((3, |p| {
        let keyboard = p.keyboard;
        let page = p.page.as_mut().unwrap();
        page.finish(keyboard);
        page.behind = page.done.split_off("앞".len());
    }));
    let report = control
        .type_text(vouched("가 abcd", Layout::Korean, seen))
        .await;
    assert_eq!(backspaces(&phone), 1);
    assert_eq!(report.reason, Some(Reason::OtherText));
    assert!(report.is_partial() && report.text_deleted);
    let left: Vec<_> = report.left_behind().collect();
    assert!(left.contains(&"Some of the text in the field may be deleted"));
}

#[tokio::test(start_paused = true)]
async fn where_caps_lock_locks_the_capitals_the_text_is_right_and_they_are_unlocked() {
    for (start, text) in [
        (Layout::Korean, "Hello 안녕 ok"),
        (Layout::Korean, "가나 abc 다"),
        (Layout::English, "abc 가나 de"),
    ] {
        let (phone, control, seen) = on_a_page(Page::default(), start).await;
        at(&phone).caps_switches = false;
        let report = control.type_text(vouched(text, start, seen)).await;
        assert_eq!(written(&phone), text);
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(caps_presses(&phone), 2);
        assert!(!at(&phone).caps_locked);
    }
}

#[tokio::test(start_paused = true)]
async fn what_the_app_changes_on_its_own_is_told_apart_from_wrong_text() {
    for (replaces, reason) in [
        (("...", "…"), Reason::Restyled),
        (("wait", "salt"), Reason::WordsChanged(vec![1])),
        (("wait", "I know"), Reason::OtherText),
    ] {
        let page = Page {
            replaces: Some(replaces),
            ..Page::default()
        };
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        let report = control
            .type_text(vouched("wait...", Layout::English, seen))
            .await;
        assert_eq!(report.outcome, Outcome::Sent);
        assert_eq!(report.reason, Some(reason));
        assert_eq!(backspaces(&phone), 0);
    }
}

fn presses(phone: &Shared, stroke: keys::Stroke) -> usize {
    let pressed = Event::Key(stroke.key, true);
    at(phone).events.iter().filter(|e| **e == pressed).count()
}

fn keeping(text: &str, seen: ShotId) -> Type {
    Type {
        method: Method::KeepWords,
        ..vouched(text, Layout::English, seen)
    }
}

fn multiline(text: &str, seen: ShotId) -> Type {
    Type {
        seen: Some(seen),
        field: Field::Focused,
        method: Method::Multiline,
        ..typing(text)
    }
}

#[tokio::test(start_paused = true)]
async fn multiline_checks_each_return_and_never_replays_it_on_a_lost_switch() {
    for (text, lost) in [("one\r\n가\n\ntwo", 1), ("\na\n", 0), ("1\n2", 0)] {
        let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
        at(&phone).caps_lost = lost;
        let report = control.type_text(multiline(text, seen)).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(written(&phone), text.replace("\r\n", "\n"));
        assert_eq!(
            presses(&phone, keys::Stroke::RETURN),
            text.matches('\n').count()
        );
        assert!(!at(&phone).events.contains(&Event::Paste));
        let typed = report.typed.unwrap();
        assert!(typed.returned);
        assert_eq!(typed.verdict, Verdict::Exact);
        assert_eq!((typed.before, typed.after), (None, None));
    }
}

#[tokio::test(start_paused = true)]
async fn multiline_needs_an_explicit_empty_value_before_and_after_arming() {
    fn omit(p: &mut Phone) {
        p.page.as_mut().unwrap().omits_value = true;
    }
    fn repeat_name(p: &mut Phone) {
        let page = p.page.as_mut().unwrap();
        page.done = page.name.clone().unwrap();
    }
    for change in [omit as Then, repeat_name] {
        for before in [true, false] {
            let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
            if before {
                change(&mut at(&phone));
                at(&phone).at_arm.push_back(|p| p.page = Some(message("")));
            } else {
                at(&phone).at_arm.push_back(change);
            }
            let report = control.type_text(multiline("\nnext", seen)).await;
            assert_not_sent(&report, &phone);
            assert_eq!(presses(&phone, keys::Stroke::RETURN), 0);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn multiline_refuses_the_whole_request_before_the_first_key() {
    for (page, text) in [
        (message(""), "one\n→"),
        (message(""), "one\nㄱㅏ"),
        (message(""), "one\rtwo"),
        (message("already here"), "one\ntwo"),
        (
            Page {
                is_search: true,
                ..message("")
            },
            "one\ntwo",
        ),
        (
            Page {
                is_password: true,
                ..message("")
            },
            "one\ntwo",
        ),
    ] {
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        let report = control.type_text(multiline(text, seen)).await;
        assert_not_sent(&report, &phone);
        assert!(!format!("{report:?}").contains(['→', 'ㄱ']));
    }
    for method in [Method::Keys, Method::KeepWords] {
        let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
        let report = control
            .type_text(Type {
                method,
                ..multiline("one\ntwo", seen)
            })
            .await;
        assert_not_sent(&report, &phone);
        assert_eq!(
            report.reason,
            Some(Reason::CannotType(keys::Refused::LineBreak))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn no_more_keys_when_the_app_changes_a_line_or_uses_return_for_something_else() {
    for (replace, returns, reason) in [
        (("one", "One"), 0, Reason::ReturnHeldBack),
        (("\n", ""), 1, Reason::NotConfirmed),
    ] {
        let page = Page {
            replaces: Some(replace),
            ..message("")
        };
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        let report = control.type_text(multiline("one\ntwo", seen)).await;
        assert_eq!(
            (report.outcome, report.reason),
            (Outcome::Unknown, Some(reason))
        );
        assert_eq!(presses(&phone, keys::Stroke::RETURN), returns);
        assert!(!written(&phone).contains("two"));
        assert!(held_keys(&phone).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn multiline_checks_the_app_again_before_return() {
    let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
    at(&phone).front_after_keys = Some(Front::Home);
    let report = control.type_text(multiline("1\n2", seen)).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(written(&phone), "1");
    assert_eq!(presses(&phone, keys::Stroke::RETURN), 0);
    assert!(held_keys(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_symbol_needs_an_explicit_paste_and_a_non_secret_field() {
    for (paste, secret) in [(false, false), (true, true), (true, false)] {
        let page = Page {
            is_password: secret,
            ..message("")
        };
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        let mut request = vouched("private → text", Layout::English, seen);
        if paste {
            request.method = Method::Paste;
        }
        let report = control.type_text(request).await;
        if paste && !secret {
            assert_eq!(at(&phone).events[0], Event::Paste);
            assert_eq!(presses(&phone, keys::Stroke::PASTE), 1);
            assert_eq!(report.reason, Some(Reason::NotConfirmed));
        } else {
            assert_not_sent(&report, &phone);
            let why = if secret {
                Reason::SecureField
            } else {
                Reason::CannotType(keys::Refused::Characters(vec![9]))
            };
            assert_eq!(report.reason, Some(why));
        }
        assert!(!format!("{report:?}").contains("private"));
    }
}

#[tokio::test(start_paused = true)]
async fn paste_rechecks_identifiers_and_security_after_arming() {
    let changes: [(Then, Reason); 5] = [
        (
            |p| p.page.as_mut().unwrap().identifier = Some("pin_code".into()),
            Reason::SecureField,
        ),
        (
            |p| p.page.as_mut().unwrap().identifier = Some("other".into()),
            Reason::FieldChanged,
        ),
        (
            |p| p.page.as_mut().unwrap().identifier = None,
            Reason::FieldChanged,
        ),
        (
            |p| p.page.as_mut().unwrap().is_password = true,
            Reason::SecureField,
        ),
        (|p| tree_of(p).has_ids = false, Reason::FieldUnclear),
    ];
    for (change, why) in changes {
        let page = Page {
            identifier: Some("message".into()),
            ..message("")
        };
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        at(&phone).at_arm.push_back(change);
        let report = control
            .type_text(Type {
                method: Method::Paste,
                ..vouched("→", Layout::English, seen)
            })
            .await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(why));
    }
}

#[tokio::test(start_paused = true)]
async fn paste_also_rechecks_the_field_on_a_readable_screen() {
    let changes: [Then; 3] = [
        |p| p.elements[0].secure = true,
        |p| p.elements[0].id = Some("pin_code".into()),
        |p| p.elements[0].id = Some("other".into()),
    ];
    for change in changes {
        let phone = phone();
        at(&phone).elements = field();
        at(&phone).at_arm.push_back(change);
        let report = start(&phone)
            .type_text(Type {
                method: Method::Paste,
                ..typing("→")
            })
            .await;
        assert_not_sent(&report, &phone);
    }
}

#[tokio::test(start_paused = true)]
async fn paste_stops_on_a_round_trip_before_the_clipboard_or_either_key() {
    fn round_trip(p: &mut Phone) {
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::Home);
        tell(heard, here_front());
    }
    for when in ["arm", "clipboard", "writing", "command", "v", "never"] {
        let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
        let heard = Publisher::default();
        tell(&heard, here_front());
        at(&phone).heard = Some(heard);
        if when == "arm" {
            at(&phone).at_arm.push_back(round_trip);
        } else if when == "writing" {
            at(&phone).during_clipboard = Some(round_trip);
        }
        let copy = phone.clone();
        let control = control.asking_first(move || {
            let mut p = at(&copy);
            if matches!(
                (when, p.events.as_slice()),
                ("clipboard", [])
                    | ("command", [Event::Paste])
                    | ("v", [Event::Paste, Event::Key(keys::LEFT_COMMAND, true)])
            ) {
                round_trip(&mut p);
            }
            Ok(())
        });
        let report = control
            .type_text(Type {
                method: Method::Paste,
                ..vouched("→", Layout::English, seen)
            })
            .await;
        assert!(held_keys(&phone).is_empty());
        if when == "never" {
            assert_eq!(presses(&phone, keys::Stroke::PASTE), 1);
            continue;
        }
        assert_eq!(report.reason, Some(Reason::Interrupted), "{when}");
        if matches!(when, "arm" | "clipboard") {
            assert_not_sent(&report, &phone);
        } else {
            assert_eq!(report.outcome, Outcome::Unknown);
            let mut expected = vec![Event::Paste];
            if when == "v" {
                expected.push(Event::Key(keys::LEFT_COMMAND, true));
                expected.push(Event::Key(keys::LEFT_COMMAND, false));
            }
            assert_eq!(at(&phone).events, expected, "{when}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn words_are_only_kept_where_nothing_is_suggested() {
    let named = |name: &str| Page {
        name: Some(name.into()),
        ..Page::default()
    };
    let of_kind = |is_search, is_password| Page {
        is_search,
        is_password,
        ..message("")
    };
    let with_id = Page {
        identifier: Some("URLField".into()),
        ..message("")
    };
    let suggests = Some(Reason::NoWordsKept { suggests: true });
    let unclear = Some(Reason::NoWordsKept { suggests: false });
    let secret = Some(Reason::SecureField);
    for (page, reason) in [
        (of_kind(true, false), &suggests),
        (named("Address"), &suggests),
        (named("주소 또는 검색어"), &suggests),
        (named("To:"), &suggests),
        (with_id, &suggests),
        (named("Address, Straße"), &suggests),
        (named("Straße"), &unclear),
        (named("Text field"), &unclear),
        (Page::default(), &unclear),
        (of_kind(false, true), &secret),
        (named("Password"), &secret),
        (named("Add to note"), &None),
        (named("메시지"), &None),
    ] {
        let name = page.name.clone();
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        let report = control.type_text(keeping("use grep now", seen)).await;
        assert_eq!(&report.reason, reason, "{name:?}");
        assert_eq!(key_downs(&phone).is_empty(), reason.is_some(), "{name:?}");
        let sent = report.outcome == Outcome::Sent;
        assert_eq!(sent, reason.is_none(), "{name:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn kept_words_go_where_the_cursor_is() {
    let page = |loses_right| Page {
        done: "before ".into(),
        behind: " after".into(),
        loses_right,
        ..message("")
    };
    let (phone, control, seen) = on_a_page(page(false), Layout::English).await;
    let report = control.type_text(keeping("use grep, now", seen)).await;
    // The field held something before.
    let added = Some(Reason::TextAdded);
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, added));
    assert_eq!(written(&phone), "before use grep, now after");

    // The rest of the text is one letter off then, and it says so.
    let (phone, control, seen) = on_a_page(page(true), Layout::English).await;
    let report = control.type_text(keeping("use grep, now", seen)).await;
    assert_ne!(written(&phone), "before use grep, now after");
    assert!(report.is_partial(), "{:?}", report.reason);
}

#[tokio::test(start_paused = true)]
async fn a_cut_between_the_two_keys_of_a_word_is_told() {
    let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
    let typing = tokio::spawn({
        let control = control.clone();
        async move { control.type_text(keeping("use grep now", seen)).await }
    });
    wait_while!(
        presses(&phone, keys::Stroke::LEFT) == 0,
        Duration::from_millis(1)
    );
    control.hand_over("taken_over").await;
    let report = typing.await.unwrap();
    assert_eq!(presses(&phone, keys::Stroke::RIGHT), 0);
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(report.cursor_left);
    let said: Vec<_> = report.left_behind().collect();
    assert!(said.iter().any(|said| said.contains("cursor")), "{said:?}");
}

#[tokio::test(start_paused = true)]
async fn words_are_kept_from_auto_correction_only_when_asked() {
    for (method, text, start, corrects, reason) in [
        (
            Method::Keys,
            "use grep now",
            Layout::English,
            ("grep", "Greg"),
            Some(Reason::WordsChanged(vec![2])),
        ),
        (
            Method::KeepWords,
            "use grep now",
            Layout::English,
            ("grep", "Greg"),
            None,
        ),
        (
            Method::KeepWords,
            "내일 뵈요 ok",
            Layout::Korean,
            ("뵈요", "봬요"),
            None,
        ),
    ] {
        let page = Page {
            corrects: Some(corrects),
            ..message("")
        };
        let (phone, control, seen) = on_a_page(page, start).await;
        let text = Type {
            method,
            ..vouched(text, start, seen)
        };
        let report = control.type_text(text.clone()).await;
        assert_eq!((report.outcome, &report.reason), (Outcome::Sent, &reason));
        assert_eq!(written(&phone) == text.text, reason.is_none());
        let words = text.text.split(' ').count();
        let kept = if method == Method::KeepWords {
            words - 1
        } else {
            0
        };
        for arrow in [keys::Stroke::LEFT, keys::Stroke::RIGHT] {
            assert_eq!(presses(&phone, arrow), kept, "{method:?}");
        }
    }
}

/// The first letters after a change of the keyboard may be deleted again. Then the cursor
/// has to be right behind them.
#[tokio::test(start_paused = true)]
async fn keeping_words_does_not_get_in_the_way_of_a_lost_change_of_the_keyboard() {
    for (switches, lost) in [(true, 1), (false, 0)] {
        for text in ["가나 abc 다", "가 ohands 나", "가 letters 나"] {
            let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
            at(&phone).caps_switches = switches;
            at(&phone).caps_lost = lost;
            let report = control
                .type_text(Type {
                    method: Method::KeepWords,
                    ..vouched(text, Layout::Korean, seen)
                })
                .await;
            assert_eq!(written(&phone), text);
            assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
            assert!(backspaces(&phone) > 0);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_that_already_held_something_is_told_without_saying_what() {
    let selected = Page {
        selected: "https://old.example".into(),
        ..Page::default()
    };
    for (page, holds, reason) in [
        (Page::holding("old "), "old new", Some(Reason::TextAdded)),
        (Page::holding("  "), "  new", None),
        (Page::default(), "new", None),
        // An address bar selects what it holds, and the first letter replaces that.
        (selected, "new", None),
    ] {
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        let report = control
            .type_text(vouched("new", Layout::English, seen))
            .await;
        assert_eq!(written(&phone), holds);
        assert_eq!((report.outcome, &report.reason), (Outcome::Sent, &reason));
        assert!(!report.is_partial() && !format!("{report:?}").contains("old"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_goes_on_and_names_the_text_that_was_added() {
    for (held, added) in [("old ", Some(0)), ("", None)] {
        let (phone, control, seen) = on_a_page(message(held), Layout::English).await;
        let steps = seen_steps(Some(seen), [enter("one", Field::Focused), point()]);
        let report = control.batch(steps).await;
        assert!(report.stopped.is_none(), "{:?}", report.stopped);
        assert_eq!(written(&phone), format!("{held}one"));
        assert_eq!(report.added_to(), added);
    }
}

#[tokio::test(start_paused = true)]
async fn return_waits_for_a_look_when_the_app_completed_the_text_later() {
    let returned = |phone: &Shared| at(phone).events.contains(&Event::Key(0x28, true));
    for completes in [true, false] {
        let (phone, control, seen) = on_a_page(Page::default(), Layout::English).await;
        let report = control
            .type_text(vouched("exam", Layout::English, seen))
            .await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        if completes {
            at(&phone).page.as_mut().unwrap().behind = "ple.com".into();
        }
        let look = async || control.capture().await.unwrap().id;
        let enter = |seen| KeyPress {
            seen: Some(seen),
            ..key(Key::Return)
        };
        let report = control.press_key(enter(look().await)).await;
        assert_eq!(returned(&phone), !completes);
        if completes {
            assert_eq!(report.reason, Some(Reason::ChangedSince));
            assert_eq!(report.outcome, Outcome::NotSent);
            // The caller has looked and wants it.
            let report = control.press_key(enter(look().await)).await;
            assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
            assert!(returned(&phone));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn no_key_goes_to_a_password_field() {
    let page = Page {
        is_password: true,
        ..Page::default()
    };
    let (phone, control, seen) = on_a_page(page, Layout::English).await;
    let report = control
        .type_text(vouched("a 가", Layout::English, seen))
        .await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::SecureField));
}

#[tokio::test(start_paused = true)]
async fn typing_stops_when_the_keyboard_goes_to_another_field() {
    // Once the first letters after Caps Lock are out.
    let in_another: Then = |p| {
        p.page = Some(Page {
            name: Some("Other".into()),
            ..Page::default()
        });
    };
    let in_a_password: Then = |p| {
        p.page = Some(Page {
            is_password: true,
            ..Page::default()
        });
    };
    for (moves, reason) in [
        (in_another, Reason::FieldChanged),
        (in_a_password, Reason::SecureField),
    ] {
        let (phone, control, seen) = on_a_page(Page::default(), Layout::English).await;
        at(&phone).during_second_tree = Some(moves);
        let report = control
            .type_text(vouched("a 가 and more", Layout::English, seen))
            .await;
        assert_eq!(report.outcome, Outcome::Unknown);
        assert_eq!(report.reason, Some(reason));
        assert!(report.keyboard_left);
        assert_eq!(written(&phone), "");
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_that_moves_is_known_by_the_text_it_holds() {
    let moves: Then = |p| p.page.as_mut().unwrap().moved = 40.0;
    for (text, replaces, outcome, reason) in [
        ("wait 가 and more", None, Outcome::Sent, None),
        ("ohand", None, Outcome::Sent, None),
        (
            "use ohand",
            Some(("ohand", "oh and")),
            Outcome::Sent,
            Some(Reason::WordsChanged(vec![2])),
        ),
        // Too short to tell it from another field.
        ("ab", None, Outcome::Unknown, Some(Reason::FieldChanged)),
        (
            "ohand",
            Some(("ohand", "weather")),
            Outcome::Unknown,
            Some(Reason::FieldChanged),
        ),
    ] {
        let page = Page {
            replaces,
            ..Page::default()
        };
        let (phone, control, seen) = on_a_page(page, Layout::English).await;
        at(&phone).during_second_tree = Some(moves);
        let report = control
            .type_text(vouched(text, Layout::English, seen))
            .await;
        assert_eq!((report.outcome, report.reason), (outcome, reason), "{text}");
        assert_eq!(at(&phone).page.as_ref().unwrap().moved, 40.0);
    }
}

/// As on a web page in Safari, where the field had an empty name or none, and the other one
/// once it held something.
const UNNAMED: [[Option<&str>; 2]; 2] = [[Some(""), None], [None, Some("")]];

#[tokio::test(start_paused = true)]
async fn a_field_without_a_name_is_the_same_one_with_a_text_in_it() {
    for unnamed in UNNAMED {
        for text in ["Hello 안녕 ok", "a 가", "a"] {
            let page = Page {
                unnamed: Some(unnamed),
                ..Page::default()
            };
            let (phone, control, seen) = on_a_page(page, Layout::English).await;
            let report = control
                .type_text(vouched(text, Layout::English, seen))
                .await;
            assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
            assert_eq!(written(&phone), text);
            // Return is only for what was typed there.
            at(&phone).page.as_mut().unwrap().behind = " more".into();
            let seen = control.capture().await.unwrap().id;
            let enter = KeyPress {
                seen: Some(seen),
                ..key(Key::Return)
            };
            let report = control.press_key(enter).await;
            assert_eq!(report.reason, Some(Reason::ChangedSince), "{text}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn another_field_without_a_name_gets_nothing_more() {
    const TEXT: &str = "a 가 and more";
    // Once the first letters after Caps Lock are out: it is in the same place, or only as
    // wide, and holds nothing, something else, or too little to tell.
    for (holds, lower) in [
        ("", 0.0),
        ("b 나", 0.0),
        ("", 60.0),
        ("b 나", 60.0),
        ("a 가", 60.0),
    ] {
        for unnamed in UNNAMED {
            let page = Page {
                unnamed: Some(unnamed),
                ..Page::default()
            };
            let (phone, control, seen) = on_a_page(page, Layout::English).await;
            // It says that it has no name in the other way, so that way tells nothing.
            let other = Page {
                unnamed: Some([unnamed[1]; 2]),
                lower,
                ..Page::holding(holds)
            };
            at(&phone).next_page = Some((other, |_| {}));
            at(&phone).during_second_tree = Some(show_page);
            let before = pressed(&phone).len();
            let report = control
                .type_text(vouched(TEXT, Layout::English, seen))
                .await;
            assert_eq!(report.outcome, Outcome::Unknown, "{holds} {lower}");
            assert_eq!(report.reason, Some(Reason::FieldChanged), "{holds} {lower}");
            // Only the first letters went out, and not the rest.
            assert!(pressed(&phone).len() - before < 8, "{holds} {lower}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_without_a_name_may_grow_upwards_with_its_text() {
    let grows: Then = |p| p.page.as_mut().unwrap().lower = -20.0;
    for unnamed in UNNAMED {
        for (text, outcome, reason) in [
            ("wait 가 and more", Outcome::Sent, None),
            // Too short to tell it from the field above.
            ("ab", Outcome::Unknown, Some(Reason::FieldChanged)),
        ] {
            let page = Page {
                unnamed: Some(unnamed),
                ..Page::default()
            };
            let (phone, control, seen) = on_a_page(page, Layout::English).await;
            at(&phone).during_second_tree = Some(grows);
            let report = control
                .type_text(vouched(text, Layout::English, seen))
                .await;
            assert_eq!((report.outcome, report.reason), (outcome, reason), "{text}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn typing_stops_after_a_long_press_of_caps_lock() {
    let (phone, control, seen) = on_a_page(Page::default(), Layout::English).await;
    at(&phone).caps_late = Duration::from_millis(80);
    let report = control
        .type_text(vouched("a 가", Layout::English, seen))
        .await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(report.reason, Some(Reason::CapsHeld));
    assert!(report.keyboard_left);
    assert_eq!(written(&phone), "a ");
    assert_eq!(
        caps_presses(&phone),
        1,
        "nobody knows what another one does"
    );
    assert!(held_keys(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_check_that_is_stopped_tells_of_the_keyboard_and_of_no_letters() {
    let phone = phone();
    at(&phone).keyboard = Some(Layout::Korean);
    let control = start(&phone);
    at(&phone).front_after_keys = Some(Front::Home);
    let report = control
        .type_text(Type {
            field: Field::Vouched(Layout::Korean),
            ..typing("a")
        })
        .await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(report.keyboard_left);
    assert!(!report.letters_follow);
    assert_eq!(pressed(&phone), [CAPS_LOCK]);
}

#[tokio::test(start_paused = true)]
async fn after_connecting_again_caps_lock_is_looked_at_again() {
    let (phone, control, seen) = on_a_page(Page::default(), Layout::Korean).await;
    let report = control
        .type_text(vouched("가 a", Layout::Korean, seen))
        .await;
    assert_eq!(report.reason, None);
    at(&phone).caps_switches = false;
    at(&phone).front_lost = true;
    let _ = control.capture().await;
    let _ = control.front().await;
    sleep(Duration::from_secs(30)).await;
    assert!(at(&phone).connected_at.len() > 1);
    at(&phone).page = Some(Page::default());
    let seen = control.capture().await.unwrap().id;
    let report = control
        .type_text(vouched("a 가", Layout::English, seen))
        .await;
    assert_eq!(report.reason, None);
    assert_eq!(written(&phone), "a 가");
    assert!(!at(&phone).caps_locked);
}

#[tokio::test(start_paused = true)]
async fn a_text_that_is_refused_does_not_press_caps_lock() {
    let (phone, control, seen) = on_a_page(Page::default(), Layout::English).await;
    let long = "a 가 ".repeat(400);
    let report = control
        .type_text(vouched(&long, Layout::English, seen))
        .await;
    assert_not_sent(&report, &phone);
    at(&phone).emoji_keyboard = true;
    let seen = control.capture().await.unwrap().id;
    let report = control
        .type_text(vouched("a 가", Layout::English, seen))
        .await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::KeyboardUnknown));
    assert_eq!(
        at(&phone).notes,
        ["typing stopped: emoji keyboard in front"]
    );
}

#[tokio::test(start_paused = true)]
async fn return_is_held_back_unless_the_field_confirms_the_text() {
    for (after, verdict) in [
        (Some("1 더하기2는?"), Verdict::MissingSpaces(vec![5])),
        (Some("1 더하기 2은?"), Verdict::OtherWords(vec![3])),
        (Some(""), Verdict::Empty),
    ] {
        let phone = phone();
        at(&phone).elements = field();
        at(&phone).field_after_keys = after.map(Into::into);
        let control = start(&phone);
        let request = Type {
            submit: true,
            ..typing("1 더하기 2는?")
        };
        let report = control.type_text(request).await;
        assert_eq!(report.outcome, Outcome::Unknown);
        assert_eq!(report.reason, Some(Reason::ReturnHeldBack));
        assert_eq!(report.typed.unwrap().verdict, verdict);
        assert!(!at(&phone).events.contains(&RETURN));
    }
}

#[tokio::test(start_paused = true)]
async fn missing_spaces_are_reported_and_not_typed_again() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).field_after_keys = Some("가나".into());
    let report = start(&phone).type_text(typing("가 나")).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert_eq!(report.reason, Some(Reason::SpacesMissing));
    let spaces = |p: &Phone| {
        p.events
            .iter()
            .filter(|e| **e == Event::Key(0x2C, true))
            .count()
    };
    assert_eq!(spaces(&at(&phone)), 1);
}

#[tokio::test(start_paused = true)]
async fn typing_needs_an_open_field_a_known_keyboard_and_real_keys() {
    let phone = phone();
    let control = start(&phone);
    let reason = |report: Report| {
        assert_not_sent(&report, &phone);
        report.reason.unwrap()
    };
    assert_eq!(
        reason(control.type_text(typing("가")).await),
        Reason::NoField
    );
    at(&phone).elements = field();
    let emoji = reason(control.type_text(typing("좋아 👍")).await);
    assert!(matches!(emoji, Reason::CannotType(_)));
    at(&phone).elements[0].secure = true;
    assert_eq!(
        reason(control.type_text(typing("가")).await),
        Reason::SecureField
    );
    at(&phone).elements[0].secure = false;
    at(&phone).elements.truncate(1);
    assert_eq!(
        reason(control.type_text(typing("가")).await),
        Reason::KeyboardUnknown
    );
}

#[tokio::test(start_paused = true)]
async fn without_a_readable_screen_the_caller_vouches_and_is_told_nobody_checked() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let report = control.type_text(typing("가")).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::NoScreen(Fault::Unsupported)));

    let seen = Some(control.capture().await.unwrap().id);
    let vouched = Type {
        seen,
        field: Field::Vouched(Layout::Korean),
        ..typing("가 a")
    };
    let submit = Type {
        submit: true,
        ..vouched.clone()
    };
    assert_not_sent(&control.type_text(submit).await, &phone);
    let report = control.type_text(vouched).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert_eq!(report.reason, Some(Reason::NotConfirmed));
    assert_eq!(report.typed.unwrap().verdict, Verdict::NotCompared);
}

#[tokio::test(start_paused = true)]
async fn typing_cut_at_any_key_is_unknown_and_leaves_no_key_down() {
    // Shift-R, K, Control-Space, A: 4 strokes, 12 events.
    for broken_at in 0..12 {
        for how in [Break::Hang, Break::Refuse] {
            let phone = phone();
            at(&phone).elements = field();
            at(&phone).broken = Some((broken_at, how));
            let report = start(&phone).type_text(typing("까a")).await;
            assert_eq!(report.outcome, Outcome::Unknown, "event {broken_at}");
            assert!(held_keys(&phone).is_empty(), "event {broken_at}");
            assert!(!at(&phone).armed, "event {broken_at}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn typing_stops_when_another_app_comes_to_the_front() {
    let phone = phone();
    at(&phone).elements = field();
    let control = start(&phone);
    let watcher = phone.clone();
    tokio::spawn(async move {
        wait_while!(at(&watcher).events.len() < 10);
        at(&watcher).front = Front::App("com.apple.mobilephone".into());
    });
    let text = "가나다라마바사".repeat(10);
    let report = control.type_text(typing(&text)).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
    assert!(at(&phone).events.len() < 40);
}

#[tokio::test(start_paused = true)]
async fn a_field_that_does_not_empty_gets_no_text() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).elements[0].value = Some("전에 쓴 글".into());
    let report = start(&phone)
        .type_text(Type {
            clear: true,
            ..typing("가")
        })
        .await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(report.reason, Some(Reason::NotCleared));
    // Command-A and Backspace, nothing else.
    assert_eq!(at(&phone).events.len(), 6);
}

#[tokio::test(start_paused = true)]
async fn pasting_happens_only_when_chosen() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).field_after_keys = Some("👍".into());
    let paste = Type {
        method: Method::Paste,
        ..typing("👍")
    };
    let report = start(&phone).type_text(paste).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(at(&phone).events[0], Event::Paste);

    let elsewhere = self::phone();
    at(&elsewhere).elements = field();
    at(&elsewhere).front = Front::Home;
    let paste = Type {
        method: Method::Paste,
        ..typing("👍")
    };
    assert_not_sent(&start(&elsewhere).type_text(paste).await, &elsewhere);
}

// --- Apps ---

fn launch(app: &str) -> Launch {
    Launch {
        app: app.into(),
        ..Launch::default()
    }
}

/// The time that an app has to come to the front does not end with getting ready.
#[tokio::test(start_paused = true)]
async fn an_app_that_came_while_it_got_ready_is_in_front() {
    for seconds in [0, 1, 4, 6, 12] {
        let phone = phone();
        at(&phone).launch_delay = Duration::from_millis(500);
        at(&phone).arm_delay = Duration::from_secs(seconds);
        let control = start(&phone);
        let open = |app| Launch {
            ready: true,
            ..launch(app)
        };
        let report = control.open(open("com.example.maps")).await;
        assert_eq!(report.outcome, Outcome::Sent, "{seconds}: {report:?}");
        assert_eq!(report.reason, None);
        assert_eq!(at(&phone).times_armed, 1);

        // One that does not come is still not called open.
        let phone = self::phone();
        at(&phone).launch_works = false;
        at(&phone).arm_delay = Duration::from_secs(seconds);
        let report = start(&phone).open(open("com.example.maps")).await;
        assert_eq!(report.outcome, Outcome::Unknown, "{seconds}: {report:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn opening_is_done_only_when_the_app_is_in_front() {
    let phone = phone();
    let control = start(&phone);
    let report = control.open(launch("com.example.maps")).await;
    assert_eq!(
        (report.outcome, report.restarted),
        (Outcome::Sent, Some(false))
    );

    at(&phone).launch_works = false;
    let report = control.open(launch(APP)).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    let maps = Front::App("com.example.maps".into());
    assert_eq!(report.reason, Some(Reason::NotInFront(maps)));
}

#[tokio::test(start_paused = true)]
async fn a_name_opens_an_app_only_when_it_is_the_only_one() {
    let phone = phone();
    let app = |name: &str, id: &str| App {
        name: name.into(),
        bundle_id: id.into(),
        ..App::default()
    };
    at(&phone).apps = vec![
        app("지도", "com.example.maps"),
        app("메모", "com.example.a"),
        app("메모", "com.example.b"),
    ];
    let control = start(&phone);
    for (name, matches) in [("메모", 2), ("없음", 0)] {
        let report = control.open(launch(name)).await;
        assert_eq!(report.outcome, Outcome::NotSent);
        assert!(matches!(report.reason, Some(Reason::AppChoice(a)) if a.len() == matches));
    }
    assert_eq!(control.open(launch("지도")).await.outcome, Outcome::Sent);
    assert_eq!(at(&phone).launched, ["com.example.maps"]);
}

#[test]
fn secrets_stay_out_of_debug_output() {
    let mut app = launch(APP);
    app.environment.insert("TOKEN".into(), "s3cret".into());
    app.arguments.push("s3cret".into());
    let shown = format!("{app:?} {:?}", typing("s3cret"));
    assert!(
        !shown.contains("s3cret") && shown.contains("TOKEN"),
        "{shown}"
    );
}

// --- Batches ---

fn point() -> Step {
    Step::Tap {
        target: Target::Point(Point::new(0.5, 0.5).unwrap()),
        press: Press::Once,
    }
}

fn on(name: &str) -> Step {
    Step::Tap {
        target: Target::Element(Selector::name(name)),
        press: Press::Once,
    }
}

fn enter(text: &str, field: Field) -> Step {
    Step::Type {
        text: text.into(),
        field,
        into: None,
        clear: false,
        submit: false,
    }
}

fn one_swipe() -> Step {
    Step::Scroll {
        direction: Direction::Down,
        until: None,
        max_steps: 1,
    }
}

fn steps(steps: impl Into<Vec<Step>>) -> Batch {
    Batch {
        expect: here(),
        show: true,
        steps: steps.into(),
        ..Batch::default()
    }
}

fn taps(phone: &Shared) -> usize {
    let events = &at(phone).events;
    assert_eq!(
        events.iter().filter(|e| **e == Event::Down).count(),
        events.iter().filter(|e| **e == Event::Up).count()
    );
    events.iter().filter(|e| **e == Event::Up).count()
}

/// Where a batch stopped, how that step ended, and why.
fn stop(report: &BatchReport) -> (usize, Outcome, Reason) {
    let stopped = report.stopped.as_ref().expect("the batch ran to its end");
    assert_eq!(stopped.step, report.done.len());
    let reason = stopped.report.reason.clone().unwrap();
    (stopped.step, stopped.report.outcome, reason)
}

#[tokio::test(start_paused = true)]
async fn a_batch_sends_every_tap_once_and_looks_only_at_the_end() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let mut seen = Some(control.capture().await.unwrap().id);

    let began = Instant::now();
    for _ in 0..8 {
        let report = control.tap(Tap { seen, ..middle() }).await;
        assert_eq!(report.outcome, Outcome::Sent);
        seen = report.capture.map(|shot| shot.id);
    }
    let one_by_one = began.elapsed();
    let (tapped, captured) = (taps(&phone), at(&phone).captures);
    assert_eq!((tapped, captured), (8, 9));

    let began = Instant::now();
    let eight = Batch {
        seen,
        ..steps(vec![point(); 8])
    };
    let report = control.batch(eight).await;
    assert_eq!(report.stopped, None);
    assert_eq!(report.done.len(), 8);
    assert!(report.done.iter().all(|r| r.outcome == Outcome::Sent));
    assert_eq!((taps(&phone), at(&phone).captures), (16, 10));
    assert!(began.elapsed() * 3 < one_by_one, "{:?}", began.elapsed());
    assert_eq!(at(&phone).connected_at.len(), 1);

    // The capture at the end is what the next request names.
    let seen = report.capture.map(|shot| shot.id);
    let report = control
        .batch(Batch {
            seen,
            ..steps([point()])
        })
        .await;
    assert_eq!(report.stopped, None);
}

#[tokio::test(start_paused = true)]
async fn the_device_knows_when_there_is_work() {
    let phone = phone();
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    assert!(!at(&phone).works);
    let tapping = tokio::spawn({
        let control = control.clone();
        async move { control.tap(Tap { seen, ..middle() }).await }
    });
    // Before the tap goes out, and until its result is known.
    while !at(&phone).works {
        sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(taps(&phone), 0);
    assert_eq!(tapping.await.unwrap().outcome, Outcome::Sent);
    control.batch(steps([point(), point()])).await;
    sleep(Duration::from_millis(1)).await;
    assert_eq!(taps(&phone), 3);
    assert!(!at(&phone).works);
    assert_eq!(at(&phone).unannounced, 0);
}

#[tokio::test(start_paused = true)]
async fn a_batch_can_bring_its_own_time() {
    let secs = Duration::from_secs;
    let limits = Limits {
        batch: secs(10),
        ..Limits::default()
    };
    // Without a time of its own, with a shorter one and with a longer one.
    for (time, pause, stopped_at) in [
        (None, 6, Some(2)),
        (Some(secs(5)), 3, Some(2)),
        (Some(secs(30)), 12, None),
        // One step alone is longer than all may take, so nothing is sent.
        (None, 11, Some(1)),
        (Some(secs(5)), 6, Some(1)),
    ] {
        let phone = phone();
        let control = Control::start(Fake(phone.clone()), limits.clone());
        let pause = Step::Pause(secs(pause));
        let batch = Batch {
            time,
            ..steps([Step::Go(Go::Home), pause.clone(), pause, Step::Go(Go::Home)])
        };
        let report = control.batch(batch).await;
        let stopped = report.stopped.map(|stopped| stopped.step);
        assert_eq!(stopped.is_none(), stopped_at.is_none(), "{time:?}");
        if stopped_at == Some(1) {
            assert_eq!((stopped, report.done.len()), (Some(1), 0), "{time:?}");
        } else if stopped_at.is_some() {
            assert!(!report.done.is_empty(), "{time:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_more_is_sent_once_something_else_is_in_front() {
    let web = || Front::App("com.example.web".into());
    let cases: [(Then, Option<Front>); 4] = [
        (
            |p| p.front = Front::App("com.example.web".into()),
            Some(web()),
        ),
        (|p| p.front = Front::Locked, Some(Front::Locked)),
        (|p| p.front = Front::Home, Some(Front::Home)),
        (|p| p.covered = Some(true), None),
    ];
    for (change, front) in cases {
        for next in [
            point(),
            on("확인"),
            one_swipe(),
            enter("가", Field::Read),
            Step::Pause(Duration::from_secs(1)),
            Step::Check(Condition::Shown(Selector::name("확인"))),
        ] {
            let passive = matches!(next, Step::Pause(_));
            if front.is_none() && passive {
                // It does not need the app to be uncovered.
                continue;
            }
            let phone = phone();
            let mut elements = field();
            elements.push(element(Kind::Button, "확인", 0.3));
            at(&phone).elements = elements;
            at(&phone).after_touches = Some((3, change));
            let control = start(&phone);
            let batch = [vec![point(); 3], vec![next.clone(), point()]].concat();
            let report = control.batch(steps(batch)).await;
            let (step, outcome, reason) = stop(&report);
            let is_app = matches!(front, Some(Front::App(_)));
            let stopped = match is_app {
                // The tap itself says so.
                true => (2, Outcome::Sent),
                false => (3, Outcome::NotSent),
            };
            assert_eq!((step, outcome), stopped, "{next:?} {reason}");
            match &front {
                Some(_) if is_app => assert_eq!(reason, Reason::OtherApp, "{next:?}"),
                Some(front) => assert_eq!(
                    reason,
                    Reason::WrongApp {
                        expected: here().unwrap(),
                        actual: front.clone()
                    },
                    "{next:?}"
                ),
                None => assert_eq!(reason, Reason::CoveredBySystem, "{next:?}"),
            }
            assert_eq!(at(&phone).events.len(), 6, "{next:?}");
            assert!(at(&phone).launched.is_empty());
            // The caller sees where it stands, but never a lock screen.
            assert_eq!(report.screen.is_some(), front != Some(Front::Locked));
            if front.is_some() {
                assert_eq!(report.front, front);
            }
        }
    }
}

/// Simulated frames arrive independently. Asking for the last one never
/// creates a new observation.
fn video_frames(phone: &Shared) {
    let phone = Arc::downgrade(phone);
    tokio::spawn(async move {
        for _ in 0..500 {
            sleep(Duration::from_millis(40)).await;
            let Some(phone) = phone.upgrade() else { return };
            at(&phone).video_until = Some(Instant::now());
        }
    });
}

#[tokio::test(start_paused = true)]
async fn an_observation_does_not_resolve_an_unknown_tap() {
    for change in [Change::Changed, Change::Same, Change::NotCompared] {
        let phone = phone();
        telling(&phone);
        sleep(Duration::from_millis(150)).await;
        let control = Control::start(
            Fake(phone.clone()),
            Limits {
                event: Duration::from_secs(4),
                ..Limits::default()
            },
        );
        if change != Change::NotCompared {
            video_frames(&phone);
            at(&phone).video_since = Some(Instant::now());
        }
        {
            let mut p = at(&phone);
            p.broken = Some((1, Break::Hang));
            // Allow the existing foreground updates to cover the tap.
            p.read_delay = Duration::from_millis(1200);
            if change == Change::Changed {
                p.moves.push((Event::Down, 250, 500));
            }
        }
        let report = control
            .batch(steps([
                point(),
                Step::Pause(Duration::from_millis(100)),
                point(),
            ]))
            .await;
        assert_eq!(stop(&report).1, Outcome::Unknown);
        let tap = report.stopped_tap.unwrap();
        assert!(!tap.sent);
        let expected = (change != Change::NotCompared).then_some((here_front(), change));
        assert_eq!(tap.screen, expected);
        assert_eq!(at(&phone).reads, 3);
        assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn an_unknown_step_ends_the_batch_and_is_never_repeated() {
    for at_event in [2, 3] {
        for how in [Break::Lose, Break::Hang, Break::Refuse] {
            let phone = phone();
            at(&phone).readable = false;
            let control = start(&phone);
            let seen = Some(control.capture().await.unwrap().id);
            at(&phone).broken = Some((at_event, how));
            let batch = Batch {
                seen,
                ..steps(vec![point(); 4])
            };
            let report = control.batch(batch.clone()).await;
            let (step, outcome, _) = stop(&report);
            assert_eq!((step, outcome), (1, Outcome::Unknown));
            let events = at(&phone).events.clone();
            let downs = events.iter().filter(|e| **e == Event::Down).count();
            assert!(downs <= 2, "{events:?}");

            // The old capture is worthless now.
            sleep(Duration::from_secs(5)).await;
            let sent = at(&phone).events.len();
            assert_eq!(stop(&control.batch(batch).await).1, Outcome::NotSent);
            assert_eq!(at(&phone).events.len(), sent);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn what_can_never_work_is_refused_before_the_first_step() {
    let phone = phone();
    let control = start(&phone);
    let Look::Ready { screen, .. } = look(&control).await else {
        panic!("no screen")
    };
    let mark = Selector {
        mark: screen.find(&Selector::name("확인")).first().copied(),
        ..Selector::default()
    };
    let blank = Selector::default();
    let long = Duration::from_secs(121);
    let bad = [
        Step::Tap {
            target: Target::Element(blank.clone()),
            press: Press::Once,
        },
        Step::Tap {
            target: Target::Element(mark.clone()),
            press: Press::Once,
        },
        Step::Tap {
            target: Target::Point(Point::new(0.5, 0.5).unwrap()),
            press: Press::Long(long),
        },
        enter("", Field::Read),
        enter("🙂", Field::Read),
        enter("가", Field::Vouched(Layout::Korean)),
        Step::Scroll {
            direction: Direction::Down,
            until: None,
            max_steps: 0,
        },
        Step::Wait(Condition::Shown(blank.clone()), Duration::ZERO),
        Step::Check(Condition::Gone(mark)),
        Step::Pause(long),
        Step::Open(launch("com.example.bank")),
        Step::Check(Condition::Front(Expect::App("com.example.bank".into()))),
    ];
    for step in bad {
        let batch = Batch {
            keep_out: vec!["com.example.Bank".into()],
            ..steps([point(), step.clone()])
        };
        let report = control.batch(batch).await;
        let stopped = report.stopped.unwrap();
        assert_eq!(
            (stopped.step, stopped.report.outcome),
            (1, Outcome::NotSent),
            "{step:?}"
        );
    }
    for count in [0, 21] {
        let report = control.batch(steps(vec![point(); count])).await;
        assert!(matches!(stop(&report).2, Reason::Invalid(_)));
    }
    assert!(at(&phone).events.is_empty());
    assert_eq!(at(&phone).times_armed, 0);
    assert_eq!(at(&phone).captures, 0);
}

#[tokio::test(start_paused = true)]
async fn the_next_element_is_tapped_as_soon_as_it_is_there_and_still() {
    let phone = phone();
    at(&phone).after_touches = Some((1, |p| p.elements.clear()));
    let control = start(&phone);
    let batch = steps([on("확인"), on("다음")]);
    let running = tokio::spawn({
        let control = control.clone();
        async move { control.batch(batch).await }
    });
    sleep(Duration::from_secs(1)).await;
    let mut shown = Instant::now();
    // It slides in before it rests.
    for y in [0.8, 0.6, 0.4] {
        shown = Instant::now();
        at(&phone).elements = vec![element(Kind::Button, "다음", y)];
        sleep(Duration::from_millis(400)).await;
        assert_eq!(taps(&phone), 1);
    }
    assert_eq!(running.await.unwrap().stopped, None);
    assert_eq!(taps(&phone), 2);
    let second_tap = at(&phone).times[2];
    assert!(second_tap - shown < Duration::from_millis(1500));
}

#[tokio::test(start_paused = true)]
async fn a_step_that_finds_nothing_names_nothing_of_an_app_to_keep_out_of() {
    for front in [
        Front::App("com.example.bank".into()),
        Front::Unclear("two at once".into()),
    ] {
        let phone = phone();
        at(&phone).front = front;
        let wait = Step::Wait(
            Condition::Shown(Selector::name("없음")),
            Duration::from_secs(1),
        );
        let batch = Batch {
            expect: None,
            keep_out: vec!["com.example.bank".into()],
            ..steps([wait])
        };
        let report = start(&phone).batch(batch).await;
        assert!(report.screen.is_none());
        let stopped = report.stopped.unwrap().report;
        assert!(stopped.screen.is_none());
        if let Some(Reason::NotFound { on_screen }) = &stopped.reason {
            assert!(on_screen.is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_element_that_never_comes_ends_the_batch() {
    let phone = phone();
    let control = start(&phone);
    let report = control
        .batch(steps([on("확인"), on("없음"), on("확인")]))
        .await;
    let (step, outcome, reason) = stop(&report);
    assert_eq!((step, outcome), (1, Outcome::NotSent));
    assert!(matches!(reason, Reason::NotFound { .. }));
    assert_eq!(taps(&phone), 1);
    assert!(report.screen.is_some());
}

#[tokio::test(start_paused = true)]
async fn conditions_hold_at_once_or_in_time_or_end_the_batch() {
    let there = || Condition::Shown(Selector::name("확인"));
    let gone = || Condition::Gone(Selector::name("확인"));
    let brief = Duration::from_secs(2);
    let clear: Then = |p| p.elements[0].visible = false;
    for (condition, change, reason) in [
        (there(), None, None),
        (gone(), Some(clear), None),
        (gone(), None, Some(Reason::StillThere)),
    ] {
        let phone = phone();
        at(&phone).after_touches = change.map(|change| (1, change));
        let control = start(&phone);
        let batch = steps([point(), Step::Wait(condition, brief), point()]);
        let report = control.batch(batch).await;
        assert_eq!(report.stopped.as_ref().map(|_| stop(&report).2), reason);
        assert_eq!(taps(&phone), if reason.is_none() { 2 } else { 1 });
    }
    // What nobody can tell does not count as true.
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    for condition in [there(), gone()] {
        let report = control.batch(steps([Step::Check(condition)])).await;
        assert!(matches!(stop(&report).2, Reason::NoScreen(_)));
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_follows_the_app_only_when_told_to() {
    let web = || Expect::App("com.example.web".into());
    let phone = phone();
    at(&phone).after_touches = Some((1, |p| p.front = Front::App("com.example.web".into())));
    let control = start(&phone);
    let wait = Step::Wait(Condition::Front(web()), Duration::from_secs(3));
    let report = control.batch(steps([point(), wait, point()])).await;
    assert_eq!(report.stopped, None);
    assert_eq!(taps(&phone), 2);

    // Opening needs no expectation, but the app has to arrive.
    let batch = Batch {
        expect: None,
        ..steps([Step::Open(launch(APP)), on("확인")])
    };
    assert_eq!(control.batch(batch.clone()).await.stopped, None);
    assert_eq!(taps(&phone), 3);
    at(&phone).launch_works = false;
    at(&phone).front = Front::Home;
    let (step, outcome, _) = stop(&control.batch(batch).await);
    assert_eq!((step, outcome), (0, Outcome::Unknown));
    assert_eq!(taps(&phone), 3);
}

#[tokio::test(start_paused = true)]
async fn an_app_to_leave_alone_ends_the_batch_without_a_picture() {
    for after in [1, 2] {
        for readable in [true, false] {
            let phone = phone();
            at(&phone).readable = readable;
            at(&phone).after_touches =
                Some((after, |p| p.front = Front::App("com.example.bank".into())));
            let control = start(&phone);
            let seen = Some(control.capture().await.unwrap().id);
            let batch = Batch {
                seen,
                keep_out: vec!["com.example.Bank".into()],
                ..steps([point(), point()])
            };
            let report = control.batch(batch).await;
            if after == 1 {
                let reason = Reason::KeptOut(Front::App("com.example.bank".into()));
                assert_eq!(stop(&report), (1, Outcome::NotSent, reason));
            }
            assert_eq!(taps(&phone), after);
            assert_eq!(
                report.front,
                Some(Front::App("com.example.bank".into())),
                "{after}"
            );
            assert!(report.screen.is_none() && report.capture.is_none());
        }
    }
    // An app found by its name is only known then.
    let phone = phone();
    at(&phone).apps = vec![App {
        name: "은행".into(),
        bundle_id: "com.example.bank".into(),
        ..App::default()
    }];
    let batch = Batch {
        expect: None,
        keep_out: vec!["com.example.Bank".into()],
        ..steps([Step::Open(launch("은행"))])
    };
    let report = start(&phone).batch(batch).await;
    assert_eq!(stop(&report).1, Outcome::NotSent);
    assert!(at(&phone).launched.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_batch_drops_a_picture_that_may_show_another_app() {
    let bank: Then = |p| p.front = Front::App("com.example.bank".into());
    let unclear: Then = |p| p.front = Front::Unclear("two".into());
    let hidden: Then = |p| p.front = Front::Hidden;
    let home: Then = |p| p.front = Front::Home;
    let nothing: Then = |_| {};
    for (then, kept) in [
        (bank, false),
        (unclear, false),
        (hidden, false),
        (home, false),
        (nothing, true),
    ] {
        // Taken as a step, after the last input, and after a step without one.
        for list in [
            vec![Step::Capture, point()],
            vec![point()],
            vec![point(), Step::Pause(Duration::from_millis(1))],
        ] {
            let phone = phone();
            at(&phone).readable = false;
            let control = start(&phone);
            let seen = Some(control.capture().await.unwrap().id);
            at(&phone).before_picture = Some(then);
            let is_step = matches!(list[0], Step::Capture);
            let batch = Batch {
                seen,
                keep_out: vec!["com.example.Bank".into()],
                ..steps(list)
            };
            let report = control.batch(batch).await;
            let front = at(&phone).front.clone();
            if is_step {
                assert_eq!(report.done.iter().any(|r| r.capture.is_some()), kept);
                assert_eq!(report.stopped.is_none(), kept);
                assert_eq!(taps(&phone), usize::from(kept));
            } else {
                // Another look at the end may show the Home Screen that came.
                if front != Front::Home {
                    assert_eq!(report.capture.is_some(), kept, "{front:?}");
                }
                assert!(report.done.iter().all(|r| r.capture.is_none()));
            }
            if !kept && !matches!(front, Front::Hidden) && !is_step {
                assert_eq!(report.front, Some(front));
            }
        }
    }
}

/// The screen moves for a moment, `after` from now.
fn flash(phone: &Phone, after: Duration) {
    let stream = phone.stream.clone().unwrap();
    tokio::spawn(async move {
        sleep(after).await;
        let changed = Some(Instant::now());
        stream.send_replace(Scene {
            is_still: false,
            changed,
            ..Scene::default()
        });
        stream.send_replace(Scene {
            is_still: true,
            changed,
            ..Scene::default()
        });
    });
}

#[tokio::test(start_paused = true)]
async fn with_apps_to_keep_out_of_only_a_still_screen_is_shown() {
    let at_once: Then = |p| flash(p, Duration::ZERO);
    let soon_after: Then = |p| flash(p, Duration::from_millis(250));
    let later: Then = |p| flash(p, Duration::from_millis(400));
    let breaks_off: Then = |p| p.stream = Some(Arc::new(watch::Sender::new(STILL)));
    let ends: Then = |p| p.stream = None;
    // What happens during the first picture, and how many are taken.
    for (then, pictures) in [
        (at_once, Some(2)),
        (soon_after, Some(2)),
        (later, Some(1)),
        (breaks_off, Some(2)),
        (ends, None),
    ] {
        for bank in [vec!["com.example.bank".to_owned()], vec![]] {
            let phone = phone();
            at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
            at(&phone).before_picture = Some(then);
            let control = start(&phone);
            let is_free = bank.is_empty();
            let batch = Batch {
                keep_out: bank,
                show: false,
                ..steps([Step::Capture])
            };
            let report = control.batch(batch).await;
            let taken = at(&phone).captures;
            if is_free {
                assert_eq!((report.stopped, taken), (None, 1));
            } else if let Some(pictures) = pictures {
                assert_eq!((report.stopped, taken), (None, pictures));
            } else {
                assert_eq!(stop(&report), (0, Outcome::NotSent, Reason::ScreenMoved));
                assert!(report.capture.is_none());
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_screen_that_keeps_moving_is_not_shown() {
    let phone = phone();
    let moving = Scene {
        is_still: false,
        changed: None,
        ..Scene::default()
    };
    at(&phone).stream = Some(Arc::new(watch::Sender::new(moving)));
    let control = start(&phone);
    let batch = Batch {
        keep_out: vec!["com.example.bank".into()],
        ..steps([Step::Capture])
    };
    let report = control.batch(batch).await;
    assert_eq!(stop(&report), (0, Outcome::NotSent, Reason::ScreenMoved));
    assert!(report.capture.is_none());
    assert_eq!(at(&phone).captures, 0);
}

#[tokio::test(start_paused = true)]
async fn a_dropped_picture_does_not_count_as_a_look() {
    let phone = phone();
    at(&phone).readable = false;
    at(&phone).broken = Some((0, Break::Hang));
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let lost = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!(lost.outcome, Outcome::Unknown);
    for (then, reason) in [
        (
            Some((|p| p.front = Front::Locked) as Then),
            Reason::LookFirst,
        ),
        (None, Reason::MayBeCovered),
    ] {
        at(&phone).front = here_front();
        at(&phone).before_picture = then;
        let report = control.batch(steps([Step::Open(launch(APP))])).await;
        assert_eq!(report.capture.is_none(), then.is_some());
        at(&phone).front = here_front();
        assert_eq!(control.tap(middle()).await.reason, Some(reason));
    }
}

fn here_front() -> Front {
    Front::App(APP.into())
}

#[tokio::test(start_paused = true)]
async fn a_pause_or_a_caller_who_leaves_is_heard_between_steps() {
    let minute = Duration::from_secs(60);
    let long = Step::Tap {
        target: Target::Point(Point::new(0.5, 0.5).unwrap()),
        press: Press::Long(Duration::from_secs(5)),
    };
    let missing = Step::Wait(Condition::Shown(Selector::name("없음")), minute);
    for (step, stopped_at) in [(Step::Pause(minute), 1), (missing, 1), (long, 2)] {
        let phone = phone();
        let control = start(&phone);
        let halt = Halt::default();
        let batch = Batch {
            halt: halt.clone(),
            ..steps([point(), step.clone(), point()])
        };
        let running = tokio::spawn({
            let control = control.clone();
            async move { control.batch(batch).await }
        });
        sleep(Duration::from_secs(3)).await;
        halt.stop();
        let report = running.await.unwrap();
        // A finger that is down finishes its press first.
        assert_eq!(
            stop(&report),
            (stopped_at, Outcome::NotSent, Reason::Halted),
            "{step:?}"
        );
        assert_eq!(taps(&phone), stopped_at);
    }

    let phone = phone();
    let control = start(&phone);
    let batch = steps([point(), Step::Pause(minute), point()]);
    let left = tokio::time::timeout(Duration::from_secs(3), control.batch(batch)).await;
    assert!(left.is_err());
    sleep(minute * 2).await;
    assert_eq!(taps(&phone), 1);
    // Nobody heard how the first tap ended.
    let report = control.tap(middle()).await;
    assert_eq!(report.reason, Some(Reason::LookFirst));
}

#[tokio::test(start_paused = true)]
async fn a_batch_has_a_time_limit() {
    let phone = phone();
    let control = start(&phone);
    let minute = Step::Pause(Duration::from_secs(50));
    let began = Instant::now();
    let report = control
        .batch(steps([
            point(),
            minute.clone(),
            minute.clone(),
            minute,
            point(),
        ]))
        .await;
    assert_eq!(stop(&report), (3, Outcome::NotSent, Reason::OutOfTime));
    assert_eq!(taps(&phone), 1);
    assert!(began.elapsed() < Duration::from_secs(130));
}

#[tokio::test(start_paused = true)]
async fn only_a_capture_the_caller_saw_counts_for_a_batch() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let batch = |seen, between: Step| Batch {
        seen,
        ..steps([point(), between, point()])
    };
    let report = control.batch(batch(None, Step::Capture)).await;
    assert_eq!(stop(&report).2, Reason::MayBeCovered);
    assert_eq!(taps(&phone), 0);

    // One taken on the way neither replaces nor renews the one that was seen.
    let seen = Some(control.capture().await.unwrap().id);
    let report = control.batch(batch(seen, Step::Capture)).await;
    assert_eq!(report.stopped, None);
    assert!(report.done[1].capture.is_some());
    let seen = report.capture.map(|shot| shot.id);
    let slow = Step::Pause(Duration::from_secs(61));
    let report = control.batch(batch(seen, slow)).await;
    assert_eq!(stop(&report), (2, Outcome::NotSent, Reason::MayBeCovered));
    assert_eq!(taps(&phone), 3);
}

#[tokio::test(start_paused = true)]
async fn a_batch_taps_a_field_and_types_once_its_keyboard_is_up() {
    let phone = phone();
    at(&phone).elements = vec![element(Kind::Field, "메모", 0.1)];
    at(&phone).after_touches = Some((1, |p| p.elements = field()));
    at(&phone).field_after_keys = Some("가".into());
    let control = start(&phone);
    let batch = steps([on("메모"), enter("가", Field::Read)]);
    let report = control.batch(batch).await;
    assert_eq!(report.stopped, None);
    // Locate, wait for the keyboard, recheck focus, then two reads to see it settle.
    assert_eq!(at(&phone).reads, 5);
    let typed = report.done[1].typed.as_ref().unwrap();
    assert_eq!(typed.verdict, Verdict::Exact);

    // Text that did not arrive as it was meant ends the batch.
    at(&phone).field_after_keys = Some("다른 글".into());
    let sent = taps(&phone);
    let batch = steps([
        enter("가 나", Field::Read),
        Step::Check(Condition::Front(here().unwrap())),
        on("메모"),
    ]);
    let report = control.batch(batch).await;
    let stopped = report.stopped.unwrap();
    assert_eq!(stopped.step, 0);
    assert_eq!(stopped.report.typed.unwrap().verdict, Verdict::Different);
    assert_eq!(taps(&phone), sent);
}

#[tokio::test(start_paused = true)]
async fn a_batch_checks_for_secure_focus_again_after_the_keyboard_appears() {
    let secure: Then = |p| {
        p.during_read = Some(|p| p.during_read = Some(|p| p.elements[0].secure = true));
    };
    let pin: Then = |p| {
        p.during_read =
            Some(|p| p.during_read = Some(|p| p.elements[0].id = Some("login_pin".into())));
    };
    for change in [secure, pin] {
        let phone = phone();
        at(&phone).elements = vec![element(Kind::Field, "메모", 0.1)];
        at(&phone).after_touches = Some((1, |p| p.elements = field()));
        // Locate the field, then wait for its keyboard. Only the next reading
        // says that the focus has gone to a secure field.
        at(&phone).during_read = Some(change);
        let report = start(&phone)
            .batch(steps([on("메모"), enter("가", Field::Read)]))
            .await;
        assert_no_key(&phone, &report, 1, &Reason::SecureField);
    }
}

#[test]
fn a_batch_keeps_text_out_of_debug_output() {
    let step = enter("비밀 글", Field::Read);
    assert!(!format!("{:?}", steps([step])).contains("비밀"));
}

#[tokio::test(start_paused = true)]
async fn elements_that_stay_in_place_cost_one_reading_each() {
    let phone = phone();
    let control = start(&phone);
    let report = control.batch(steps(vec![on("확인"); 8])).await;
    assert_eq!(report.stopped, None);
    assert_eq!(taps(&phone), 8);
    // Two more at the end show that the screen has settled.
    assert_eq!(at(&phone).reads, 10);
}

#[tokio::test(start_paused = true)]
async fn a_pause_is_heard_during_a_slow_reading() {
    let phone = phone();
    at(&phone).after_touches = Some((1, |p| p.read_delay = Duration::from_secs(15)));
    let control = start(&phone);
    let halt = Halt::default();
    let batch = Batch {
        halt: halt.clone(),
        ..steps([on("확인"), on("확인")])
    };
    let running = tokio::spawn({
        let control = control.clone();
        async move { control.batch(batch).await }
    });
    sleep(Duration::from_secs(3)).await;
    at(&phone).read_delay = Duration::from_millis(100);
    let stopped = Instant::now();
    halt.stop();
    let report = running.await.unwrap();
    assert_eq!(stop(&report), (1, Outcome::NotSent, Reason::Halted));
    assert!(stopped.elapsed() < Duration::from_secs(2));
    assert!(report.screen.is_some());
    assert_eq!(taps(&phone), 1);
}

// --- Stopping ---

fn long_press() -> Tap {
    Tap {
        press: Press::Long(Duration::from_secs(9)),
        ..middle()
    }
}

/// Start an input and let it run for a while.
async fn running(control: &Control, tap: Tap) -> tokio::task::JoinHandle<Report> {
    let control = control.clone();
    let task = tokio::spawn(async move { control.tap(tap).await });
    sleep(Duration::from_secs(1)).await;
    task
}

#[tokio::test(start_paused = true)]
async fn stopping_ends_everything_asked_so_far_and_waits_for_the_release() {
    let phone = phone();
    let control = start(&phone);
    let first = running(&control, long_press()).await;
    let second = running(&control, middle()).await;
    assert_eq!(at(&phone).events, [Event::Down]);

    let began = Instant::now();
    assert!(control.stop().await);
    assert!(began.elapsed() < Duration::from_millis(200));
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    let (first, second) = (first.await.unwrap(), second.await.unwrap());
    assert_eq!(first.outcome, Outcome::Unknown);
    assert_eq!(second.outcome, Outcome::NotSent);
    for report in [first, second] {
        assert_eq!(report.reason, Some(Reason::Interrupted));
    }

    // What comes later runs as usual.
    look(&control).await;
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
    assert!(control.stop().await);
}

#[tokio::test(start_paused = true)]
async fn a_touch_without_an_answer_does_not_delay_stopping_or_leaving() {
    for leaving in [true, false] {
        let phone = phone();
        at(&phone).broken = Some((0, Break::Hang));
        let control = start(&phone);
        let task = running(&control, middle()).await;
        assert!(at(&phone).events.is_empty());
        if leaving {
            task.abort();
            sleep(Duration::from_millis(100)).await;
        } else {
            let began = Instant::now();
            assert!(control.stop().await);
            assert!(began.elapsed() < Duration::from_millis(100));
        }
        assert_eq!(at(&phone).events, [Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_written_key_up_needs_a_reply_before_handing_over() {
    for stalled in [false, true] {
        let phone = phone();
        let control = start(&phone);
        at(&phone).release_stalled = stalled;
        let report = control.press_key(key(Key::Down)).await;
        assert_eq!(
            at(&phone).events,
            [Event::Key(0x51, true), Event::Key(0x51, false)]
        );
        assert_eq!(at(&phone).release_checks, [2]);
        assert_eq!(report.reason, stalled.then_some(Reason::Phone(Fault::Slow)));
        assert_eq!(control.hand_over("taken_over").await.lifted, !stalled);
        if stalled {
            at(&phone).release_stalled = false;
            sleep(Duration::from_secs(5)).await;
            assert!(control.stop().await);
            assert_eq!(at(&phone).release_checks, [2, 2]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn stopping_checks_for_a_reply_after_the_up_report() {
    let phone = phone();
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    assert!(control.stop().await);
    task.await.unwrap();
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    assert_eq!(at(&phone).release_checks, [2]);
}

#[tokio::test(start_paused = true)]
async fn a_written_up_report_stays_unconfirmed_until_the_phone_answers() {
    let phone = phone();
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    at(&phone).release_stalled = true;
    let began = Instant::now();
    assert!(!control.stop().await);
    assert!(began.elapsed() < Duration::from_secs(2));
    task.await.unwrap();
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    assert_eq!(at(&phone).release_checks, [2]);
    sleep(Duration::from_millis(2500)).await;
    assert!(!control.stop().await);
    assert_eq!(at(&phone).release_checks, [2, 3]);
    at(&phone).release_stalled = false;
    sleep(Duration::from_secs(5)).await;
    assert!(control.stop().await);
    assert_eq!(at(&phone).release_checks, [2, 3, 4]);
}

#[tokio::test(start_paused = true)]
async fn stopping_says_when_the_release_was_never_confirmed() {
    let phone = phone();
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    at(&phone).deaf = true;
    assert!(!control.stop().await);
    assert_eq!(task.await.unwrap().outcome, Outcome::Unknown);
}

#[tokio::test(start_paused = true)]
async fn closing_lifts_the_finger_ends_the_stream_and_refuses_the_rest() {
    let phone = phone();
    let control = start(&phone);
    let first = running(&control, long_press()).await;
    let second = running(&control, middle()).await;
    assert!(at(&phone).armed);
    assert!(control.close().await);
    assert!(!at(&phone).armed);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    assert_eq!(first.await.unwrap().outcome, Outcome::Unknown);
    let late = control.tap(middle()).await;
    for report in [second.await.unwrap(), late] {
        assert_eq!(report.outcome, Outcome::NotSent);
        assert!(matches!(
            report.reason,
            Some(Reason::Stopped | Reason::Interrupted)
        ));
    }
    sleep(Duration::from_secs(300)).await;
    assert_eq!(at(&phone).connected_at.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn closing_does_not_wait_for_a_connection() {
    let phone = phone();
    at(&phone).unlock_wait = Some(Duration::from_secs(600));
    let control = start(&phone);
    let waiting = running(&control, middle()).await;
    let began = Instant::now();
    assert!(control.close().await);
    assert!(began.elapsed() < Duration::from_secs(1));
    let report = waiting.await.unwrap();
    assert_eq!(
        (report.outcome, report.reason),
        (Outcome::NotSent, Some(Reason::Stopped))
    );
}

#[tokio::test(start_paused = true)]
async fn the_stream_ends_with_the_last_handle() {
    let phone = phone();
    let control = start(&phone);
    control.tap(middle()).await;
    assert!(at(&phone).armed);
    drop(control);
    sleep(Duration::from_millis(100)).await;
    assert!(!at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn a_capture_from_before_a_new_connection_does_not_count() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    at(&phone).front_lost = true;
    assert!(control.front().await.is_err());
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!(at(&phone).connected_at.len(), 2);
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::MayBeCovered));
}

#[tokio::test(start_paused = true)]
async fn an_error_names_the_other_app_only_when_asked() {
    let phone = phone();
    let bank = Front::App("com.example.bank".into());
    at(&phone).front = bank.clone();
    let control = start(&phone);
    let refused = control.tap(middle()).await.reason.unwrap();
    at(&phone).launch_works = false;
    let missed = control.open(launch(APP)).await.reason.unwrap();
    for reason in [refused, missed] {
        assert!(!reason.to_string().contains("bank"), "{reason}");
        assert_eq!(reason.front(), Some(&bank));
    }
}

#[tokio::test(start_paused = true)]
async fn an_app_is_not_opened_on_a_locked_phone_and_is_known_by_its_id() {
    let phone = phone();
    at(&phone).apps = vec![App {
        name: "지도".into(),
        bundle_id: "com.example.maps".into(),
        ..App::default()
    }];
    let control = start(&phone);
    for name in ["지도", "com.example.maps"] {
        assert_eq!(control.resolve(name).await.unwrap(), "com.example.maps");
    }
    at(&phone).front = Front::Locked;
    let report = control.open(launch("지도")).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason.unwrap().front(), Some(&Front::Locked));
    assert!(at(&phone).launched.is_empty());
    at(&phone).front = Front::Home;
    let report = control.open(launch("지도")).await;
    assert_eq!(report.opened.as_deref(), Some("com.example.maps"));
}

#[tokio::test(start_paused = true)]
async fn the_second_tap_of_two_comes_in_time_and_stops_when_the_app_is_known_to_have_gone() {
    let twice = || Tap {
        press: Press::Twice,
        ..middle()
    };
    for delay in [50, 200, 1500] {
        let phone = phone();
        at(&phone).front_delay = Duration::from_millis(delay);
        let report = start(&phone).tap(twice()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{delay}");
        let p = at(&phone);
        assert_eq!(p.events, [Event::Down, Event::Up, Event::Down, Event::Up]);
        let gap = p.times[2] - p.times[1];
        let range = Duration::from_millis(100)..=Duration::from_millis(260);
        assert!(range.contains(&gap), "{delay}: {gap:?}");
    }
    // Known in time, so the second one stays back.
    let phone = phone();
    at(&phone).front_after_touch = Some(Front::Home);
    let report = start(&phone).tap(twice()).await;
    assert_eq!(at(&phone).events.len(), 2);
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(report.reason.unwrap().front(), Some(&Front::Home));
}

#[tokio::test(start_paused = true)]
async fn typing_stops_once_the_phone_no_longer_says_which_app_is_in_front() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let text = Type {
        seen: Some(control.capture().await.unwrap().id),
        field: Field::Vouched(Layout::Korean),
        ..typing(&"가나다".repeat(20))
    };
    let typing = tokio::spawn({
        let control = control.clone();
        async move { control.type_text(text).await }
    });
    wait_while!(key_downs(&phone).len() < 20);
    at(&phone).front = Front::Hidden;
    let report = typing.await.unwrap();
    let expected = (Outcome::Unknown, Some(Reason::AppHidden));
    assert_eq!((report.outcome, report.reason), expected);
}

// --- Checks ---

/// Nothing went out, and the phone did not even get ready for it.
#[track_caller]
fn assert_quiet(phone: &Shared, what: &str) {
    let p = at(phone);
    assert_eq!(p.events, [], "{what}");
    assert!(p.launched.is_empty(), "{what}");
    assert_eq!((p.times_armed, p.armed), (0, false), "{what}");
    assert_eq!((p.captures, p.released_after.len()), (0, 0), "{what}");
}

#[tokio::test(start_paused = true)]
async fn a_check_sends_nothing_whatever_comes_first() {
    let secs = Duration::from_secs;
    let shown = || Condition::Shown(Selector::name("확인"));
    let open = Launch {
        app: "com.example.maps".into(),
        ..Launch::default()
    };
    let firsts = [
        point(),
        on("확인"),
        on("없음"),
        one_swipe(),
        Step::Scroll {
            direction: Direction::Down,
            until: Some(Selector::name("없음")),
            max_steps: 5,
        },
        enter("가", Field::Read),
        Step::Open(open),
        Step::Go(Go::Home),
        Step::Go(Go::Back),
        Step::Go(Go::Recents),
        Step::Capture,
        Step::Check(shown()),
        Step::Wait(shown(), secs(5)),
        Step::Wait(Condition::Shown(Selector::name("없음")), secs(5)),
        Step::Pause(secs(5)),
    ];
    for first in firsts {
        for front in [Front::App(APP.into()), Front::Home, Front::Locked] {
            for looks in [true, false] {
                let phone = phone();
                {
                    let mut p = at(&phone);
                    p.elements.extend(field());
                    p.front = front.clone();
                }
                let control = start(&phone);
                let began = Instant::now();
                let batch = steps([first.clone(), point(), Step::Go(Go::Home)]);
                let report = control.check_batch(batch, looks).await;
                let what = format!("{first:?} {front:?} {looks} {report:?}");
                assert_quiet(&phone, &what);
                // It does not wait for anything either.
                assert!(began.elapsed() < secs(4), "{what}");
                let report = report.unwrap();
                // Nobody hears that all of it was checked.
                assert!(!report.unsure.is_empty(), "{what}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn after_a_check_a_batch_works_as_before() {
    let phone = phone();
    let control = start(&phone);
    for _ in 0..3 {
        let batch = steps([on("확인"), point()]);
        let report = control.check_batch(batch, true).await.unwrap();
        assert_eq!(report.problems, []);
        assert_eq!(report.unsure, [(1, Unsure::Later)]);
    }
    assert_quiet(&phone, "");
    let report = control.batch(steps([on("확인"), point()])).await;
    assert_eq!(report.stopped, None);
    assert_eq!(taps(&phone), 2);
}

#[tokio::test(start_paused = true)]
async fn a_check_gives_the_reason_that_the_batch_would_end_with() {
    let changes: [Then; 6] = [
        |p| p.front = Front::App("com.example.web".into()),
        |p| p.front = Front::Home,
        |p| p.front = Front::Locked,
        |p| p.covered = Some(true),
        |p| p.elements.clear(),
        |p| p.elements.truncate(2),
    ];
    for (i, change) in changes.into_iter().enumerate() {
        for step in [on("확인"), on("열기"), point(), enter("가", Field::Read)] {
            let (checked, run) = (phone(), phone());
            change(&mut at(&checked));
            change(&mut at(&run));
            let batch = || steps([step.clone(), Step::Go(Go::Home)]);
            let check = start(&checked).check_batch(batch(), true).await.unwrap();
            let report = start(&run).batch(batch()).await;
            assert_quiet(&checked, &format!("{i} {step:?}"));
            let problem = check.problems.first().cloned();
            let stopped = report.stopped.filter(|stopped| stopped.step == 0);
            let stopped = stopped.filter(|stopped| stopped.report.outcome == Outcome::NotSent);
            let stopped = stopped.and_then(|stopped| Some((0, stopped.report.reason?)));
            assert_eq!(problem, stopped, "{i} {step:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_check_names_every_step_with_a_problem() {
    let phone = phone();
    let control = start(&phone);
    let batch = || {
        steps([
            point(),
            Step::Pause(Duration::from_secs(3600)),
            enter("🙂", Field::Read),
            Step::Go(Go::Home),
        ])
    };
    let check = control.check_batch(batch(), true).await.unwrap();
    let at_steps: Vec<_> = check.problems.iter().map(|(step, _)| *step).collect();
    assert_eq!(at_steps, [1, 2], "{check:?}");
    // The others were not looked at, and the check says so.
    assert_eq!(
        check.unsure,
        [(0, Unsure::NotLooked), (3, Unsure::NotLooked)]
    );
    assert_eq!(at(&phone).reads, 0);
    // The batch ends with the first one.
    let (step, outcome, reason) = {
        let report = control.batch(batch()).await;
        let stopped = report.stopped.unwrap();
        (stopped.step, stopped.report.outcome, stopped.report.reason)
    };
    assert_eq!((step, outcome), (1, Outcome::NotSent));
    assert_eq!(reason.as_ref(), check.problems.first().map(|(_, why)| why));
    assert_quiet(&phone, "");
}

#[tokio::test(start_paused = true)]
async fn a_check_says_what_only_a_batch_can_tell() {
    let phone = phone();
    let control = start(&phone);
    let ok = || by_name("확인");
    let gone = || Condition::Read(by_name("없음"));
    let time = Duration::from_secs(5);
    for (first, unsure) in [
        (Step::Wait(gone(), time), Unsure::Waits),
        (
            Step::If {
                pick: ok(),
                time: Duration::ZERO,
                then: 1,
                other: 0,
            },
            Unsure::Condition,
        ),
        (
            Step::Until {
                pick: ok(),
                time,
                times: 2,
                body: 1,
            },
            Unsure::Condition,
        ),
    ] {
        let batch = steps([first, Step::Go(Go::Home)]);
        let check = control.check_batch(batch, true).await.unwrap();
        assert_eq!(check.problems, [], "{unsure:?}");
        assert_eq!(check.unsure, [(0, unsure), (1, unsure)]);
    }
    let search = Step::Scroll {
        direction: Direction::Down,
        until: Some(Selector::name("없음")),
        max_steps: 5,
    };
    at(&phone).elements.extend(field());
    for (step, unsure) in [
        (enter("가", Field::Read), Unsure::Field),
        (search, Unsure::Search),
    ] {
        let check = control.check_batch(steps([step]), true).await.unwrap();
        assert_eq!(check.problems, []);
        assert_eq!(check.unsure, [(0, unsure)]);
    }
    let open = Launch {
        app: "com.example.maps".into(),
        ..Launch::default()
    };
    let batch = steps([Step::Capture, Step::Open(open), on("확인")]);
    let check = control.check_batch(batch, true).await.unwrap();
    assert_eq!(check.problems, []);
    let unsure = [Unsure::Picture, Unsure::Opens, Unsure::Later];
    assert_eq!(check.unsure, [0, 1, 2].map(|i| (i, unsure[i])));
    assert_quiet(&phone, "");
}

#[tokio::test(start_paused = true)]
async fn a_check_leaves_our_keyboard_connected() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let seen = control.capture().await.unwrap().id;
    let text = vouched("가", Layout::Korean, seen);
    let typed = control.type_text_and(text, Wait::Checked).await;
    assert_eq!(typed.outcome, Outcome::Sent, "{:?}", typed.reason);
    let (events, armed, released) = {
        let p = at(&phone);
        assert!(p.has_keys);
        (p.events.len(), p.times_armed, p.released_after.len())
    };
    let check = control
        .check_batch(steps([on("메모")]), true)
        .await
        .unwrap();
    assert_eq!(check.problems, []);
    assert_eq!(check.unsure, [(0, Unsure::Keyboard)]);
    let check = control.check_password_field(here().unwrap()).await;
    assert_eq!(check, Ok(Some(Unsure::Keyboard)));
    let p = at(&phone);
    assert!(p.has_keys);
    let now = (p.events.len(), p.times_armed, p.released_after.len());
    assert_eq!(now, (events, armed, released));
}

#[tokio::test(start_paused = true)]
async fn a_check_asks_the_gate_about_each_app_and_tells_it_of_no_step() {
    let phone = phone();
    let control = start(&phone);
    let open = |app: &str| {
        Step::Open(Launch {
            app: app.into(),
            ..Launch::default()
        })
    };
    let clerk = Arc::new(Clerk {
        refuses: Some(2),
        ..Clerk::default()
    });
    let batch = Batch {
        gate: Some(clerk.clone()),
        ..steps([point(), open("com.example.maps"), open("com.example.bank")])
    };
    let check = control.check_batch(batch, true).await.unwrap();
    let refused = Reason::Refused("not allowed".into());
    assert_eq!(check.problems, [(2, refused)]);
    assert!(clerk.heard.lock().unwrap().is_empty());
    assert_quiet(&phone, "");
}

/// Writes down everything, and refuses or holds up one step.
#[derive(Debug, Default)]
struct Clerk {
    refuses: Option<usize>,
    holds: Option<usize>,
    asked: Mutex<Vec<Option<Expect>>>,
    opens: Mutex<Vec<Option<Expect>>>,
    heard: Mutex<Vec<(usize, Outcome, Option<Reason>)>>,
}

impl Gate for Clerk {
    fn before<'a>(
        &'a self,
        next: Next<'a>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(next.app.cloned());
            self.opens.lock().unwrap().push(next.opens.cloned());
            if self.holds == Some(next.step) {
                std::future::pending::<()>().await;
            }
            if self.refuses == Some(next.step) {
                return Err("not allowed".into());
            }
            Ok(())
        })
    }

    fn after(&self, step: usize, report: &Report) {
        let line = (step, report.outcome, report.reason.clone());
        self.heard.lock().unwrap().push(line);
    }
}

#[tokio::test(start_paused = true)]
async fn a_gate_is_asked_before_every_step_and_told_how_it_ended() {
    let phone = phone();
    at(&phone).apps = vec![App {
        name: "지도".into(),
        bundle_id: "com.example.maps".into(),
        ..App::default()
    }];
    let clerk = Arc::new(Clerk {
        refuses: Some(2),
        ..Clerk::default()
    });
    let batch = Batch {
        gate: Some(clerk.clone()),
        ..steps([point(), Step::Open(launch("지도")), point(), point()])
    };
    let report = start(&phone).batch(batch).await;
    let refused = Reason::Refused("not allowed".into());
    assert_eq!(stop(&report), (2, Outcome::NotSent, refused.clone()));
    assert_eq!(taps(&phone), 1);
    let maps = Some(Expect::App("com.example.maps".into()));
    assert_eq!(*clerk.asked.lock().unwrap(), [here(), maps.clone(), maps]);
    assert_eq!(
        *clerk.heard.lock().unwrap(),
        [
            (0, Outcome::Sent, None),
            (1, Outcome::Sent, None),
            (2, Outcome::NotSent, Some(refused))
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_gate_that_waits_can_be_stopped_and_still_hears_the_end() {
    for how in 0..3 {
        let phone = phone();
        let control = start(&phone);
        let clerk = Arc::new(Clerk {
            holds: Some(1),
            ..Clerk::default()
        });
        let halt = Halt::default();
        let batch = Batch {
            gate: Some(clerk.clone()),
            halt: halt.clone(),
            ..steps(vec![point(); 3])
        };
        let task = tokio::spawn({
            let control = control.clone();
            async move { control.batch(batch).await }
        });
        sleep(Duration::from_secs(2)).await;
        let reason = match how {
            0 => {
                halt.stop();
                Reason::Halted
            }
            1 => {
                assert!(control.stop().await);
                Reason::Interrupted
            }
            _ => {
                task.abort();
                Reason::CallerLeft
            }
        };
        sleep(Duration::from_millis(100)).await;
        assert_eq!(taps(&phone), 1);
        let last = clerk.heard.lock().unwrap().last().cloned();
        assert_eq!(last, Some((1, Outcome::NotSent, Some(reason))));
    }
}

#[tokio::test(start_paused = true)]
async fn stopping_control_cuts_a_batch_short() {
    let phone = phone();
    let control = start(&phone);
    let long = Step::Tap {
        target: Target::Point(Point::new(0.5, 0.5).unwrap()),
        press: Press::Long(Duration::from_secs(9)),
    };
    let task = tokio::spawn({
        let control = control.clone();
        async move { control.batch(steps([point(), long, point()])).await }
    });
    sleep(Duration::from_secs(2)).await;
    let began = Instant::now();
    assert!(control.stop().await);
    assert!(began.elapsed() < Duration::from_millis(200));
    let report = task.await.unwrap();
    assert_eq!(stop(&report), (1, Outcome::Unknown, Reason::Interrupted));
    assert_eq!(taps(&phone), 2);
}

/// Taps for a phone like the real one, whose screen does not tell what covers it.
async fn many_points(phone: &Shared, control: &Control, count: usize) -> Batch {
    at(phone).covered = None;
    let seen = Some(control.capture().await.unwrap().id);
    Batch {
        seen,
        ..steps(vec![point(); count])
    }
}

fn downs(phone: &Shared) -> usize {
    let p = at(phone);
    p.events.iter().filter(|e| **e == Event::Down).count()
}

#[tokio::test(start_paused = true)]
async fn quick_taps_do_not_wait_for_slow_answers() {
    let phone = phone();
    let control = start(&phone);
    control.front().await.unwrap();
    at(&phone).front_delay = Duration::from_millis(1100);
    at(&phone).during_tree = Some(|p| assert!(p.events.is_empty(), "AX before the first point"));
    let report = control.batch(many_points(&phone, &control, 6).await).await;
    assert_eq!((report.done.len(), report.stopped), (6, None));
    assert!(report.done.iter().all(|r| r.outcome == Outcome::Sent));
    assert!(report.screen.is_some());
    let p = at(&phone);
    assert_eq!(p.events.len(), 12);
    assert_eq!(p.tree_requests, 1, "one AX check for all six points");
    let time = *p.times.last().unwrap() - p.times[0];
    assert!(time < Duration::from_millis(3000), "{time:?}");
}

#[tokio::test(start_paused = true)]
async fn a_permission_prompt_can_veto_a_picture_while_the_app_stays_in_front() {
    for root in [None, Some(""), Some(" "), Some("\u{200b}")] {
        for count in [1, 6] {
            let phone = unreadable();
            let control = start(&phone);
            let batch = many_points(&phone, &control, count).await;
            tree_of(&mut at(&phone)).app_name = root.map(str::to_owned);
            let report = control.batch(batch).await;
            assert_eq!(
                stop(&report),
                (0, Outcome::NotSent, Reason::CoveredBySystem)
            );
            assert_eq!(at(&phone).tree_requests, 1);
            assert_eq!(downs(&phone), 0);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_overlay_event_between_points_stops_the_run_without_polling() {
    let phone = unreadable();
    telling(&phone);
    let control = start(&phone);
    let batch = many_points(&phone, &control, 6).await;
    at(&phone).after_touches = Some((1, |p| {
        tree_of(p).app_name = Some(String::new());
        p.heard.as_ref().unwrap().log.changed(false);
    }));
    let report = control.batch(batch).await;
    assert_eq!(stop(&report), (1, Outcome::NotSent, Reason::Interrupted));
    assert_eq!(downs(&phone), 1);
    assert_eq!(at(&phone).tree_requests, 1);
}

#[tokio::test(start_paused = true)]
async fn a_picture_can_expire_during_the_cover_check() {
    let phone = unreadable();
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    sleep(Duration::from_secs(59)).await;
    at(&phone).slow_read = Some(SlowRead {
        number: 1,
        quick: true,
        elapsed: Duration::from_secs(2),
        no_data: false,
    });
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!(report.reason, Some(Reason::MayBeCovered));
    assert_eq!(at(&phone).tree_requests, 1);
    assert_eq!(downs(&phone), 0);
}

#[tokio::test(start_paused = true)]
async fn an_unfinished_cover_check_cannot_authorize_a_point() {
    for unavailable in [false, true] {
        let phone = unreadable();
        let control = start(&phone);
        let seen = Some(control.capture().await.unwrap().id);
        if unavailable {
            at(&phone).tree = Err(Unread::NoData(Duration::from_secs(1)));
        } else {
            at(&phone).endless = 1;
        }
        let report = control.tap(Tap { seen, ..middle() }).await;
        assert_eq!(report.outcome, Outcome::NotSent);
        assert!(matches!(report.reason, Some(Reason::NoScreen(_))));
        assert_eq!(downs(&phone), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn direct_answers_limit_quick_taps_after_the_app_has_gone() {
    // This phone has no listener. Only direct answers can advance the row.
    for (delay, most) in [(50, 0), (300, 3), (1100, 3), (2500, 3)] {
        for lifted in 1..=8 {
            let phone = phone();
            at(&phone).front_delay = Duration::from_millis(delay);
            at(&phone).after_touches = Some((lifted, |p| {
                p.front = Front::App("com.example.web".into());
            }));
            let control = start(&phone);
            let report = control.batch(many_points(&phone, &control, 20).await).await;
            let more = taps(&phone) - lifted;
            assert!(more <= most, "{delay} {lifted}: {more}");
            let stopped = report.stopped.unwrap();
            // Every tap is accounted for, and nothing uncertain counts as done.
            assert!(report.done.len() <= lifted, "{delay} {lifted}");
            assert_eq!(stopped.step, report.done.len());
            if stopped.report.outcome == Outcome::Unknown {
                assert_eq!(stopped.step + 1 + stopped.more_sent, taps(&phone));
                let tap = report.stopped_tap.unwrap();
                assert!(tap.sent && tap.screen.is_none());
            } else {
                assert_eq!((stopped.step, stopped.more_sent), (taps(&phone), 0));
            }
            assert!(matches!(
                stopped.report.reason,
                Some(Reason::WrongApp { .. })
            ));
        }
    }
}

/// No finger goes to the middle of this app.
fn keep_out_of_the_middle(control: &Control, of: &'static str) {
    control.avoiding(move |front, _| match front {
        None => Err(Reason::OffLimits),
        Some(Expect::App(app)) if app == of => Err(Reason::OffLimits),
        Some(_) => Ok(()),
    });
}

#[tokio::test(start_paused = true)]
async fn quick_taps_wait_where_another_app_has_a_part_that_is_off_limits() {
    const OTHER: &str = "com.example.web";
    for from in [here(), Some(Expect::Home)] {
        // How slow the answers are, and how long the other app takes to come.
        for (delay, late) in [(50, 0), (50, 200), (300, 200), (1100, 0), (2500, 200)] {
            for lifted in 1..=4 {
                let phone = phone();
                if from == Some(Expect::Home) {
                    at(&phone).front = Front::Home;
                }
                at(&phone).front_delay = Duration::from_millis(delay);
                let control = start(&phone);
                keep_out_of_the_middle(&control, OTHER);
                let batch = Batch {
                    expect: from.clone(),
                    ..many_points(&phone, &control, 8).await
                };
                let opens = async {
                    wait_while!(swipes(&phone) < lifted, Duration::from_millis(1));
                    sleep(Duration::from_millis(late)).await;
                    at(&phone).front = Front::App(OTHER.into());
                };
                let (report, ()) = tokio::join!(control.batch(batch), opens);
                assert_eq!(taps(&phone), lifted, "{from:?} {delay} {late}");
                let stopped = report.stopped.unwrap();
                let why = stopped.report.reason;
                assert!(matches!(why, Some(Reason::WrongApp { .. })), "{why:?}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn quick_taps_go_on_where_nothing_is_off_limits() {
    // How slow the answers are, whether some app has such a part there, and how long the taps may take.
    for (delay, has_part, most) in [
        (1100, false, 3000),
        (1100, true, 15000),
        (2500, true, 30000),
    ] {
        let phone = phone();
        let control = start(&phone);
        control.front().await.unwrap();
        at(&phone).front_delay = Duration::from_millis(delay);
        control.avoiding(move |front, _| match front {
            None if has_part => Err(Reason::OffLimits),
            _ => Ok(()),
        });
        let report = control.batch(many_points(&phone, &control, 6).await).await;
        assert_eq!((report.done.len(), report.stopped), (6, None));
        let p = at(&phone);
        let time = *p.times.last().unwrap() - p.times[0];
        assert!(time < Duration::from_millis(most), "{time:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn quick_taps_end_at_once_when_paused_or_without_an_answer() {
    for how in 0..3 {
        let phone = phone();
        at(&phone).front_delay = Duration::from_millis(1100);
        let control = start(&phone);
        let halt = Halt::default();
        let batch = Batch {
            halt: halt.clone(),
            ..many_points(&phone, &control, 20).await
        };
        let task = tokio::spawn({
            let control = control.clone();
            async move { control.batch(batch).await }
        });
        wait_while!(downs(&phone) < 2, Duration::from_millis(10));
        match how {
            0 => halt.stop(),
            1 => assert!(control.stop().await),
            _ => at(&phone).front_delay = Duration::from_secs(60),
        }
        let sent = downs(&phone);
        sleep(Duration::from_millis(400)).await;
        if how < 2 {
            assert!(downs(&phone) <= sent + 1, "{how}");
        }
        let report = task.await.unwrap();
        let stopped = report.stopped.unwrap();
        match how {
            // Nothing is sent after the pause, and one question makes the rest certain.
            0 => assert_eq!(
                (stopped.report.outcome, stopped.report.reason),
                (Outcome::NotSent, Some(Reason::Halted))
            ),
            1 => assert_eq!(stopped.report.reason, Some(Reason::Interrupted)),
            _ => {
                assert_eq!(stopped.report.outcome, Outcome::Unknown);
                // With no listener, a stalled direct check also stalls pacing.
                assert!(stopped.more_sent < Limits::default().quick_taps);
            }
        }
    }
}

/// A stop asks the phone nothing more. So a tap is certain only when the phone has already
/// said what was in front after it.
#[tokio::test(start_paused = true)]
async fn a_stop_leaves_a_quick_tap_certain_only_after_its_answer() {
    for (name, events, front_delay, outcome, done) in [
        ("while the finger is down", 3, 0, Outcome::Unknown, 1),
        ("before the answer", 4, 100, Outcome::Unknown, 1),
        ("after the answer", 4, 0, Outcome::NotSent, 2),
    ] {
        let phone = phone();
        let control = start(&phone);
        let batch = many_points(&phone, &control, 6).await;
        let before = at(&phone).events.len();
        let task = tokio::spawn({
            let control = control.clone();
            async move { control.batch(batch).await }
        });
        let sent = || at(&phone).events.len() - before;
        wait_while!(sent() < 3, Duration::from_millis(1));
        at(&phone).front_delay = Duration::from_millis(front_delay);
        wait_while!(sent() < events, Duration::from_millis(1));
        // Less than a finger stays down, and less than the time between two taps.
        sleep(Duration::from_millis(20)).await;
        assert!(control.stop().await);
        let report = task.await.unwrap();
        let stopped = report.stopped.unwrap();
        assert_eq!(stopped.report.reason, Some(Reason::Interrupted), "{name}");
        assert_eq!(stopped.report.outcome, outcome, "{name}");
        assert_eq!(report.done.len(), done, "{name}");
        assert_eq!(stopped.step, done, "{name}");
        assert_eq!(sent(), 4, "{name}");
    }
}

// --- Handing over ---

const DONE: HandOver = HandOver {
    lifted: true,
    at_rest: true,
};

#[tokio::test(start_paused = true)]
async fn handing_over_lifts_the_finger_and_then_ends_being_ready_at_once() {
    let phone = phone();
    let control = start(&phone);
    let first = running(&control, long_press()).await;
    let mut waiting = Vec::new();
    for _ in 0..5 {
        waiting.push(running(&control, middle()).await);
    }
    let began = Instant::now();
    assert_eq!(control.hand_over("taken_over").await, DONE);
    assert!(began.elapsed() < Duration::from_millis(200));
    assert!(!at(&phone).armed);
    assert_eq!(at(&phone).released_after, [2], "before the finger was up");
    let why = Some(Reason::StoppedBecause("taken_over".into()));
    assert_eq!(first.await.unwrap().reason, why);
    for task in waiting {
        let report = task.await.unwrap();
        assert_eq!(
            (report.outcome, report.reason),
            (Outcome::NotSent, why.clone())
        );
    }
    sleep(Duration::from_secs(90)).await;
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    assert_eq!(at(&phone).times_armed, 1, "ready again without a request");
}

#[tokio::test(start_paused = true)]
async fn an_idle_phone_is_handed_over_at_once_but_a_plain_stop_keeps_it_ready() {
    let phone = phone();
    let control = start(&phone);
    // Never ready yet.
    assert_eq!(control.hand_over("taken_over").await, DONE);
    control.tap(middle()).await;
    assert!(control.stop().await);
    assert!(at(&phone).armed);
    assert_eq!(control.hand_over("taken_over").await, DONE);
    assert!(!at(&phone).armed);
    // And it can be used again.
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
    assert!(at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn handing_over_goes_on_when_nobody_waits_for_it() {
    let phone = phone();
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    at(&phone).release_delay = Duration::from_secs(1);
    let short = Duration::from_millis(500);
    let handing = tokio::time::timeout(short, control.hand_over("taken_over"));
    assert!(handing.await.is_err());
    task.await.unwrap();
    sleep(Duration::from_secs(1)).await;
    assert!(!at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn a_finger_lifted_late_does_not_leave_the_phone_ready() {
    let phone = phone();
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    at(&phone).deaf = true;
    assert!(!control.hand_over("taken_over").await.lifted);
    task.await.unwrap();
    at(&phone).deaf = false;
    sleep(Duration::from_secs(5)).await;
    assert_eq!(at(&phone).events.last(), Some(&Event::Up));
    assert!(!at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn a_slow_end_of_being_ready_is_told_and_does_not_hide_that_the_finger_is_up() {
    let phone = phone();
    at(&phone).release_delay = Duration::from_secs(5);
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    let handed = control.hand_over("taken_over").await;
    assert_eq!((handed.lifted, handed.at_rest), (true, false));
    task.await.unwrap();
    sleep(Duration::from_secs(3)).await;
    assert!(!at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn handing_over_does_not_wait_for_a_connection() {
    let phone = phone();
    at(&phone).unlock_wait = Some(Duration::from_secs(600));
    let control = start(&phone);
    sleep(Duration::from_secs(1)).await;
    let began = Instant::now();
    assert_eq!(control.hand_over("taken_over").await, DONE);
    assert!(began.elapsed() < Duration::from_millis(100));
}

#[tokio::test(start_paused = true)]
async fn a_capture_from_before_the_owner_had_the_phone_does_not_count() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let shot = control.capture().await.unwrap().id;
    assert_eq!(control.hand_over("taken_over").await, DONE);
    control.hand_back();
    let tap = Tap {
        seen: Some(shot),
        ..middle()
    };
    assert_eq!(control.tap(tap).await.outcome, Outcome::NotSent);
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn handing_over_and_dropped_inputs_are_told_in_the_same_order_as_the_rest() {
    let phone = phone();
    let control = start(&phone);
    let mut events = control.events();
    let task = running(&control, long_press()).await;
    control.hand_over("taken_over").await;
    let running = task.await.unwrap();
    let tap = control.refuse_tap(&middle(), "taken_over");
    let batch = control.refuse_batch(&steps([point()]), "taken_over");
    control.hand_back();

    let why = Some(Reason::StoppedBecause("taken_over".into()));
    assert_eq!((tap.outcome, tap.reason), (Outcome::NotSent, why.clone()));
    let stopped = batch.stopped.unwrap().report;
    assert_eq!((stopped.outcome, stopped.reason), (Outcome::NotSent, why));
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);

    let told = told(&mut events).await;
    let kinds: Vec<_> = told
        .iter()
        .map(|e| serde_json::to_value(e.kind).unwrap())
        .collect();
    assert_eq!(kinds[0], "input.tap");
    assert_eq!(kinds[1], "control.taken");
    assert_eq!(kinds.last().unwrap(), "control.returned");
    let taken = &told[1];
    assert_eq!((taken.input, taken.state), (None, None));
    assert_eq!(taken.reason.as_deref(), Some("taken_over"));
    assert_eq!(
        states(&told, running.input),
        [State::Queued, State::Unknown]
    );
    let ends = told.iter().filter(|e| e.state == Some(State::NotSent));
    assert!(
        ends.clone()
            .all(|e| e.reason.as_deref() == Some("taken_over"))
    );
    // The tap, the batch, and the tap in it.
    assert_eq!(ends.count(), 3);
    for input in [tap.input, batch.input] {
        assert_eq!(states(&told, input), [State::Queued, State::NotSent]);
    }
}

// --- Events ---

/// What has been told so far.
async fn told(events: &mut Events) -> Vec<Told> {
    let mut all: Vec<Told> = Vec::new();
    while let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(1), events.next()).await {
        let seen = e.state == Some(State::Seen);
        assert_eq!(e.evidence, seen.then_some(Evidence::Stream));
        if let Some(last) = all.last() {
            assert_eq!(e.seq, last.seq + 1, "a gap");
        }
        all.push(e);
    }
    all
}

fn states(told: &[Told], input: Option<u64>) -> Vec<State> {
    assert!(input.is_some());
    let mine = told.iter().filter(|e| e.input == input);
    mine.map(|e| e.state.unwrap()).collect()
}

fn waiting(wait: Wait) -> Tap {
    Tap { wait, ..middle() }
}

/// A phone whose screen changes this long after a touch.
fn changing(after_ms: u64) -> Shared {
    let phone = phone();
    at(&phone).change_delay = Some(Duration::from_millis(after_ms));
    phone
}

#[tokio::test(start_paused = true)]
async fn a_tap_comes_back_as_soon_as_asked_and_its_events_go_on() {
    for (change, end) in [(Some(200), State::Seen), (None, State::NoChange)] {
        for wait in [Wait::Sent, Wait::Seen, Wait::Checked, Wait::Settled] {
            let phone = phone();
            at(&phone).change_delay = change.map(Duration::from_millis);
            at(&phone).front_delay = Duration::from_millis(700);
            let control = start(&phone);
            let mut events = control.events();
            let report = control.tap(waiting(wait)).await;
            let lifted = *at(&phone).times.last().unwrap();
            assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
            match wait {
                Wait::Sent => {
                    assert!(lifted.elapsed() < Duration::from_millis(5));
                    assert_eq!((report.change, report.checked), (Change::NotCompared, None));
                }
                Wait::Seen => {
                    let expected = if change.is_some() {
                        (Change::Changed, Some(Basis::Stream))
                    } else {
                        (Change::Same, Some(Basis::Stream))
                    };
                    assert_eq!((report.change, report.checked), expected);
                    let most = change.unwrap_or(1000) + 5;
                    assert!(lifted.elapsed() < Duration::from_millis(most));
                }
                _ => assert_eq!(report.front_changed, Some(false)),
            }
            sleep(Duration::from_secs(3)).await;
            let told = told(&mut events).await;
            assert_eq!(
                states(&told, report.input),
                [State::Queued, State::Sent, end],
                "{wait:?}"
            );
            // The next one is not held up by any of this.
            assert_eq!(control.tap(waiting(wait)).await.outcome, Outcome::Sent);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn what_cannot_be_judged_is_never_called_seen_or_unchanged() {
    let moving = Scene {
        is_still: false,
        changed: None,
        ..Scene::default()
    };
    // A screen that moves already, one that nobody watches, and a change that comes
    // sooner than the phone can answer.
    for how in 0..3 {
        let phone = changing(if how == 2 { 30 } else { 200 });
        let control = start(&phone);
        control.tap(waiting(Wait::Checked)).await;
        sleep(Duration::from_secs(2)).await;
        match how {
            0 => {
                at(&phone).stream.as_ref().unwrap().send_replace(moving);
            }
            1 => at(&phone).stream = None,
            _ => at(&phone).arm_delay = Duration::from_millis(200),
        }
        if how == 2 {
            // The first tap knew no better. This one gives the time of an answer.
            at(&phone).change_delay = None;
            let control = start(&phone);
            for ms in [None, Some(30)] {
                at(&phone).change_delay = ms.map(Duration::from_millis);
                let mut events = control.events();
                control.tap(waiting(Wait::Checked)).await;
                sleep(Duration::from_secs(2)).await;
                if ms.is_some() {
                    let told = told(&mut events).await;
                    assert_eq!(told.last().unwrap().state, Some(State::Sent));
                }
            }
            continue;
        }
        let mut events = control.events();
        let report = control.tap(waiting(Wait::Seen)).await;
        assert_eq!(report.outcome, Outcome::Sent, "{how}");
        assert_eq!(
            (report.change, report.checked),
            (Change::NotCompared, None),
            "{how}"
        );
        sleep(Duration::from_secs(3)).await;
        let told = told(&mut events).await;
        assert_eq!(states(&told, report.input), [State::Queued, State::Sent]);
    }
}

/// A batch without a tap has no time of its own finger, and must not take an older one.
#[tokio::test(start_paused = true)]
async fn a_batch_without_a_tap_does_not_tell_the_time_of_an_earlier_one() {
    let phone = phone();
    let control = start(&phone);
    control.tap(middle()).await;
    sleep(Duration::from_secs(30)).await;
    let mut events = control.events();
    let report = control.batch(steps([Step::Open(launch(APP))])).await;
    assert!(report.stopped.is_none(), "{report:?}");
    let told = told(&mut events).await;
    let sent = told.iter().find(|e| e.state == Some(State::Sent)).unwrap();
    assert!(sent.since_ms.unwrap() < 30_000, "{sent:?}");
}

/// The change of one tap must never be told as that of the next.
#[tokio::test(start_paused = true)]
async fn taps_in_a_row_never_take_the_change_of_another() {
    let mut seen = 0;
    for change in (60..=360).step_by(60) {
        for pause in (0..=700).step_by(50) {
            let phone = changing(change);
            at(&phone).arm_delay = Duration::from_millis(120);
            let control = start(&phone);
            let mut events = control.events();
            for _ in 0..4 {
                let report = control.tap(waiting(Wait::Sent)).await;
                assert_eq!(report.outcome, Outcome::Sent);
                sleep(Duration::from_millis(pause)).await;
            }
            sleep(Duration::from_secs(3)).await;
            for e in told(&mut events).await {
                if e.state == Some(State::Seen) {
                    let since = e.since_ms.unwrap();
                    assert!(since.abs_diff(change) <= 1, "{change} {pause}: {since}");
                    seen += 1;
                }
            }
        }
    }
    assert!(seen > 80, "{seen}");
}

/// Before the time of an answer is known, a change this soon is not from the tap.
#[tokio::test(start_paused = true)]
async fn the_first_tap_does_not_take_a_change_that_comes_at_once() {
    let phone = changing(9);
    let control = start(&phone);
    let mut events = control.events();
    let report = control.tap(waiting(Wait::Sent)).await;
    sleep(Duration::from_secs(3)).await;
    let told = told(&mut events).await;
    assert_eq!(states(&told, report.input), [State::Queued, State::Sent]);
}

#[tokio::test(start_paused = true)]
async fn a_change_from_before_the_touch_does_not_count() {
    let phone = phone();
    let stream = at(&phone).stream.clone().unwrap();
    stream.send_replace(Scene {
        is_still: true,
        changed: Some(Instant::now()),
        ..Scene::default()
    });
    let control = start(&phone);
    assert_eq!(control.tap(waiting(Wait::Seen)).await.change, Change::Same);
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_may_be_lost_becomes_unknown_later_and_blocks_the_next() {
    for wait in [Wait::Sent, Wait::Seen] {
        let phone = phone();
        at(&phone).after_touches = Some((1, |p| p.front_lost = true));
        let control = start(&phone);
        let mut events = control.events();
        let report = control.tap(waiting(wait)).await;
        let expected = if wait == Wait::Sent {
            Outcome::Sent
        } else {
            Outcome::Unknown
        };
        assert_eq!(report.outcome, expected);
        sleep(Duration::from_secs(3)).await;
        let told = told(&mut events).await;
        assert_eq!(
            states(&told, report.input),
            [State::Queued, State::Sent, State::Unknown]
        );
        let next = control.tap(waiting(wait)).await;
        assert_eq!(next.reason, Some(Reason::LookFirst));
        assert_eq!(taps(&phone), 1);
        control.capture().await.unwrap();
        assert_eq!(control.tap(waiting(wait)).await.outcome, Outcome::Sent);
    }
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_never_went_out_says_so() {
    let phone = phone();
    at(&phone).front = Front::App("com.example.web".into());
    let control = start(&phone);
    let mut events = control.events();
    let report = control.tap(waiting(Wait::Sent)).await;
    assert_not_sent(&report, &phone);
    let refused = told(&mut events).await;
    assert_eq!(
        states(&refused, report.input),
        [State::Queued, State::NotSent]
    );
    // The reason never names the app in front.
    assert_eq!(
        refused[1].reason.as_deref(),
        Some("the expected app is not in front")
    );

    // A caller who leaves while waiting.
    at(&phone).front_delay = Duration::from_secs(2);
    let busy = tokio::spawn({
        let control = control.clone();
        async move { control.front().await }
    });
    sleep(Duration::from_millis(100)).await;
    let left = tokio::time::timeout(Duration::from_millis(100), control.tap(middle())).await;
    assert!(left.is_err());
    busy.await.unwrap().unwrap();
    sleep(Duration::from_secs(1)).await;
    let told = told(&mut events).await;
    let next = report.input.map(|i| i + 1);
    assert_eq!(states(&told, next), [State::Queued, State::NotSent]);
}

#[tokio::test(start_paused = true)]
async fn a_broken_tap_is_unknown_to_everyone() {
    for broken_at in 0..2 {
        let phone = phone();
        at(&phone).broken = Some((broken_at, Break::Hang));
        let control = start(&phone);
        let mut events = control.events();
        let report = control.tap(waiting(Wait::Sent)).await;
        assert_eq!(report.outcome, Outcome::Unknown);
        let told = told(&mut events).await;
        assert_eq!(states(&told, report.input), [State::Queued, State::Unknown]);
    }
}

/// Breaks down when it is asked about this step.
#[derive(Debug)]
struct Breaks(usize);

impl Gate for Breaks {
    fn before<'a>(
        &'a self,
        next: Next<'a>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        assert!(next.step != self.0, "on purpose");
        Box::pin(async { Ok(()) })
    }

    fn after(&self, _: usize, _: &Report) {}
}

#[tokio::test(start_paused = true)]
async fn a_batch_that_breaks_down_is_only_safe_to_repeat_before_its_first_input() {
    for (breaks_at, end) in [
        (0, State::NotSent),
        (1, State::Unknown),
        (2, State::Unknown),
    ] {
        let phone = phone();
        let control = start(&phone);
        let mut events = control.events();
        let batch = Batch {
            gate: Some(Arc::new(Breaks(breaks_at))),
            ..steps(vec![one_swipe(), point(), point()])
        };
        control.batch(batch).await;
        let told = told(&mut events).await;
        let batch = told.iter().find(|e| e.kind == EventKind::Batch).unwrap();
        assert_eq!(states(&told, batch.input), [State::Queued, end]);
    }
}

#[tokio::test(start_paused = true)]
async fn everything_that_a_stop_ends_has_its_reason() {
    let phone = phone();
    let control = start(&phone);
    let mut events = control.events();
    let long = Tap {
        press: Press::Long(Duration::from_secs(5)),
        ..middle()
    };
    let spawn = |tap: Tap| {
        let control = control.clone();
        tokio::spawn(async move { control.tap(tap).await })
    };
    let running = spawn(long);
    sleep(Duration::from_secs(1)).await;
    let queued = spawn(middle());
    sleep(Duration::from_millis(100)).await;
    assert!(control.stop_because("taken_over").await);
    let why = Some(Reason::StoppedBecause("taken_over".into()));
    let (running, queued) = (running.await.unwrap(), queued.await.unwrap());
    // A finger that was down may have done something.
    assert_eq!((running.outcome, &running.reason), (Outcome::Unknown, &why));
    assert_eq!((queued.outcome, &queued.reason), (Outcome::NotSent, &why));
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    let told = told(&mut events).await;
    for (report, end) in [(running, State::Unknown), (queued, State::NotSent)] {
        assert_eq!(states(&told, report.input), [State::Queued, end]);
        let last = told.iter().rfind(|e| e.input == report.input).unwrap();
        assert_eq!(last.reason.as_deref(), Some("taken_over"));
    }
    // It is not left over for a stop without one.
    control.capture().await.unwrap();
    let running = spawn(waiting(Wait::Settled));
    sleep(Duration::from_millis(10)).await;
    assert!(control.stop().await);
    assert_eq!(running.await.unwrap().reason, Some(Reason::Interrupted));
}

#[tokio::test(start_paused = true)]
async fn quick_single_taps_wait_for_one_answer_each() {
    for wait in [Wait::Sent, Wait::Seen] {
        let phone = changing(150);
        at(&phone).readable = false;
        at(&phone).front_delay = Duration::from_millis(700);
        at(&phone).arm_delay = Duration::from_millis(80);
        let control = start(&phone);
        for _ in 0..6 {
            let tap = Tap {
                seen: Some(control.capture().await.unwrap().id),
                ..waiting(wait)
            };
            assert_eq!(control.tap(tap).await.outcome, Outcome::Sent);
        }
        let p = at(&phone);
        for i in 1..6 {
            let time = p.times[2 * i] - p.times[2 * i - 1];
            assert!(time < Duration::from_millis(800), "{wait:?}: {time:?}");
        }
    }
    // The app may still change in between, for one more tap at most.
    for lifted in 1..4 {
        let phone = phone();
        at(&phone).front_delay = Duration::from_millis(700);
        at(&phone).after_touches = Some((lifted, |p| {
            p.front = Front::App("com.example.web".into());
        }));
        let control = start(&phone);
        while control.tap(waiting(Wait::Sent)).await.outcome == Outcome::Sent {}
        assert!(taps(&phone) <= lifted + 1);
    }
}

/// The phone answers one question at a time, so the next one may have to wait for the
/// one from after the last tap. Its answer is only as old as when it went out.
#[tokio::test(start_paused = true)]
async fn an_answer_is_not_too_old_because_its_question_had_to_wait() {
    for leaves in [false, true] {
        let phone = changing(150);
        at(&phone).readable = false;
        at(&phone).front_delay = Duration::from_millis(1100);
        let control = start(&phone);
        let mut tap = Tap {
            seen: Some(control.capture().await.unwrap().id),
            ..waiting(Wait::Seen)
        };
        assert_eq!(control.tap(tap.clone()).await.outcome, Outcome::Sent);
        // Too long for the first answer to be good enough, and it is not there yet.
        sleep(Duration::from_millis(600)).await;
        tap.seen = Some(control.capture().await.unwrap().id);
        if leaves {
            let phone = phone.clone();
            tokio::spawn(async move {
                sleep(Duration::from_millis(100)).await;
                at(&phone).front = Front::App("com.example.web".into());
            });
        }
        let (started, asked) = (Instant::now(), at(&phone).questions);
        let report = control.tap(tap).await;
        assert_eq!(report.outcome == Outcome::Sent, !leaves, "{report:?}");
        assert_eq!(taps(&phone), if leaves { 1 } else { 2 });
        if !leaves {
            assert!(started.elapsed() < Duration::from_secs(2));
            assert_eq!(at(&phone).questions - asked, 2, "one before, one after");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_tells_as_a_whole_if_the_screen_changed() {
    for (change, end) in [(Some(150), Change::Changed), (None, Change::Same)] {
        for show in [false, true] {
            let phone = phone();
            at(&phone).front_delay = Duration::from_millis(700);
            at(&phone).change_delay = change.map(Duration::from_millis);
            let control = start(&phone);
            let batch = Batch {
                show,
                ..many_points(&phone, &control, 6).await
            };
            at(&phone).readable = false;
            let captures = at(&phone).captures;
            let mut events = control.events();
            let report = control.batch(batch).await;
            assert_eq!((report.done.len(), report.change), (6, end));
            assert_eq!(report.front, Some(Front::App(APP.into())));
            assert_eq!(at(&phone).captures - captures, usize::from(show));
            assert_eq!(report.capture.is_some(), show);
            if change.is_some() && !show {
                let last = *at(&phone).times.last().unwrap();
                let time = last.elapsed();
                assert!(time < Duration::from_millis(710), "{time:?}");
            }
            sleep(Duration::from_secs(2)).await;
            let told = told(&mut events).await;
            let whole = if change.is_some() {
                State::Seen
            } else {
                State::NoChange
            };
            assert_eq!(
                states(&told, report.input),
                [State::Queued, State::Sent, whole]
            );
            for e in told.iter().filter(|e| e.input == report.input) {
                assert_eq!(e.kind, EventKind::Batch);
            }
            // Nobody can say which tap did it.
            for tap in &report.done {
                assert_eq!(states(&told, tap.input), [State::Queued, State::Sent]);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_on_a_moving_screen_does_not_claim_that_nothing_changed() {
    let phone = phone();
    at(&phone)
        .stream
        .as_ref()
        .unwrap()
        .send_replace(Scene::default());
    let control = start(&phone);
    let mut events = control.events();
    let report = control.batch(steps(vec![point(); 3])).await;
    assert_eq!((report.done.len(), report.change), (3, Change::NotCompared));
    let told = told(&mut events).await;
    assert_eq!(states(&told, report.input), [State::Queued, State::Sent]);
}

#[tokio::test(start_paused = true)]
async fn every_tap_of_a_batch_has_events_that_match_its_report() {
    // Pauses in between make the taps go one by one.
    for one_by_one in [false, true] {
        for lifted in 1..=6 {
            let phone = changing(100);
            at(&phone).front_delay = Duration::from_millis(700);
            at(&phone).after_touches = Some((lifted, |p| {
                p.front = Front::App("com.example.web".into());
            }));
            let control = start(&phone);
            let mut batch = many_points(&phone, &control, 8).await;
            if one_by_one {
                let pause = Step::Pause(Duration::from_millis(1));
                batch.steps = (0..8).flat_map(|_| [point(), pause.clone()]).collect();
            }
            let is_tap = |s: &Step| matches!(s, Step::Tap { .. });
            let is_tap: Vec<bool> = batch.steps.iter().map(is_tap).collect();
            let mut events = control.events();
            let report = control.batch(batch).await;
            sleep(Duration::from_secs(3)).await;
            let told = told(&mut events).await;
            let stopped = report.stopped.unwrap();
            let whole = states(&told, report.input);
            if stopped.report.outcome == Outcome::Unknown {
                assert_eq!(whole, [State::Queued, State::Unknown]);
            } else {
                assert_eq!(whole, [State::Queued, State::Sent, State::Seen]);
            }
            // The numbers after that of the batch are those of its taps.
            let mut input = report.input;
            let mut count = 0;
            for (step, _) in is_tap.iter().enumerate().filter(|(_, is_tap)| **is_tap) {
                input = input.map(|i| i + 1);
                count += 1;
                let states = states(&told, input);
                if let Some(done) = report.done.get(step) {
                    assert_eq!(done.input, input);
                    assert_eq!(states, [State::Queued, State::Sent]);
                } else if count <= taps(&phone) {
                    // Sent, and perhaps to the wrong app.
                    assert_eq!(states[..2], [State::Queued, State::Sent]);
                } else {
                    assert_eq!(states, [State::Queued, State::NotSent], "{lifted} {step}");
                }
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn getting_ready_and_the_check_of_the_app_share_the_time() {
    let phone = phone();
    at(&phone).front_delay = Duration::from_millis(700);
    at(&phone).arm_delay = Duration::from_millis(1000);
    let control = start(&phone);
    control.front().await.unwrap();
    let before = many_points(&phone, &control, 1).await;
    at(&phone).readable = false;
    let began = Instant::now();
    assert_eq!(control.batch(before).await.stopped, None);
    let down = at(&phone).times[0] - began;
    // The unsupported reading and its question take 800 ms. The one AX
    // cover check precedes the two operations that should overlap.
    assert_eq!(at(&phone).tree_requests, 1);
    assert!(
        down < Duration::from_millis(1850) + at(&phone).read_delay,
        "{down:?}"
    );

    // An answer that was too long on its way is not enough.
    let phone = self::phone();
    at(&phone).arm_delay = Duration::from_millis(2000);
    let control = start(&phone);
    let phone_later = phone.clone();
    tokio::spawn(async move {
        sleep(Duration::from_millis(1500)).await;
        at(&phone_later).front = Front::App("com.example.web".into());
    });
    assert_not_sent(&control.tap(middle()).await, &phone);
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_got_ready_for_the_wrong_app_is_let_go_again() {
    let phone = phone();
    let control = start(&phone);
    control.tap(middle()).await;
    sleep(Duration::from_secs(40)).await;
    at(&phone).readable = false;
    at(&phone).front = Front::Locked;
    at(&phone).covered = None;
    let seen = Some(control.capture().await.unwrap().id);
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!(report.outcome, Outcome::NotSent, "{:?}", report.reason);
    assert_eq!(taps(&phone), 1);
    assert!(!at(&phone).armed);
}

// --- Swipes, keys and buttons ---

fn swipe(from: (f64, f64), to: (f64, f64), ms: u64) -> Swipe {
    Swipe {
        expect: here(),
        seen: None,
        from: Point::new(from.0, from.1).unwrap(),
        to: Point::new(to.0, to.1).unwrap(),
        hold: Duration::ZERO,
        time: Duration::from_millis(ms),
    }
}

fn two(from: f64, to: f64, turn: f64) -> Gesture {
    Gesture {
        expect: here(),
        seen: None,
        fingers: Moves::Two {
            around: Point::new(0.5, 0.5).unwrap(),
            from,
            to,
            turn,
        },
        hold: Duration::ZERO,
        time: Duration::from_millis(500),
    }
}

/// How far two fingers are apart in points, and at which angle.
fn apart(fingers: &Fingers, size: (f64, f64)) -> (f64, f64) {
    let [a, b] = fingers.at() else {
        panic!("not two fingers")
    };
    let (x, y) = ((b.x() - a.x()) * size.0, (b.y() - a.y()) * size.1);
    (x.hypot(y), y.atan2(x).to_degrees())
}

#[tokio::test(start_paused = true)]
async fn two_fingers_open_close_and_turn_around_a_point() {
    for (from, to, turn) in [(0.2, 0.6, 0.0), (0.6, 0.2, 0.0), (0.4, 0.4, 90.0)] {
        let phone = phone();
        let report = start(&phone).gesture(two(from, to, turn)).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        let p = at(&phone);
        let size = (400.0, 800.0);
        let (last, moves) = p.fingers.split_last().unwrap();
        assert!(!last.are_down && moves.iter().all(|f| f.are_down));
        let ends = [(&moves[0], from, 0.0), (moves.last().unwrap(), to, turn)];
        for (fingers, wide, angle) in ends {
            let (far, turned) = apart(fingers, size);
            assert!((far - wide * size.0).abs() < 0.5, "{far}");
            assert!((turned - angle).abs() < 0.5, "{turned}");
        }
        // They lift where they were.
        assert_eq!(last.at(), moves.last().unwrap().at());
        // Turning keeps them equally far apart.
        if from == to {
            let same = |f: &Fingers| (apart(f, size).0 - from * size.0).abs() < 0.5;
            assert!(moves.iter().all(same));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn every_finger_has_its_own_path() {
    let phone = phone();
    let place = |x, y| Point::new(x, y).unwrap();
    let paths: Vec<_> = (1..=5)
        .map(|i| {
            (
                place(f64::from(i) / 6.0, 0.7),
                place(f64::from(i) / 6.0, 0.3),
            )
        })
        .collect();
    let gesture = Gesture {
        fingers: Moves::Paths(paths.clone()),
        ..two(0.2, 0.6, 0.0)
    };
    let report = start(&phone).gesture(gesture).await;
    assert_eq!(report.outcome, Outcome::Sent);
    let p = at(&phone);
    let starts: Vec<_> = paths.iter().map(|path| path.0).collect();
    let ends: Vec<_> = paths.iter().map(|path| path.1).collect();
    assert_eq!(p.fingers[0].at(), starts);
    assert_eq!(p.fingers.last().unwrap().at(), ends);
}

#[tokio::test(start_paused = true)]
async fn fingers_cut_short_are_all_lifted_and_the_result_is_unknown() {
    for broken_at in [0, 1, 12, 25] {
        let phone = phone();
        at(&phone).broken = Some((broken_at, Break::Hang));
        let report = start(&phone).gesture(two(0.2, 0.6, 0.0)).await;
        assert_eq!(report.outcome, Outcome::Unknown);
        let p = at(&phone);
        let last = p.fingers.last().unwrap();
        assert!(!last.are_down);
        assert_eq!(last.at().len(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn impossible_fingers_or_ones_for_another_app_are_refused() {
    let phone = phone();
    let control = start(&phone);
    let middle = Point::new(0.5, 0.5).unwrap();
    let edge = Moves::Two {
        around: Point::new(0.1, 0.5).unwrap(),
        from: 0.1,
        to: 0.6,
        turn: 0.0,
    };
    let with = |fingers| Gesture {
        fingers,
        ..two(0.2, 0.6, 0.0)
    };
    for gesture in [
        two(0.4, 0.4, 0.0),
        two(0.0, 0.4, 0.0),
        two(0.2, 1.1, 0.0),
        two(0.2, f64::NAN, 0.0),
        two(0.2, 0.4, f64::INFINITY),
        two(0.2, 0.4, 400.0),
        with(edge),
        with(Moves::Paths(vec![(middle, middle)])),
        with(Moves::Paths(vec![(middle, middle); 6])),
        Gesture {
            hold: Duration::from_secs(10),
            ..two(0.2, 0.6, 0.0)
        },
    ] {
        let report = control.gesture(gesture).await;
        assert_not_sent(&report, &phone);
        assert!(matches!(report.reason, Some(Reason::Invalid(_))));
    }
    at(&phone).front = Front::App("com.example.web".into());
    let report = control.gesture(two(0.2, 0.6, 0.0)).await;
    assert_not_sent(&report, &phone);
}

#[tokio::test(start_paused = true)]
async fn a_batch_drags_and_moves_two_fingers_in_its_own_app() {
    let phone = phone();
    // Its own app counts, not one that the step names.
    let elsewhere = Some(Expect::App("com.example.web".into()));
    let drag = Swipe {
        expect: elsewhere.clone(),
        ..swipe((0.2, 0.7), (0.8, 0.3), 300)
    };
    let zoom = Gesture {
        expect: elsewhere,
        ..two(0.2, 0.6, 0.0)
    };
    let batch = steps([Step::Swipe(drag), Step::Gesture(zoom)]);
    let report = start(&phone).batch(batch).await;
    assert_eq!((report.done.len(), report.stopped), (2, None));
    let p = at(&phone);
    assert_eq!((p.events[0], p.events[1]), (Event::Down, Event::Move));
    assert!(!p.fingers.last().unwrap().are_down);
}

#[tokio::test(start_paused = true)]
async fn a_batch_with_an_impossible_gesture_sends_nothing() {
    for wrong in [
        Step::Gesture(two(0.4, 0.4, 0.0)),
        Step::Swipe(swipe((0.5, 0.5), (0.5, 0.5), 300)),
        Step::Swipe(swipe((0.2, 0.5), (0.5, 0.5), 11_000)),
    ] {
        let phone = phone();
        let report = start(&phone).batch(steps([point(), wrong])).await;
        let stopped = report.stopped.unwrap();
        assert_eq!((stopped.step, report.done.len()), (1, 0));
        assert!(matches!(stopped.report.reason, Some(Reason::Invalid(_))));
        assert_eq!(taps(&phone), 0);
    }
}

/// iOS takes a finger from the edge, and nobody can tell what it shows then.
#[tokio::test(start_paused = true)]
async fn with_apps_to_keep_out_of_no_finger_starts_at_the_top_or_bottom_edge() {
    let at_height = |y| {
        let place = |x| Point::new(x, y).unwrap();
        let low = |x| Point::new(x, 0.6).unwrap();
        let mut around = two(0.2, 0.6, 0.0);
        if let Moves::Two { around, .. } = &mut around.fingers {
            *around = place(0.5);
        }
        let mut paths = two(0.2, 0.6, 0.0);
        paths.fingers = Moves::Paths(vec![(low(0.3), low(0.4)), (place(0.7), low(0.8))]);
        [
            Step::Swipe(swipe((0.9, y), (0.9, 0.5), 300)),
            Step::Gesture(around),
            Step::Gesture(paths),
        ]
    };
    let bank = || vec!["com.example.Bank".to_owned()];
    // Where it begins, whether an app is kept out of, and why it is refused.
    for (y, keep_out, expected) in [
        (0.0, bank(), Some(Reason::TopEdge)),
        (0.079, bank(), Some(Reason::TopEdge)),
        (0.08, bank(), None),
        (0.0, Vec::new(), None),
        (0.95, bank(), None),
        (0.951, bank(), Some(Reason::BottomEdge)),
        (1.0, bank(), Some(Reason::BottomEdge)),
        (1.0, Vec::new(), None),
    ] {
        for step in at_height(y) {
            let phone = phone();
            let control = start(&phone).keeping_out(keep_out.clone());
            let alone = match step.clone() {
                Step::Swipe(swipe) => control.swipe(swipe).await,
                Step::Gesture(gesture) => control.gesture(gesture).await,
                _ => unreachable!(),
            };
            let goes = expected.is_none();
            assert_eq!(alone.reason, expected, "{y} {step:?}");
            assert_eq!(at(&phone).events.is_empty(), !goes);
            // In a batch, nothing before it goes out either.
            let phone = self::phone();
            let batch = Batch {
                keep_out: keep_out.clone(),
                ..steps([point(), step.clone()])
            };
            let stopped = start(&phone).batch(batch).await.stopped;
            let reason = stopped.and_then(|stopped| stopped.report.reason);
            assert_eq!(reason, expected, "{y} {step:?}");
            assert_eq!(at(&phone).events.is_empty(), !goes);
        }
    }
    // To end there is fine, and so is a scroll.
    let phone = phone();
    let control = start(&phone).keeping_out(bank());
    for end in [0.0, 1.0] {
        let to_edge = control.swipe(swipe((0.5, 0.6), (0.5, end), 300)).await;
        assert_eq!((to_edge.outcome, to_edge.reason), (Outcome::Sent, None));
    }
    // A tap there is for the app.
    let low = Target::Point(Point::new(0.5, 0.98).unwrap());
    assert_eq!(control.tap(tap_on(low)).await.outcome, Outcome::Sent);
    let scrolled = control.scroll(scroll_to(None)).await;
    assert_eq!(scrolled.outcome, Outcome::Sent);
}

/// Everything that moves a finger at a place that nobody looked at in a batch.
fn blind() -> [Step; 3] {
    [
        one_swipe(),
        Step::Swipe(swipe((0.2, 0.7), (0.8, 0.3), 300)),
        Step::Gesture(two(0.2, 0.6, 0.0)),
    ]
}

/// Repeats so many steps for three rounds, because what it looks for never comes.
fn repeat(body: usize) -> Step {
    Step::Until {
        pick: Picker::new(|_| Err(Unpicked::NotYet)),
        time: Duration::from_secs(60),
        times: 3,
        body,
    }
}

#[tokio::test(start_paused = true)]
async fn a_repeat_reports_only_the_stopped_rounds_tap() {
    for round in [2usize, 3] {
        for sent in [true, false] {
            let phone = phone();
            if sent {
                at(&phone).after_touches = Some((round, |p| p.front_lost = true));
            } else {
                at(&phone).broken = Some(((round - 1) * 2, Break::Lose));
            }
            let batch = steps([repeat(1), point(), point()]);
            let report = start(&phone).batch(batch).await;
            assert_eq!(stop(&report).0, 1);
            assert_eq!(stop(&report).1, Outcome::Unknown);
            assert_eq!(report.rounds, [(0, (round - 1) as u32)]);
            let tap = report.stopped_tap.unwrap();
            assert_eq!(tap.sent, sent, "round {round}");
            assert!(tap.screen.is_none());
            let p = at(&phone);
            let downs = p.events.iter().filter(|e| **e == Event::Down).count();
            assert_eq!(downs, round - 1 + usize::from(sent));
            if round == 2 && sent {
                assert_eq!(
                    (p.questions, p.reads, p.tree_requests, p.captures),
                    (12, 2, 2, 0)
                );
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_repeat_drags_and_moves_two_fingers_in_every_round() {
    let phone = phone();
    let [_, drag, zoom] = blind();
    let batch = steps([repeat(2), drag, zoom]);
    let report = start(&phone).batch(batch).await;
    assert_eq!(report.rounds, [(0, 3)]);
    assert_eq!(report.stopped.unwrap().step, 0);
    let p = at(&phone);
    let lifted = p.fingers.iter().filter(|fingers| !fingers.are_down).count();
    assert_eq!(lifted, 3);
    let drags = p.events.windows(2);
    let drags = drags.filter(|two| **two == [Event::Down, Event::Move]);
    assert_eq!(drags.count(), 3);
}

/// What nobody looked at since the keyboard came is not touched, also not in the next round.
#[tokio::test(start_paused = true)]
async fn a_text_in_a_repeat_or_a_condition_keeps_every_gesture_away() {
    let tap_and_type = || [on("Field"), enter("ab", Field::Focused)];
    let when = |then, other| Step::If {
        pick: Picker::new(|_| Err(Unpicked::NotYet)),
        time: Duration::from_secs(1),
        then,
        other,
    };
    for gesture in blind() {
        let [tap, text] = tap_and_type();
        let mut cases = vec![(vec![repeat(3), tap, text, gesture.clone()], 3)];
        let [tap, text] = tap_and_type();
        cases.push((vec![repeat(3), gesture.clone(), tap, text], 1));
        let [tap, text] = tap_and_type();
        cases.push((vec![repeat(2), tap, text, gesture.clone()], 3));
        let [tap, text] = tap_and_type();
        cases.push((vec![when(3, 0), tap, text, gesture.clone()], 3));
        let [tap, text] = tap_and_type();
        cases.push((vec![when(2, 0), tap, text, gesture.clone()], 3));
        for (batch, refused_at) in cases {
            let phone = phone();
            let report = start(&phone).batch(steps(batch)).await;
            let stopped = report.stopped.unwrap();
            assert_eq!(stopped.step, refused_at, "{gesture:?}");
            assert!(matches!(stopped.report.reason, Some(Reason::Invalid(_))));
            assert!(at(&phone).events.is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_gesture_in_a_repeat_waits_for_a_look_when_one_is_due() {
    for gesture in blind() {
        let phone = phone();
        let control = start(&phone);
        let long = Tap {
            press: Press::Long(Duration::from_secs(5)),
            ..middle()
        };
        let left = tokio::time::timeout(Duration::from_secs(2), control.tap(long)).await;
        assert!(left.is_err());
        sleep(Duration::from_millis(100)).await;
        let before = at(&phone).events.len();
        let report = control.batch(steps([repeat(1), gesture])).await;
        let stopped = report.stopped.unwrap();
        assert_eq!(stopped.step, 1);
        assert_eq!(stopped.report.reason, Some(Reason::LookFirst));
        assert_eq!(at(&phone).events.len(), before);
    }
}

#[tokio::test(start_paused = true)]
async fn a_gesture_in_a_repeat_asks_every_round_whether_a_part_is_off_limits() {
    for gesture in blind() {
        let phone = phone();
        let control = start(&phone);
        let rounds = Arc::new(Mutex::new(0));
        control.avoiding(move |front, way| {
            if way.is_empty() {
                return Ok(());
            }
            assert_eq!(front.cloned(), here());
            let mut rounds = rounds.lock().unwrap();
            *rounds += 1;
            // One finger asks once, and two ask twice.
            match *rounds > 2 {
                true => Err(Reason::OffLimits),
                false => Ok(()),
            }
        });
        let report = control.batch(steps([repeat(1), gesture.clone()])).await;
        let stopped = report.stopped.unwrap();
        assert_eq!(stopped.step, 1, "{gesture:?}");
        assert_eq!(stopped.report.outcome, Outcome::NotSent);
        assert_eq!(stopped.report.reason, Some(Reason::OffLimits));
        let expected = match gesture {
            Step::Gesture(_) => 1,
            _ => 2,
        };
        assert_eq!(rounds_done(&report.rounds), expected);
    }
}

fn rounds_done(rounds: &[(usize, u32)]) -> u32 {
    rounds.iter().map(|(_, rounds)| rounds).sum()
}

fn key(key: Key) -> KeyPress {
    KeyPress {
        key,
        expect: here(),
        seen: None,
    }
}

#[tokio::test(start_paused = true)]
async fn a_swipe_takes_the_time_it_was_given() {
    for ms in [32, 300, 1000, 10_000] {
        let phone = phone();
        let report = start(&phone).swipe(swipe((0.9, 0.5), (0.1, 0.5), ms)).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        let p = at(&phone);
        assert_eq!((p.events[0], p.events[1]), (Event::Down, Event::Move));
        assert_eq!(p.events.last(), Some(&Event::Up));
        let time = (*p.times.last().unwrap() - p.times[0]).as_millis() as u64;
        assert!(time.abs_diff(ms) <= ms / 10 + 20, "{ms}: {time}");
    }
}

fn drag(hold: u64, ms: u64) -> Swipe {
    Swipe {
        hold: Duration::from_millis(hold),
        ..swipe((0.2, 0.3), (0.8, 0.3), ms)
    }
}

#[tokio::test(start_paused = true)]
async fn a_finger_can_rest_before_it_moves() {
    for hold in [500, 9000] {
        let phone = phone();
        let report = start(&phone).swipe(drag(hold, 1000)).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        let p = at(&phone);
        assert_eq!((p.events[0], p.events[1]), (Event::Down, Event::Move));
        assert_eq!(p.events.last(), Some(&Event::Up));
        let rested = (p.times[1] - p.times[0]).as_millis() as u64;
        assert!(rested.abs_diff(hold) <= 40, "{hold}: {rested}");
        let moved = (*p.times.last().unwrap() - p.times[1]).as_millis() as u64;
        assert!(moved.abs_diff(1000) <= 120, "{hold}: {moved}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_finger_that_rests_is_lifted_when_it_is_stopped() {
    let phone = phone();
    let control = start(&phone);
    let (report, _) = tokio::join!(control.swipe(drag(5000, 1000)), async {
        while at(&phone).events.is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
        sleep(Duration::from_secs(1)).await;
        control.stop().await
    });
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
}

#[tokio::test(start_paused = true)]
async fn an_impossible_swipe_or_one_for_another_app_is_refused() {
    let phone = phone();
    let control = start(&phone);
    for swipe in [
        swipe((0.5, 0.5), (0.5, 0.5), 300),
        swipe((0.5, 0.5), (0.5, 0.1), 5),
        swipe((0.5, 0.5), (0.5, 0.1), 10_001),
        drag(9001, 1000),
        Swipe {
            hold: Duration::MAX,
            ..drag(0, 1000)
        },
    ] {
        let report = control.swipe(swipe).await;
        assert_not_sent(&report, &phone);
        assert!(matches!(report.reason, Some(Reason::Invalid(_))));
    }
    at(&phone).front = Front::App("com.example.web".into());
    let report = control.swipe(swipe((0.5, 0.5), (0.5, 0.1), 300)).await;
    assert_not_sent(&report, &phone);
}

#[tokio::test(start_paused = true)]
async fn after_any_input_a_capture_from_before_is_worth_nothing() {
    for from in [0.5, 0.01, 0.99] {
        let phone = phone();
        let control = start(&phone);
        let seen = Some(control.capture().await.unwrap().id);
        // The swipe goes by the elements and does not even name it.
        let report = control.swipe(swipe((0.5, from), (0.5, 0.4), 300)).await;
        assert_eq!((report.outcome, report.capture), (Outcome::Sent, None));
        at(&phone).covered = None;
        let tap = control.tap(Tap { seen, ..middle() }).await;
        assert_eq!(tap.reason, Some(Reason::MayBeCovered), "{from}");
        assert_eq!(taps(&phone), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_goes_to_the_right_app_only_and_gives_the_keyboard_back() {
    for (k, usage) in [
        (Key::Return, 0x28),
        (Key::Backspace, 0x2A),
        (Key::Tab, 0x2B),
        (Key::Right, 0x4F),
        (Key::Left, 0x50),
        (Key::Down, 0x51),
        (Key::Up, 0x52),
    ] {
        let phone = phone();
        let control = start(&phone);
        let report = control.press_key(key(k)).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(
            at(&phone).events,
            [Event::Key(usage, true), Event::Key(usage, false)]
        );
        assert!(!at(&phone).has_keys);
        at(&phone).front = Front::App("com.example.web".into());
        assert_eq!(control.press_key(key(k)).await.outcome, Outcome::NotSent);
        assert_eq!(at(&phone).events.len(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn interrupted_home_rechecks_lock_even_with_an_unreconciled_heartbeat() {
    let phone = phone();
    telling_as(&phone, Front::App(APP.into()));
    at(&phone).at_arm.push_back(|p| p.front = Front::Locked);
    let result = start(&phone).go(Go::Home, vec![]).await;
    let p = at(&phone);
    assert!(p.events.is_empty(), "{:?}", p.events);
    assert_eq!(result.outcome, Outcome::NotSent);
}

#[tokio::test(start_paused = true)]
async fn monitored_home_uses_the_lock_service_and_stops_if_locked_during_arming() {
    for lock in [false, true] {
        let phone = phone();
        telling(&phone);
        sleep(Duration::from_millis(1)).await;
        {
            let mut p = at(&phone);
            p.heard.as_ref().unwrap().log.reconciled();
            if lock {
                p.at_arm.push_back(|p| p.front = Front::Locked);
            }
        }
        let result = start(&phone).go(Go::Home, vec![]).await;
        let p = at(&phone);
        assert_eq!(p.lock_checks, 2);
        assert_eq!(p.questions, 0);
        if lock {
            assert_eq!(result.outcome, Outcome::NotSent);
            assert!(p.events.is_empty());
        } else {
            assert_eq!(result.front, Some(Front::Home));
            assert_eq!(
                p.events,
                [
                    Event::Button(Button::Home, true),
                    Event::Button(Button::Home, false)
                ]
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn home_and_lock_work_in_any_app_but_never_on_a_locked_phone() {
    for (button, front) in [(Button::Home, Front::Home), (Button::Lock, Front::Locked)] {
        let phone = phone();
        at(&phone).front = Front::App("com.example.web".into());
        // They need neither an app nor a capture.
        at(&phone).readable = false;
        let control = start(&phone);
        let press = KeyPress {
            key: Key::Button(button),
            expect: None,
            seen: None,
        };
        let report = control.press_key(press.clone()).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(report.front, Some(front));
        assert_eq!(report.front_changed, Some(false));
        let sent = [Event::Button(button, true), Event::Button(button, false)];
        assert_eq!(at(&phone).events, sent);
        assert_eq!(at(&phone).armed, button == Button::Home);

        at(&phone).front = Front::Locked;
        let report = control.press_key(press.clone()).await;
        assert_eq!(report.outcome, Outcome::NotSent);
        assert_eq!(at(&phone).events, sent);
    }
}

#[tokio::test(start_paused = true)]
async fn a_button_is_always_let_go_and_may_be_unknown() {
    for (broken_at, how) in [(0, Break::Hang), (0, Break::Refuse), (1, Break::Hang)] {
        let phone = phone();
        at(&phone).broken = Some((broken_at, how));
        let control = start(&phone);
        let volume = key(Key::Button(Button::VolumeUp));
        let report = control.press_key(volume.clone()).await;
        assert_eq!(report.outcome, Outcome::Unknown);
        let up = Event::Button(Button::VolumeUp, false);
        assert_eq!(at(&phone).events.last(), Some(&up));
        let report = control.press_key(volume).await;
        assert_eq!(report.reason, Some(Reason::LookFirst));
    }
    let phone = phone();
    at(&phone).front = Front::App("com.example.web".into());
    let report = start(&phone)
        .press_key(key(Key::Button(Button::VolumeDown)))
        .await;
    assert_not_sent(&report, &phone);
}

// --- Gaps between a check and an input ---

fn twice() -> Tap {
    Tap {
        press: Press::Twice,
        ..middle()
    }
}

#[tokio::test(start_paused = true)]
async fn the_second_tap_stays_back_when_the_screen_changed_and_no_answer_came() {
    for delay in [50, 240, 260, 700, 1750] {
        for change in [20, 100, 200] {
            for to in [Front::App("com.example.web".into()), Front::Locked] {
                let phone = changing(change);
                at(&phone).front_delay = Duration::from_millis(delay);
                at(&phone).front_after_touch = Some(to.clone());
                let control = start(&phone);
                let report = control.tap(twice()).await;
                assert_eq!(taps(&phone), 1, "{delay} {change} {to:?}");
                assert_eq!(report.outcome, Outcome::Unknown);
                let next = control.tap(middle()).await;
                assert_eq!(next.reason, Some(Reason::LookFirst));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_fast_answer_does_not_hide_that_the_screen_changed() {
    // The answer still names the old app, because it was asked right away.
    for (delay, change) in [
        (20, 30),
        (20, 90),
        (50, 10),
        (90, 60),
        (240, 150),
        (240, 230),
    ] {
        let phone = changing(change);
        at(&phone).front_delay = Duration::from_millis(delay);
        let report = start(&phone).tap(twice()).await;
        assert_eq!(taps(&phone), 1, "{delay} {change}");
        assert_eq!(report.outcome, Outcome::Unknown);
        assert_eq!(report.reason, Some(Reason::SecondTapUnsafe));
    }
}

#[tokio::test(start_paused = true)]
async fn a_double_tap_waits_for_a_still_screen_or_does_not_begin() {
    let moving = Scene {
        is_still: false,
        changed: None,
        ..Scene::default()
    };
    // How long the screen moves, and how fast the phone answers.
    for (moves, delay, fingers) in [
        (Some(500), 700, 2),
        (Some(60_000), 700, 0),
        (Some(500), 50, 2),
        (Some(60_000), 50, 0),
        (None, 700, 0),
        (None, 50, 2),
    ] {
        let phone = phone();
        at(&phone).front_delay = Duration::from_millis(delay);
        let control = start(&phone);
        control.front().await.unwrap();
        let stream = at(&phone).stream.clone().unwrap();
        if let Some(ms) = moves {
            stream.send_replace(moving);
            tokio::spawn(async move {
                sleep(Duration::from_millis(ms + 1500)).await;
                stream.send_replace(STILL);
            });
        } else {
            at(&phone).stream = None;
        }
        let report = control.tap(twice()).await;
        assert_eq!(taps(&phone), fingers, "{moves:?} {delay}");
        if fingers == 0 {
            assert_not_sent(&report, &phone);
            assert_eq!(report.reason, Some(Reason::SecondTapUnsafe));
        } else {
            assert_eq!(report.outcome, Outcome::Sent);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn whatever_was_down_is_let_go_on_the_next_connection_before_anything_else() {
    let phone = phone();
    // The connection ends while the finger is down.
    at(&phone).broken = Some((1, Break::Lose));
    let control = start(&phone);
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Unknown);
    assert!(!control.stop().await);
    sleep(Duration::from_secs(30)).await;
    assert_eq!(at(&phone).connected_at.len(), 2);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    assert!(control.stop().await);
    // It may have done something, so someone still has to look.
    let next = control.tap(middle()).await;
    assert_eq!(next.reason, Some(Reason::LookFirst));

    // A key with its modifier.
    let phone = self::phone();
    at(&phone).elements = field();
    at(&phone).broken = Some((2, Break::Lose));
    let control = start(&phone);
    let mut paste = typing("a");
    paste.method = Method::Paste;
    control.type_text(paste).await;
    sleep(Duration::from_secs(30)).await;
    let events = at(&phone).events.clone();
    let count = |down| {
        let keys = events
            .iter()
            .filter(|e| matches!(e, Event::Key(_, d) if *d == down));
        keys.count()
    };
    assert!(count(true) > 0 && count(false) >= count(true), "{events:?}");
}

#[tokio::test(start_paused = true)]
async fn no_input_goes_out_while_a_finger_may_be_down() {
    let phone = phone();
    let control = start(&phone);
    let task = tokio::spawn({
        let control = control.clone();
        let long = Tap {
            press: Press::Long(Duration::from_secs(5)),
            ..middle()
        };
        async move { control.tap(long).await }
    });
    wait_while!(downs(&phone) == 0, Duration::from_millis(10));
    at(&phone).deaf = true;
    assert_eq!(task.await.unwrap().outcome, Outcome::Unknown);
    control.capture().await.unwrap();
    let next = control.tap(middle()).await;
    assert_eq!(
        (next.outcome, next.reason),
        (Outcome::NotSent, Some(Reason::StillDown))
    );
    assert_eq!(at(&phone).events, [Event::Down]);
    // Once the phone listens again, the finger goes up without being asked.
    at(&phone).deaf = false;
    sleep(Duration::from_secs(90)).await;
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    assert!(control.stop().await);
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
}

#[tokio::test(start_paused = true)]
async fn a_capture_is_good_for_one_request() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let once = || Tap {
        seen,
        ..waiting(Wait::Checked)
    };
    // A refused one does not use it up.
    at(&phone).front = Front::Home;
    assert_eq!(control.tap(once()).await.outcome, Outcome::NotSent);
    at(&phone).front = Front::App(APP.into());
    assert_eq!(control.tap(once()).await.outcome, Outcome::Sent);
    let again = control.tap(once()).await;
    assert_eq!(
        (again.outcome, again.reason),
        (Outcome::NotSent, Some(Reason::MayBeCovered))
    );
    assert_eq!(taps(&phone), 1);
    // A batch is one request.
    let batch = many_points(&phone, &control, 6).await;
    let report = control.batch(batch.clone()).await;
    assert_eq!((report.done.len(), report.stopped), (6, None));
    let again = control.batch(batch).await.stopped.unwrap().report;
    assert_eq!(again.reason, Some(Reason::MayBeCovered));
    assert_eq!(taps(&phone), 7);
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_nobody_read_leaves_the_input_unknown() {
    for how in 0..3 {
        let phone = phone();
        let control = start(&phone);
        look(&control).await;
        let points = many_points(&phone, &control, 2).await;
        if how != 1 {
            at(&phone).covered = Some(false);
        }
        {
            let ask = async {
                match how {
                    0 => drop(control.tap(middle()).await),
                    1 => drop(control.batch(points).await),
                    _ => drop(control.front().await),
                }
            };
            let mut ask = std::pin::pin!(ask);
            // Start it, and never look at it again.
            tokio::select! {
                biased;
                () = &mut ask => {}
                () = std::future::ready(()) => {}
            }
            sleep(Duration::from_secs(20)).await;
        }
        let sent = taps(&phone);
        at(&phone).covered = Some(false);
        let next = control.tap(middle()).await;
        if how == 2 {
            // Nothing went out.
            assert_eq!(next.outcome, Outcome::Sent);
            continue;
        }
        assert!(sent > 0);
        assert_eq!(next.reason, Some(Reason::LookFirst), "{how}");
        look(&control).await;
        assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
    }
}

#[tokio::test(start_paused = true)]
async fn elements_with_a_wrong_parent_are_refused() {
    for parent in [1, 2, 99] {
        let phone = phone();
        at(&phone).elements[1].parent = Some(parent);
        let control = start(&phone);
        let report = control.tap(named("열기")).await;
        assert_not_sent(&report, &phone);
        assert!(matches!(report.reason, Some(Reason::NoScreen(_))));
        assert!(control.look(None, Duration::from_secs(5)).await.is_err());
        // The worker is still there.
        at(&phone).elements[1].parent = Some(0);
        assert!(matches!(look(&control).await, Look::Ready { .. }));
    }
}

// --- Moving between apps ---

const WEB: &str = "com.example.web";

fn app(id: &str) -> Option<Front> {
    Some(Front::App(id.into()))
}

#[tokio::test(start_paused = true)]
async fn home_and_back_work_from_any_app_without_a_look() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    // Nobody has seen another app yet.
    let report = control.go(Go::Back, vec![]).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::NoEarlierApp));

    let report = control.go(Go::Home, vec![]).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(report.front, Some(Front::Home));
    let report = control.go(Go::Back, vec![]).await;
    assert_eq!((report.outcome, report.front), (Outcome::Sent, app(APP)));

    assert_eq!(control.open(launch(WEB)).await.front, app(WEB));
    for id in [APP, WEB, APP] {
        let report = control.go(Go::Back, vec![]).await;
        assert_eq!((report.reason, report.front), (None, app(id)));
        assert_eq!(report.front_changed, Some(true));
    }
    assert_eq!(taps(&phone), 0);
}

#[tokio::test(start_paused = true)]
async fn the_app_switcher_opens_and_home_leaves_it_too() {
    for (change, told) in [(None, Change::Same), (Some(200), Change::Changed)] {
        let phone = phone();
        let control = start(&phone);
        let stream = at(&phone).stream.clone().unwrap();
        if let Some(ms) = change {
            let phone = phone.clone();
            tokio::spawn(async move {
                wait_while!(!at(&phone).switcher);
                sleep(Duration::from_millis(ms)).await;
                stream.send_replace(Scene {
                    is_still: false,
                    changed: Some(Instant::now()),
                    ..Scene::default()
                });
            });
        }
        let report = control.go(Go::Recents, vec![]).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!((report.change, report.front), (told, app(APP)));
        assert!(at(&phone).switcher);
        let report = control.go(Go::Home, vec![]).await;
        assert_eq!((report.reason, report.front), (None, Some(Front::Home)));
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_leaves_a_locked_phone() {
    for go in [Go::Home, Go::Back, Go::Recents] {
        let phone = phone();
        let control = start(&phone);
        control.open(launch(WEB)).await;
        control.open(launch(APP)).await;
        at(&phone).front = Front::Locked;
        at(&phone).launched.clear();
        assert_not_sent(&control.go(go, vec![]).await, &phone);
        assert!(at(&phone).launched.is_empty());
        let report = control.batch(steps([Step::Go(go)])).await;
        assert_eq!(stop(&report).1, Outcome::NotSent);
        assert_eq!(at(&phone).events, []);
    }
}

#[tokio::test(start_paused = true)]
async fn after_an_unknown_input_one_can_still_leave_but_not_touch() {
    let phone = phone();
    at(&phone).broken = Some((1, Break::Refuse));
    let control = start(&phone);
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Unknown);
    assert_eq!(control.go(Go::Home, vec![]).await.outcome, Outcome::Sent);
    assert_eq!(control.open(launch(WEB)).await.outcome, Outcome::Sent);
    // An app that is quit first may lose something.
    let fresh = Launch {
        fresh: true,
        ..launch(WEB)
    };
    let report = control.open(fresh).await;
    assert_eq!(report.reason, Some(Reason::LookFirst));
    let volume = control.press_key(key(Key::Button(Button::VolumeUp))).await;
    assert_eq!(volume.reason, Some(Reason::LookFirst));
    assert_eq!(control.tap(middle()).await.reason, Some(Reason::LookFirst));
    // A batch says at once which step cannot work.
    let batch = steps([Step::Go(Go::Home), Step::Open(launch(APP)), point()]);
    let report = control.batch(batch).await;
    assert_eq!(stop_at(&report), (2, Outcome::NotSent, Reason::LookFirst));
    assert_eq!(taps(&phone), 1);
}

/// Like [`stop`], for a batch that was refused before its first step.
fn stop_at(report: &BatchReport) -> (usize, Outcome, Reason) {
    let stopped = report.stopped.clone().unwrap();
    assert!(report.done.is_empty());
    let report = stopped.report;
    (stopped.step, report.outcome, report.reason.unwrap())
}

#[tokio::test(start_paused = true)]
async fn one_batch_goes_through_several_apps() {
    let phone = phone();
    at(&phone).covered = None;
    let control = start(&phone);
    let batch = Batch {
        expect: None,
        seen: Some(control.capture().await.unwrap().id),
        ..steps([
            Step::Open(launch(APP)),
            point(),
            Step::Go(Go::Home),
            Step::Open(launch(WEB)),
            point(),
            Step::Go(Go::Back),
            point(),
        ])
    };
    let report = control.batch(batch).await;
    assert_eq!((report.done.len(), report.stopped), (7, None));
    let fronts: Vec<_> = report.done.iter().map(|r| r.front.clone()).collect();
    let home = Some(Front::Home);
    let web = || app(WEB);
    let notes = || app(APP);
    assert_eq!(
        fronts,
        [notes(), notes(), home, web(), web(), notes(), notes()]
    );
    assert_eq!(taps(&phone), 3);
    // After the app switcher, nobody knows what a touch would hit.
    let seen = Some(control.capture().await.unwrap().id);
    let batch = Batch {
        seen,
        ..steps([Step::Go(Go::Recents), point()])
    };
    let refused = (1, Outcome::NotSent, Reason::AppSwitcher);
    assert_eq!(stop_at(&control.batch(batch).await), refused);
}

#[tokio::test(start_paused = true)]
async fn only_leaving_the_app_switcher_can_follow_it_in_a_batch() {
    let phone = phone();
    at(&phone).covered = None;
    let control = start(&phone);
    // The app from before still counts as in front, so this would pass.
    let front = Step::Check(Condition::Front(here().unwrap()));
    let batch = steps([Step::Go(Go::Recents), front, point()]);
    let refused = (1, Outcome::NotSent, Reason::AppSwitcher);
    assert_eq!(stop_at(&control.batch(batch).await), refused);
    assert_eq!(at(&phone).events, []);
    // The capture from before the app switcher does not count after it.
    let batch = Batch {
        seen: Some(control.capture().await.unwrap().id),
        ..steps([Step::Go(Go::Recents), Step::Open(launch(APP)), point()])
    };
    let report = control.batch(batch).await;
    assert_eq!(stop(&report), (2, Outcome::NotSent, Reason::MayBeCovered));
    assert_eq!(taps(&phone), 0);
}

#[tokio::test(start_paused = true)]
async fn the_app_switcher_is_not_shown_when_there_are_apps_to_keep_out_of() {
    for readable in [true, false] {
        let phone = phone();
        at(&phone).readable = readable;
        let control = start(&phone);
        let shown = |list: Vec<Step>, keep_out: Vec<String>| Batch {
            keep_out,
            show: true,
            ..steps(list)
        };
        let bank = || vec!["com.example.bank".to_owned()];
        let recents = || vec![Step::Go(Go::Recents)];
        let report = control.batch(shown(recents(), bank())).await;
        assert_eq!((report.done.len(), &report.stopped), (1, &None));
        assert!(report.screen.is_none() && report.capture.is_none());
        // It may still be open in the next request.
        let report = control.batch(shown(vec![Step::Capture], bank())).await;
        assert_eq!(stop(&report), (0, Outcome::NotSent, Reason::AppSwitcher));
        assert!(report.screen.is_none() && report.capture.is_none());
        // Also in one that does not name those apps, until it is closed.
        assert_eq!(control.capture().await.unwrap_err(), Reason::AppSwitcher);
        assert_eq!(
            control.look(None, Duration::ZERO).await.unwrap_err(),
            Reason::AppSwitcher
        );
        let report = control.batch(shown(vec![Step::Capture], vec![])).await;
        assert_eq!(stop(&report).2, Reason::AppSwitcher);
        control.go(Go::Home, vec![]).await;
        assert!(control.capture().await.is_ok());
        control.open(launch(APP)).await;
        // Without such apps it is shown, and after leaving it everything is.
        let report = control.batch(shown(recents(), vec![])).await;
        assert!(report.screen.is_some() || report.capture.is_some());
        // The app under it was in front all along, so only a change on screen shows
        // that it is closed.
        control.open(launch(APP)).await;
        let report = control.batch(shown(vec![Step::Capture], bank())).await;
        assert_eq!(stop(&report).2, Reason::AppSwitcher);
        at(&phone).on_launch = Some(|p| flash(p, Duration::from_millis(200)));
        control.open(launch(APP)).await;
        let report = control.batch(shown(vec![Step::Capture], bank())).await;
        assert_eq!(report.stopped, None);
        assert!(report.screen.is_some() || report.capture.is_some());
    }
}

#[tokio::test(start_paused = true)]
async fn a_gate_hears_which_app_going_back_opens() {
    let phone = phone();
    let control = start(&phone);
    control.open(launch(WEB)).await;
    control.open(launch(APP)).await;
    let clerk = Arc::new(Clerk {
        refuses: Some(1),
        ..Clerk::default()
    });
    let batch = Batch {
        gate: Some(clerk.clone()),
        ..steps([point(), Step::Go(Go::Back)])
    };
    at(&phone).launched.clear();
    let report = control.batch(batch).await;
    assert_eq!(stop(&report).0, 1);
    assert!(at(&phone).launched.is_empty());
    let web = Some(Expect::App(WEB.into()));
    assert_eq!(*clerk.asked.lock().unwrap(), [here(), here()]);
    assert_eq!(*clerk.opens.lock().unwrap(), [None, web]);
}

#[tokio::test(start_paused = true)]
async fn an_app_to_keep_out_of_can_be_left_but_not_entered() {
    let bank = "com.example.bank";
    let keep_out = |list: Vec<Step>| Batch {
        expect: None,
        keep_out: vec!["com.example.Bank".into()],
        ..steps(list)
    };
    let kept_out = Reason::KeptOut(Front::App(bank.into()));
    for leave in [Step::Go(Go::Home), Step::Open(launch(WEB))] {
        // First, and after the app came to the front by itself.
        for first in [true, false] {
            let phone = phone();
            let control = start(&phone);
            let list = if first {
                at(&phone).front = Front::App(bank.into());
                vec![leave.clone()]
            } else {
                at(&phone).front_after_touch = Some(Front::App(bank.into()));
                vec![Step::Open(launch(APP)), point(), leave.clone()]
            };
            let count = list.len();
            let report = control.batch(keep_out(list)).await;
            assert_eq!((report.done.len(), report.stopped), (count, None));
        }
    }
    // Neither a touch in it nor going back to it.
    let phone = phone();
    let control = start(&phone);
    control.open(launch(bank)).await;
    let mut inside = keep_out(vec![point()]);
    inside.expect = Some(Expect::App(bank.into()));
    assert_eq!(stop(&control.batch(inside).await).2, kept_out);
    control.open(launch(APP)).await;
    at(&phone).launched.clear();
    let report = control.batch(keep_out(vec![Step::Go(Go::Back)])).await;
    assert_eq!(stop(&report), (0, Outcome::NotSent, kept_out.clone()));
    let report = control.go(Go::Back, vec!["com.example.Bank".into()]).await;
    assert_eq!(
        (report.outcome, report.reason),
        (Outcome::NotSent, Some(kept_out))
    );
    assert!(at(&phone).launched.is_empty());
}

/// The stream misses small changes, so it never replaces the questions about the app.
#[tokio::test(start_paused = true)]
async fn what_the_stream_does_not_notice_still_meets_every_check() {
    let bank = "com.example.bank";
    let to_bank: Then = |p| p.front = Front::App("com.example.bank".into());
    let kept_out = Reason::KeptOut(Front::App(bank.into()));
    let still = || {
        let phone = phone();
        at(&phone).readable = false;
        at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
        phone
    };
    let batch = |seen, list| Batch {
        seen,
        keep_out: vec![bank.into()],
        ..steps(list)
    };
    // While the picture is taken, in the batch and at its end.
    for list in [vec![Step::Capture], vec![Step::Go(Go::Home)]] {
        let phone = still();
        at(&phone).before_picture = Some(to_bank);
        let report = start(&phone).batch(batch(None, list)).await;
        if let Some(stopped) = report.stopped {
            assert_eq!(stopped.report.reason, Some(kept_out.clone()));
        }
        assert!(report.capture.is_none() && report.done.iter().all(|r| r.capture.is_none()));
    }
    // Between the picture and the tap, and right after the first tap.
    let phone = still();
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    to_bank(&mut at(&phone));
    let report = control.batch(batch(seen, vec![point(); 2])).await;
    assert_eq!(stop(&report), (0, Outcome::NotSent, kept_out));
    assert_eq!(taps(&phone), 0);
    let phone = still();
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    at(&phone).after_touches = Some((1, to_bank));
    let report = control.batch(batch(seen, vec![point(); 9])).await;
    assert!(report.stopped.is_some() && report.capture.is_none());
    assert!(taps(&phone) <= 1 + Limits::default().quick_taps);
}

fn key_downs(phone: &Shared) -> Vec<Instant> {
    let p = at(phone);
    let downs = p.events.iter().zip(&p.times);
    let downs = downs.filter(|(e, _)| matches!(e, Event::Key(_, true)));
    downs.map(|(_, at)| *at).collect()
}

/// Typing that has been under way for a second.
async fn typing_away(phone: &Shared) -> tokio::task::JoinHandle<Report> {
    at(phone).elements = field();
    let control = start(phone);
    let request = typing(&"가나다라마바사아자차카타파하".repeat(6));
    let typing = tokio::spawn(async move { control.type_text(request).await });
    wait_while!(key_downs(phone).len() < 20);
    typing
}

#[tokio::test(start_paused = true)]
async fn slow_answers_do_not_slow_down_the_keys() {
    let mut times = Vec::new();
    for delay in [0, 100, 300] {
        let phone = phone();
        at(&phone).elements = field();
        at(&phone).front_delay = Duration::from_millis(delay);
        let text = "오늘은 날씨가 맑고 바람이 조금 붑니다 점심에는 따뜻한 국수를 먹습니다";
        let report = start(&phone).type_text(typing(text)).await;
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        let downs = key_downs(&phone);
        times.push(*downs.last().unwrap() - downs[0]);
    }
    assert!(times.iter().all(|t| *t == times[0]), "{times:?}");
}

#[tokio::test(start_paused = true)]
async fn few_keys_go_out_while_the_phone_does_not_say_what_is_in_front() {
    // Another app comes right after the first key, and the answers take this long.
    for delay in [3600, 9, 4, 2, 0] {
        let phone = phone();
        at(&phone).elements = field();
        let control = start(&phone);
        let request = typing(&"가나다라마바사아자차카타파하".repeat(12));
        let typing = tokio::spawn(async move { control.type_text(request).await });
        wait_while!(key_downs(&phone).is_empty());
        at(&phone).front = Front::Home;
        at(&phone).front_delay = Duration::from_secs(delay);
        let report = typing.await.unwrap();
        let count = key_downs(&phone).len();
        assert!(count <= Limits::default().unproven_keys, "{delay}: {count}");
        assert_eq!(report.outcome, Outcome::Unknown);
        assert!(report.letters_follow);
        if delay > 10 {
            assert_eq!(report.reason, Some(Reason::TooSlow));
        } else {
            assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
        }
        assert!(held_keys(&phone).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn typing_waits_for_slow_answers_without_holding_a_key() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).front_delay = Duration::from_millis(2500);
    let report = start(&phone)
        .type_text(typing(&"가나다라".repeat(20)))
        .await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    let p = at(&phone);
    let mut since: Option<Instant> = None;
    for (event, time) in p.events.iter().zip(&p.times) {
        if let Some(since) = since {
            assert!(*time - since <= Duration::from_millis(100));
        }
        since = matches!(event, Event::Key(_, true)).then_some(*time);
    }
}

#[tokio::test(start_paused = true)]
async fn taking_the_phone_back_soon_ends_a_long_text() {
    for length in [400, 1500] {
        let phone = phone();
        at(&phone).elements = field();
        at(&phone).readable = false;
        let control = start(&phone);
        let text = Type {
            seen: Some(control.capture().await.unwrap().id),
            field: Field::Vouched(Layout::English),
            ..typing(&"abcd".repeat(length / 4))
        };
        let typing = tokio::spawn({
            let control = control.clone();
            async move { control.type_text_and(text, Wait::Checked).await }
        });
        wait_while!(key_downs(&phone).is_empty());
        sleep(Duration::from_millis(300)).await;
        let began = Instant::now();
        let handed = control.hand_over("taken_over").await;
        assert!(began.elapsed() <= Duration::from_millis(400), "{length}");
        assert!(handed.at_rest, "{handed:?}");
        let last = *key_downs(&phone).last().unwrap();
        assert!(last <= began + Duration::from_millis(60));
        let report = typing.await.unwrap();
        assert_eq!(report.outcome, Outcome::Unknown);
        assert!(report.letters_follow);
        assert!(!at(&phone).armed);
    }
}

#[tokio::test(start_paused = true)]
async fn the_keyboard_goes_at_once_when_typing_without_a_picture_fails() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let text = Type {
        seen: Some(control.capture().await.unwrap().id),
        field: Field::Vouched(Layout::Korean),
        ..typing("가나다라마바사")
    };
    at(&phone).front_after_keys = Some(Front::Home);
    let report = control.type_text_and(text, Wait::Checked).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(!at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn nothing_stays_open_after_a_text_in_a_batch_that_failed() {
    // A step before it had the phone ready.
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    let batch = seen_steps(Some(seen), [enter("가", Field::Focused)]);
    assert_eq!(control.batch(batch).await.stopped, None);
    assert!(at(&phone).armed);
    at(&phone).front_after_keys = Some(Front::Home);
    let seen = control.capture().await.unwrap().id;
    let batch = seen_steps(Some(seen), [enter("나", Field::Focused)]);
    let report = control.batch(batch).await;
    assert_ne!(report.stopped.unwrap().report.outcome, Outcome::Sent);
    assert!(!at(&phone).armed && !at(&phone).has_keys);

    // Refused before its first key.
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    let batch = seen_steps(Some(seen), [enter("가", Field::Focused)]);
    assert_eq!(control.batch(batch).await.stopped, None);
    at(&phone).page = None;
    let seen = control.capture().await.unwrap().id;
    let batch = seen_steps(Some(seen), [enter("나", Field::Focused)]);
    let report = control.batch(batch).await;
    assert_eq!(report.stopped.unwrap().report.outcome, Outcome::NotSent);
    assert!(!at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn nothing_stays_open_after_a_key_that_failed() {
    for wait in [Wait::Checked, Wait::Settled] {
        let phone = phone();
        let control = start(&phone);
        at(&phone).broken = Some((0, Break::Refuse));
        let report = control.press_key_and(key(Key::Down), wait).await;
        assert_ne!(report.outcome, Outcome::Sent);
        assert_eq!(at(&phone).times_armed, 1);
        assert!(!at(&phone).armed && !at(&phone).has_keys, "{wait:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn everything_is_closed_when_the_keyboard_does_not_go_away_alone() {
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    at(&phone).keeps_keys = true;
    let batch = seen_steps(Some(seen), [enter("가", Field::Focused)]);
    assert_eq!(control.batch(batch).await.stopped, None);
    assert_eq!(written(&phone), "가");
    assert!(at(&phone).unplugged > 0);
    assert!(!at(&phone).armed && !at(&phone).has_keys);
}

/// The one on the screen comes back then, and is in what is read next.
#[tokio::test(start_paused = true)]
async fn the_keyboard_goes_when_the_screen_is_read_after_typing() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let text = Type {
        seen: Some(control.capture().await.unwrap().id),
        field: Field::Vouched(Layout::Korean),
        ..typing("가나다")
    };
    let report = control.type_text_and(text, Wait::Drawn).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert!(report.capture.is_none() && !at(&phone).has_keys);
}

#[tokio::test(start_paused = true)]
async fn typing_stops_when_another_app_comes_and_ends_unknown() {
    for front in [Front::Home, Front::Locked] {
        for delay in [50, 1000] {
            let phone = phone();
            let typing = typing_away(&phone).await;
            at(&phone).front_delay = Duration::from_millis(delay);
            at(&phone).front = front.clone();
            let gone = Instant::now();
            let report = typing.await.unwrap();
            let last = *key_downs(&phone).last().unwrap() - gone;
            assert!(last <= Duration::from_millis(700 + delay), "{last:?}");
            assert!(held_keys(&phone).is_empty());
            assert_eq!(report.outcome, Outcome::Unknown);
            assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn text_that_may_have_gone_to_another_app_is_unknown() {
    let phone = phone();
    // It answers so slowly that the last keys go out unseen.
    let typing = typing_away(&phone).await;
    at(&phone).front_delay = Duration::from_secs(1);
    let count = key_downs(&phone).len();
    while !typing.is_finished() {
        sleep(Duration::from_millis(5)).await;
        let mut p = at(&phone);
        // Right after the last key.
        if p.events.len() > count && !p.has_keys {
            p.front = Front::Home;
        }
    }
    let report = typing.await.unwrap();
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
}

#[tokio::test(start_paused = true)]
async fn the_keyboard_stays_for_the_next_text_and_its_end_drops_old_pictures() {
    let phone = phone();
    at(&phone).readable = false;
    let control = start(&phone);
    let text = |seen| Type {
        seen: Some(seen),
        field: Field::Vouched(Layout::Korean),
        ..typing("가")
    };
    for _ in 0..2 {
        let seen = control.capture().await.unwrap().id;
        let report = control.type_text_and(text(seen), Wait::Checked).await;
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        assert!(report.capture.is_none());
        assert!(at(&phone).released_after.is_empty());
    }
    // Something on screen moves when the keyboard goes.
    let seen = control.capture().await.unwrap().id;
    sleep(Duration::from_secs(60)).await;
    assert_eq!(at(&phone).released_after.len(), 1);
    let late = control.type_text_and(text(seen), Wait::Checked).await;
    assert_eq!(late.outcome, Outcome::NotSent);
    assert_eq!(late.reason, Some(Reason::MayBeCovered));
    // Without a keyboard, nothing moves.
    let seen = control.capture().await.unwrap().id;
    let tap = Tap {
        seen: Some(seen),
        wait: Wait::Sent,
        ..middle()
    };
    assert_eq!(control.tap(tap).await.outcome, Outcome::Sent);
    let seen = control.capture().await.unwrap().id;
    sleep(Duration::from_secs(50)).await;
    let tap = Tap {
        seen: Some(seen),
        ..middle()
    };
    assert_eq!(control.tap(tap).await.outcome, Outcome::Sent);
}

#[tokio::test(start_paused = true)]
async fn the_keyboard_goes_only_after_the_phone_has_written_everything() {
    let phone = phone();
    at(&phone).elements = field();
    let watcher = phone.clone();
    let released = tokio::spawn(async move {
        wait_while!(at(&watcher).released_after.is_empty());
        Instant::now()
    });
    let report = start(&phone)
        .type_text(typing(&"가나다라".repeat(10)))
        .await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    let downs = key_downs(&phone);
    let limits = Limits::default();
    let needed = limits.key_lag * u32::try_from(downs.len()).unwrap() + limits.key_rest;
    let took = released.await.unwrap() - downs[0];
    assert!(took >= needed, "{took:?} of {needed:?}");
}

#[tokio::test(start_paused = true)]
async fn letters_do_not_go_to_the_emoji_keyboard() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).emoji_keyboard = true;
    let control = start(&phone);
    let report = control.type_text(typing("가")).await;
    assert_eq!(report.outcome, Outcome::NotSent);
    assert_eq!(report.reason, Some(Reason::KeyboardUnknown));
    assert!(key_downs(&phone).is_empty());
    assert!(!at(&phone).armed);
}

// --- Fewer questions and shorter waits --------------------------------------

/// A phone that does not let anyone read its screen, like a real one.
fn unreadable() -> Shared {
    let phone = phone();
    at(&phone).readable = false;
    phone
}

async fn two_taps(control: &Control) -> BatchReport {
    let batch = Batch {
        seen: Some(control.capture().await.unwrap().id),
        keep_out: vec!["com.example.bank".into()],
        ..steps([point(), point()])
    };
    control.batch(batch).await
}

#[tokio::test(start_paused = true)]
async fn the_end_of_a_batch_is_checked_once_before_its_picture_and_once_after() {
    let phone = unreadable();
    at(&phone).change_delay = Some(Duration::from_millis(150));
    // Too slow to ask between the taps.
    at(&phone).front_delay = Duration::from_millis(900);
    let control = start(&phone);
    // Now the app was in front a moment ago.
    two_taps(&control).await;
    let questions = at(&phone).questions;
    let captures = at(&phone).captures;
    let report = two_taps(&control).await;
    assert!(
        report.stopped.is_none() && report.capture.is_some(),
        "{report:?}"
    );
    assert_eq!(
        at(&phone).captures - captures,
        2,
        "one of them to look at first"
    );
    // Before the taps, after them, and after the picture.
    assert_eq!(at(&phone).questions - questions, 3);
}

#[tokio::test(start_paused = true)]
async fn what_was_in_front_before_a_picture_does_not_allow_it() {
    let bank = || Front::App("com.example.bank".into());
    let phone = unreadable();
    let control = start(&phone);
    let batch = Batch {
        seen: Some(control.capture().await.unwrap().id),
        keep_out: vec!["com.example.bank".into()],
        ..steps([point(), point()])
    };
    // It comes while the picture is taken, and the stream misses that.
    at(&phone).before_picture = Some(|p| p.front = Front::App("com.example.bank".into()));
    let report = control.batch(batch).await;
    assert!(report.capture.is_none() && report.done.iter().all(|r| r.capture.is_none()));
    assert_eq!(at(&phone).captures, 2, "it was taken, but not given out");
    assert_eq!(at(&phone).front, bank());
}

/// Taps or holds, and gives how many pictures that took, when the last one was
/// asked for and when the answer came, in milliseconds after the finger lifted.
async fn result_of(press: Press, moves: &[(Event, u64, u64)], picture: u64) -> [u64; 3] {
    let phone = unreadable();
    at(&phone).front_delay = Duration::from_millis(5);
    at(&phone).picture_delay = Duration::from_millis(picture);
    at(&phone).moves = moves.to_vec();
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let tap = Tap {
        seen,
        press,
        ..middle()
    };
    let report = control.tap(tap).await;
    assert!(report.capture.is_some(), "{report:?}");
    let answered = Instant::now();
    let p = at(&phone);
    let lifted = p.events.iter().rposition(|e| *e == Event::Up).unwrap();
    let after = |at: Instant| (at - p.times[lifted]).as_millis() as u64;
    let last = after(*p.pictured.last().unwrap()) - picture;
    [p.captures as u64 - 1, last, after(answered)]
}

#[tokio::test(start_paused = true)]
async fn the_picture_is_asked_for_once_the_screen_changed_and_stays_still() {
    let [pictures, asked, answered] = result_of(Press::Once, &[(Event::Up, 150, 300)], 1600).await;
    assert!(
        pictures == 1 && (600..700).contains(&asked) && answered < 2400,
        "{asked} {answered}"
    );
    // A button that changes nothing.
    let [pictures, asked, _] = result_of(Press::Once, &[], 1600).await;
    assert!(pictures == 1 && (1000..1100).contains(&asked), "{asked}");
    // What lit up under the finger is not the result.
    let hold = Press::Long(Duration::from_secs(1));
    let [pictures, asked, _] = result_of(hold, &[(Event::Down, 120, 220)], 1600).await;
    assert!(pictures == 1 && (1000..1100).contains(&asked), "{asked}");
}

/// The same without a picture, for whoever reads the screen next. Gives how often it was
/// read, and when the last reading ended.
async fn text_of_result(moves: &[(Event, u64, u64)], reading: u64) -> [u64; 2] {
    let phone = unreadable();
    at(&phone).moves = moves.to_vec();
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let tap = Tap {
        seen,
        wait: Wait::Drawn,
        ..middle()
    };
    let report = control.tap(tap).await;
    assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
    assert!(report.capture.is_none());
    assert_eq!(at(&phone).captures, 1);
    let before_result = at(&phone).trees_read;
    assert_eq!(before_result, 1, "the point's cover check");
    at(&phone).read_delay = Duration::from_millis(reading);
    let how = Read {
        is_result: true,
        ..Read::default()
    };
    control.read_tree(how).await.unwrap();
    let p = at(&phone);
    let lifted = p.events.iter().rposition(|e| *e == Event::Up).unwrap();
    let ended = (Instant::now() - p.times[lifted]).as_millis() as u64;
    [(p.trees_read - before_result) as u64, ended]
}

#[tokio::test(start_paused = true)]
async fn the_result_is_read_once_the_screen_changed_and_stays_still() {
    let [readings, ended] = text_of_result(&[(Event::Up, 150, 300)], 100).await;
    assert!(readings == 1 && (700..1200).contains(&ended), "{ended}");
    let [readings, ended] = text_of_result(&[], 100).await;
    assert!(readings == 1 && (1100..1300).contains(&ended), "{ended}");
    for reading in [50, 400, 1600] {
        for from in (300..=950).step_by(50) {
            let moves = [(Event::Up, 120, 220), (Event::Up, from, from + 200)];
            let [readings, ended] = text_of_result(&moves, reading).await;
            let case = format!("{from} {reading}: {readings} until {ended}");
            assert!(readings <= 2 && ended >= from + reading, "{case}");
        }
    }
    // While it is read.
    let moves = [(Event::Up, 120, 220), (Event::Up, 900, 1000)];
    assert_eq!(text_of_result(&moves, 1600).await[0], 2);
}

#[tokio::test(start_paused = true)]
async fn a_result_that_comes_after_another_change_is_in_the_picture() {
    let hold = Press::Long(Duration::from_secs(1));
    let mut again = 0;
    for picture in [0, 50, 400, 1600] {
        for from in (300..=950).step_by(50) {
            for (press, on, first) in [
                // The button lights up, or something else moves, before the result.
                (Press::Once, Event::Up, 120),
                // It lights up while the finger is on it.
                (hold, Event::Down, 120),
                (hold, Event::Down, 900),
            ] {
                let moves = [(on, first, first + 100), (Event::Up, from, from + 200)];
                let [pictures, asked, _] = result_of(press, &moves, picture).await;
                let case = format!("{press:?} {first} {from} {picture}: {pictures} at {asked}");
                assert!(pictures <= 2, "{case}");
                // At the longest wait, it is asked for whatever the screen does.
                assert!(asked >= from + 200 || asked >= 1000, "{case}");
                again += usize::from(pictures == 2);
            }
        }
    }
    assert!(again > 0);
}

#[tokio::test(start_paused = true)]
async fn a_late_change_does_not_hide_that_the_result_came_before_it() {
    for late in [1100, 1300, 1500, 1900] {
        let moves = [
            (Event::Up, 120, 220),
            (Event::Up, 700, 800),
            (Event::Up, late, late + 100),
        ];
        let [pictures, asked, _] = result_of(Press::Once, &moves, 1600).await;
        assert!(
            pictures == 2 && asked > 800,
            "{late}: {pictures} at {asked}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_old_picture_is_not_given_out_when_the_new_one_fails() {
    let phone = unreadable();
    // Keep the motion and the failed picture timed from the tap.
    at(&phone).read_delay = Duration::ZERO;
    at(&phone).front_delay = Duration::from_millis(5);
    at(&phone).moves = vec![(Event::Up, 120, 220), (Event::Up, 700, 900)];
    let control = start(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let later = phone.clone();
    tokio::spawn(async move {
        sleep(Duration::from_millis(750)).await;
        at(&later).image = b"broken".to_vec();
    });
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_eq!(report.outcome, Outcome::Sent);
    assert_eq!((at(&phone).captures, report.capture.is_none()), (3, true));
}

#[tokio::test(start_paused = true)]
async fn opening_an_app_uses_an_answer_from_right_before() {
    let ask = async |control: &Control| control.front().await.unwrap();
    // What happens between the question and the request, and how often opening asks.
    let count = async |between: &str| {
        let phone = unreadable();
        let control = start(&phone);
        let seen = Some(control.capture().await.unwrap().id);
        ask(&control).await;
        match between {
            "nothing" => {}
            "a while" => sleep(Duration::from_millis(1600)).await,
            "an input" => {
                control.tap(Tap { seen, ..middle() }).await;
            }
            "home" => {
                control.go(Go::Home, Vec::new()).await;
            }
            "another app" => {
                control.open(launch("com.example.other")).await;
            }
            "the owner" => {
                control.hand_over("test").await;
                control.hand_back();
            }
            other => panic!("{other}"),
        }
        let before = at(&phone).questions;
        let report = control.open(launch(APP)).await;
        assert_eq!(report.outcome, Outcome::Sent);
        at(&phone).questions - before
    };
    assert_eq!(count("nothing").await, 1, "only whether it opened");
    for between in ["a while", "an input", "home", "another app", "the owner"] {
        assert_eq!(count(between).await, 2, "{between}");
    }
    // A phone that locks changes its screen.
    let phone = unreadable();
    let control = start(&phone);
    control.capture().await.unwrap();
    ask(&control).await;
    at(&phone).front = Front::Locked;
    at(&phone).stream.as_ref().unwrap().send_replace(Scene {
        is_still: true,
        changed: Some(Instant::now()),
        ..Scene::default()
    });
    let report = control.open(launch(APP)).await;
    assert_eq!(report.outcome, Outcome::NotSent);
    assert!(at(&phone).launched.is_empty());
    // The lock screen is no answer to use again.
    let phone = unreadable();
    let control = start(&phone);
    at(&phone).front = Front::Locked;
    ask(&control).await;
    let report = control.open(launch(APP)).await;
    assert_eq!(report.outcome, Outcome::NotSent);
    assert!(at(&phone).launched.is_empty());
}

fn keep_out(app: &str) -> Read {
    Read {
        keep_out: vec![app.into()],
        ..Read::default()
    }
}

// Warm daemon. A completed AX dump takes 150 ms and the lightweight
// monitor/lock exchange takes 50 ms. The old silent stop cost another second.
async fn monitored_phone(video: bool) -> (Shared, Control, Read) {
    let phone = watched();
    {
        let mut p = at(&phone);
        p.front_delay = Duration::from_secs(1);
        p.read_delay = Duration::from_millis(150);
        if video {
            p.video_since = Some(Instant::now());
        } else {
            p.stream = None;
        }
    }
    telling(&phone);
    sleep(Duration::from_millis(1)).await;
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    let control = start(&phone);
    // Establish the process and lock baseline before the measured calls.
    control.read_tree(Read::default()).await.unwrap();
    {
        let mut p = at(&phone);
        assert_eq!(p.questions, 1);
        p.questions = 0;
        p.trees_read = 0;
        p.tree_requests = 0;
        p.monitor_checks = 0;
    }
    let how = Read {
        quick: true,
        ..keep_out(BANK)
    };
    (phone, control, how)
}

#[path = "control/reader.rs"]
mod reader;

#[path = "control/calculator.rs"]
mod calculator;

#[tokio::test(start_paused = true)]
async fn timed_monitored_screen_and_repeat_tap() {
    let old = watched();
    at(&old).stream = None;
    at(&old).front_delay = Duration::from_secs(1);
    at(&old).read_delay = Duration::from_millis(1150);
    let unmonitored = start(&old);
    let policy = Read {
        quick: true,
        ..keep_out(BANK)
    };
    unmonitored
        .read_tree(policy.clone())
        .await
        .unwrap()
        .told
        .set();
    let began = Instant::now();
    unmonitored.read_tree(policy).await.unwrap();
    println!("unmonitored repeat screen {:?}", began.elapsed());
    assert_eq!(began.elapsed(), Duration::from_millis(3150));

    let (phone, control, how) = monitored_phone(false).await;
    let began = Instant::now();
    let previous = control.read_tree(how.clone()).await.unwrap();
    let fresh = began.elapsed();
    assert_eq!(fresh, Duration::from_millis(150));
    assert_eq!(at(&phone).trees_read, 1);
    let began = Instant::now();
    let next = control.read_tree(how.clone()).await.unwrap();
    let cached = began.elapsed();
    assert_ne!(previous.screen_id, next.screen_id);
    assert_eq!(previous.captured_at, next.captured_at);
    assert_eq!(at(&phone).trees_read, 1);
    assert_eq!(at(&phone).questions, 0);
    assert_eq!(at(&phone).monitor_checks, 0);
    assert_eq!(cached, Duration::ZERO);
    println!("monitored screen fresh {fresh:?}, cached {cached:?}, zero process lists");

    for monitored in [false, true] {
        let (phone, control, how) = monitored_phone(true).await;
        if !monitored {
            at(&phone).heard = None;
            at(&phone).read_delay += Duration::from_secs(1);
        }
        let tap = TapRead { how, ..reading() };
        let sent = control.tap_read(tap.clone(), first).await;
        assert_eq!(sent.outcome, Outcome::Sent, "{:?}", sent.reason);
        // The previous tap has had time to appear in the dated video.
        sleep(Duration::from_millis(350)).await;
        at(&phone).video_until = Some(Instant::now());
        let before = at(&phone).questions;
        let began = Instant::now();
        // As in the CLI, determine which app the caller means first.
        assert_eq!(control.front().await.unwrap(), Front::App(APP.into()));
        let sent = control.tap_read(tap, first).await;
        let elapsed = began.elapsed();
        assert_eq!(sent.outcome, Outcome::Sent, "{:?}", sent.reason);
        sleep(Duration::from_millis(1100)).await;
        let p = at(&phone);
        println!(
            "repeat tap monitored={monitored}: {elapsed:?}, {} process lists including delivery",
            p.questions - before
        );
        assert_eq!(p.events, [Event::Down, Event::Up, Event::Down, Event::Up]);
        if monitored {
            assert_eq!(p.trees_read, 1);
            assert_eq!(p.questions, before);
            assert_eq!(p.monitor_checks, 0);
            assert!(elapsed < Duration::from_millis(100));
        } else {
            assert!(elapsed > Duration::from_secs(3));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn timed_monitored_key_on_an_already_connected_keyboard() {
    let (phone, control, _) = monitored_phone(true).await;
    at(&phone).readable = false;
    for warm in [false, true] {
        sleep(Duration::from_secs(3)).await;
        let seen = Some(control.capture().await.unwrap().id);
        at(&phone).video_until = Some(Instant::now());
        let began = Instant::now();
        let press = KeyPress {
            seen,
            ..key(Key::Down)
        };
        let report = control.press_key_and(press, Wait::Sent).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        if warm {
            println!("monitored key with delivery check: {:?}", began.elapsed());
            assert!(began.elapsed() >= Duration::from_secs(1));
            assert!(at(&phone).questions >= 2);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn monitored_typing_checks_the_field_and_the_process_list() {
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    at(&phone).front_delay = Duration::from_secs(1);
    at(&phone).read_delay = Duration::from_millis(150);
    telling(&phone);
    sleep(Duration::from_millis(1)).await;
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    control.read_tree(Read::default()).await.unwrap();
    let before = at(&phone).questions;
    let trees = at(&phone).trees_read;
    let text = "가나다";
    let request = Type {
        field: Field::Focused,
        seen: Some(seen),
        ..typing(text)
    };
    let began = Instant::now();
    let report = control.type_text_and(request, Wait::Checked).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(written(&phone), text);
    let p = at(&phone);
    println!(
        "monitored checked text {:?}, {} process lists, {} readings",
        began.elapsed(),
        p.questions - before,
        p.trees_read - trees
    );
    assert!(p.trees_read - trees >= 2);
    assert!(p.questions > before);
}

#[tokio::test(start_paused = true)]
async fn one_monitored_keystroke_needs_no_speculative_list_behind_the_arm_check() {
    let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
    telling(&phone);
    sleep(Duration::from_millis(1)).await;
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    at(&phone).front_delay = Duration::from_millis(1000);
    at(&phone).read_delay = Duration::from_millis(150);
    control.read_tree(Read::default()).await.unwrap();
    let before = at(&phone).questions;
    let trees = at(&phone).trees_read;
    // The listener can prove delivery by the time the final reading arrives.
    at(&phone).slow_read = Some(SlowRead {
        number: trees + 3,
        quick: false,
        elapsed: Duration::from_millis(2100),
        no_data: false,
    });
    let request = Type {
        field: Field::Focused,
        seen: Some(seen),
        // A lowercase letter would require a preceding Shift as well.
        ..typing("7")
    };
    let report = control.type_text_and(request, Wait::Checked).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(written(&phone), "7");
    assert_eq!(at(&phone).questions - before, 1);
    assert_eq!(at(&phone).trees_read - trees, 3);
    assert_eq!(key_downs(&phone).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_exact_layout_probe_can_also_verify_the_whole_text() {
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    let report = control.type_text(vouched("ab", Layout::Korean, seen)).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(report.typed.unwrap().verdict, Verdict::Exact);
    assert_eq!(written(&phone), "ab");
    assert_eq!(caps_presses(&phone), 1);
    assert_eq!(at(&phone).trees_read, 2);
}

#[tokio::test(start_paused = true)]
async fn a_protected_event_blocks_even_a_same_named_app_before_another_read() {
    for repeat in [false, true] {
        let phone = watched();
        at(&phone).stream = None;
        at(&phone).read_delay = Duration::from_millis(150);
        telling_as(&phone, Front::App(APP.into()));
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        let control = start(&phone);
        let how = Read {
            quick: true,
            ..keep_out(BANK)
        };
        let first = control.read_tree(how.clone()).await.unwrap();
        first.told.set();
        let before = at(&phone).questions;
        {
            let mut p = at(&phone);
            p.front = Front::App(BANK.into());
            tell(p.heard.as_ref().unwrap(), p.front.clone());
            let raw = tree_of(&mut p);
            assert_eq!(raw.app_name, first.app.name);
            raw.elements[0].name = Some("private".into());
        }
        let mut request = how;
        if !repeat {
            request.reader = "another reader".into();
        }
        assert!(matches!(
            control.read_tree(request).await,
            Err(Unread::Refused(Reason::KeptOut(_)))
        ));
        assert_eq!(at(&phone).questions, before);
    }
}

#[tokio::test(start_paused = true)]
async fn a_silent_switch_cannot_send_even_a_short_text_to_the_wrong_app() {
    for front in [Front::Locked, Front::App(BANK.into())] {
        let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
        telling_as(&phone, Front::App(APP.into()));
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        control.read_tree(Read::default()).await.unwrap();
        let before = at(&phone).questions;
        at(&phone).front = front;
        let request = Type {
            field: Field::Focused,
            seen: Some(seen),
            ..typing("가나다")
        };
        let report = control.type_text_and(request, Wait::Checked).await;
        assert_eq!(report.outcome, Outcome::NotSent, "{:?}", report.reason);
        assert!(at(&phone).questions > before);
        assert!(key_downs(&phone).is_empty());
        assert_eq!(written(&phone), "");
    }
}

#[tokio::test(start_paused = true)]
async fn an_event_after_preflight_cannot_replay_the_previous_button() {
    for case in [
        "lock",
        "cover",
        "password",
        "switch",
        "lock during arm",
        "field during arm",
    ] {
        let phone = watched();
        {
            let mut p = at(&phone);
            p.read_delay = Duration::from_millis(150);
            p.video_since = Some(Instant::now());
        }
        telling_as(&phone, Front::App(APP.into()));
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        let control = start(&phone);
        let tap = TapRead {
            how: Read {
                quick: true,
                ..keep_out(BANK)
            },
            ..reading()
        };
        assert_eq!(
            control.tap_read(tap.clone(), first).await.outcome,
            Outcome::Sent
        );
        sleep(Duration::from_millis(350)).await;
        assert_eq!(control.front().await.unwrap(), Front::App(APP.into()));
        let before = at(&phone).trees_read;
        {
            let mut p = at(&phone);
            p.video_until = Some(Instant::now());
            match case {
                "lock" => p.front = Front::Locked,
                "cover" => tree_of(&mut p).app_name = None,
                "password" => tree_of(&mut p).elements[0].traits = Some(1 << 24),
                "switch" => p.front = Front::App(BANK.into()),
                "lock during arm" => p.at_arm.push_back(|p| {
                    p.front = Front::Locked;
                    tell(p.heard.as_ref().unwrap(), p.front.clone());
                }),
                _ => p.at_arm.push_back(|p| {
                    tree_of(p).elements[0].traits = Some(1 << 24);
                    p.heard.as_ref().unwrap().log.changed(false);
                }),
            }
            match case {
                "lock" | "switch" => tell(p.heard.as_ref().unwrap(), p.front.clone()),
                "cover" | "password" => p.heard.as_ref().unwrap().log.changed(false),
                _ => {}
            }
        }
        let report = control.tap_read(tap, first).await;
        assert_eq!(
            report.outcome,
            Outcome::NotSent,
            "{case}: {:?}",
            report.reason
        );
        let p = at(&phone);
        assert_eq!(p.events, [Event::Down, Event::Up], "{case}");
        if matches!(case, "password" | "cover") {
            assert!(p.trees_read > before, "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_quick_scan_without_video_needs_an_uninterrupted_layout_and_app() {
    for case in ["layout", "touch", "root", "unreconciled", "moving video"] {
        let (phone, control, how) = monitored_phone(false).await;
        {
            let mut p = at(&phone);
            match case {
                "layout" => p.during_tree = Some(|p| p.heard.as_ref().unwrap().log.changed(false)),
                "touch" => p.during_tree = Some(|p| p.heard.as_ref().unwrap().log.changed(true)),
                "root" => tree_of(&mut p).app_name = Some("Different".into()),
                "unreconciled" => p.heard.as_ref().unwrap().log.changed(true),
                _ => p.stream = Some(Arc::new(watch::Sender::new(Scene::default()))),
            }
        }
        let read = control.read_tree(how).await;
        let p = at(&phone);
        if case == "touch" {
            assert!(matches!(read, Err(Unread::Refused(Reason::ScreenMoved))));
        } else {
            read.unwrap();
            assert_eq!(p.trees_read, 2, "{case}");
        }
        if matches!(case, "touch" | "root" | "unreconciled") {
            assert!(p.questions > 0, "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_monitored_read_rejects_a_departure_and_return_during_the_dump() {
    let (phone, control, how) = monitored_phone(false).await;
    at(&phone).during_later_tree = Some((1, |p| {
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::App(BANK.into()));
        tell(heard, p.front.clone());
        heard.log.reconciled();
    }));
    assert!(matches!(
        control.read_tree(how).await,
        Err(Unread::Refused(Reason::ScreenMoved))
    ));
}

#[tokio::test(start_paused = true)]
async fn a_monitored_read_checks_events_during_the_last_video_wait() {
    let (phone, control, how) = monitored_phone(true).await;
    let changing = async {
        sleep(Duration::from_millis(200)).await;
        switch_to(&phone, Front::Locked);
    };
    let (read, ()) = tokio::join!(control.read_tree(how), changing);
    assert!(matches!(read, Err(Unread::Locked)));
    assert_eq!(at(&phone).questions, 0);
}

#[tokio::test(start_paused = true)]
async fn monitored_taps_stay_fast_until_a_change_or_takeover() {
    for video in [false, true] {
        let (phone, control, how) = monitored_phone(video).await;
        let tap = TapRead { how, ..reading() };
        assert_eq!(
            control.tap_read(tap.clone(), first).await.outcome,
            Outcome::Sent
        );
        let initial = at(&phone).trees_read;
        for delay in [0, 25, 12_000] {
            sleep(Duration::from_millis(delay)).await;
            if video {
                at(&phone).video_until = Some(Instant::now());
            }
            let before = at(&phone).questions;
            let began = Instant::now();
            assert_eq!(control.front().await.unwrap(), Front::App(APP.into()));
            let report = control.tap_read(tap.clone(), first).await;
            assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
            assert_eq!(began.elapsed(), Duration::from_millis(50));
            assert_eq!(at(&phone).trees_read, initial);
            assert_eq!(at(&phone).questions, before);
            println!(
                "repeat at +{delay}ms, video={video}: {:?}, zero scans or lists",
                began.elapsed()
            );
        }
        control.hand_over("taken_over").await;
        control.hand_back();
        control.tap_read(tap, first).await;
        assert!(at(&phone).trees_read > initial);
    }
}

#[tokio::test(start_paused = true)]
async fn a_fast_home_tap_keeps_out_of_the_top_strip() {
    let (phone, control, how) = monitored_phone(false).await;
    switch_to(&phone, Front::Home);
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    tree_of(&mut at(&phone)).elements[0].frame = Some([20.0, 30.0, 44.0, 36.0]);
    let tap = TapRead {
        expect: Some(Expect::Home),
        how,
        ..reading()
    };
    let report = control.tap_read(tap, first).await;
    assert_eq!(report.reason, Some(Reason::OffLimits));
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_fast_tap_after_invalidation_keeps_out_of_the_top_strip() {
    let (phone, control, how) = monitored_phone(false).await;
    at(&phone).heard.as_ref().unwrap().log.changed(true);
    tree_of(&mut at(&phone)).elements[0].frame = Some([20.0, 30.0, 44.0, 36.0]);
    let report = control.tap_read(TapRead { how, ..reading() }, first).await;
    assert_eq!(report.reason, Some(Reason::OffLimits));
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_point_tap_checks_the_top_strip_when_monitoring_starts_during_arming() {
    let phone = phone();
    telling(&phone);
    at(&phone)
        .at_arm
        .push_back(|p| p.heard.as_ref().unwrap().log.reconciled());
    let control = start(&phone);
    let point = Point::new(0.1, 0.06).unwrap();
    let report = control.tap(tap_on(Target::Point(point))).await;
    assert_eq!(report.reason, Some(Reason::OffLimits));
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn unmonitored_fast_taps_and_points_keep_out_of_the_top_strip() {
    for y in [0.0475, 0.08] {
        for mode in ["named", "point", "batch", "points"] {
            let phone = phone();
            tree_of(&mut at(&phone)).elements[0].frame = Some([20., 800. * y - 18., 44., 36.]);
            let control = start(&phone);
            let point = Target::Point(Point::new(0.1, y).unwrap());
            let report = match mode {
                "named" => {
                    control
                        .tap_read(
                            TapRead {
                                how: Read {
                                    quick: true,
                                    ..keep_out(BANK)
                                },
                                ..reading()
                            },
                            first,
                        )
                        .await
                }
                "point" => control.tap(tap_on(point)).await,
                _ => {
                    let mut batch = if mode == "batch" {
                        steps(vec![Step::TapRead {
                            pick: Picker::new(|tree| Ok(tree.elements[0].id.clone())),
                            press: Press::Once,
                        }])
                    } else {
                        let mut batch = many_points(&phone, &control, 2).await;
                        batch.steps[0] = Step::Tap {
                            target: point,
                            press: Press::Once,
                        };
                        batch
                    };
                    batch.keep_out = vec![BANK.into()];
                    let mut result = control.batch(batch).await;
                    match result.stopped {
                        Some(stop) => stop.report,
                        None => result.done.remove(0),
                    }
                }
            };
            if y < 0.08 {
                assert_eq!(report.reason, Some(Reason::OffLimits), "{mode}");
                assert!(at(&phone).events.is_empty());
            } else {
                assert_eq!(report.outcome, Outcome::Sent, "{mode}: {:?}", report.reason);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_monitored_batch_checks_the_top_strip_even_with_one_check_per_tap() {
    for covered in [None, Some(false)] {
        let (phone, control, _) = monitored_phone(false).await;
        let mut batch = many_points(&phone, &control, 2).await;
        at(&phone).covered = covered;
        batch.steps[0] = Step::Tap {
            target: Target::Point(Point::new(0.1, 0.06).unwrap()),
            press: Press::Once,
        };
        let report = control.batch(batch).await;
        assert_eq!(stop(&report), (0, Outcome::NotSent, Reason::OffLimits));
        assert!(at(&phone).events.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn monitored_taps_keep_out_of_the_top_strip_but_allow_checked_navigation() {
    for y in [0.079, 0.08] {
        let (phone, control, how) = monitored_phone(true).await;
        tree_of(&mut at(&phone)).elements[0].frame = Some([20.0, 800.0 * y - 18.0, 44.0, 36.0]);
        let tap = TapRead {
            how: how.clone(),
            ..reading()
        };
        let result = control.tap_read(tap.clone(), first).await;
        if y < 0.08 {
            assert_eq!(result.reason, Some(Reason::OffLimits));
            let point = Point::new(0.1, y).unwrap();
            let raw = control.tap(tap_on(Target::Point(point))).await;
            assert_eq!(raw.reason, Some(Reason::OffLimits));
            assert!(at(&phone).events.is_empty());
            // A navigation button chosen from an explicit screen uses the
            // normal fresh comparison, including the real overlap policy.
            let screen = control.read_tree(how).await.unwrap();
            let chosen = TapRead {
                seen: Some(screen.screen_id),
                ..tap
            };
            let checked = control.tap_read(chosen, first).await;
            assert_eq!(checked.outcome, Outcome::Sent, "{:?}", checked.reason);
        } else {
            assert_eq!(result.outcome, Outcome::Sent, "{:?}", result.reason);
        }
        assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_monitored_repeat_checks_video_and_events_after_permission() {
    for event in ["app", "layout", "video", "gap"] {
        let (phone, control, how) = monitored_phone(true).await;
        let tap = TapRead { how, ..reading() };
        assert_eq!(
            control.tap_read(tap.clone(), first).await.outcome,
            Outcome::Sent
        );
        sleep(Duration::from_millis(350)).await;
        at(&phone).video_until = Some(Instant::now());
        let other = phone.clone();
        let guarded = control.asking_first(move || {
            let mut p = at(&other);
            match event {
                "app" => tell(p.heard.as_ref().unwrap(), Front::App(BANK.into())),
                "layout" => p.heard.as_ref().unwrap().log.changed(false),
                "video" => flicker(&mut p),
                _ => p.heard = None,
            }
            Ok(())
        });
        let report = guarded.tap_read(tap, first).await;
        assert_eq!(report.outcome, Outcome::NotSent, "{event}");
        assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
        assert_eq!(at(&phone).trees_read, 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_ax_root_requires_a_full_check_even_before_the_app_event() {
    let (phone, control, how) = monitored_phone(false).await;
    tree_of(&mut at(&phone)).app_name = Some("Other".into());
    let tree = control.read_tree(how).await.unwrap();
    assert_eq!(tree.app.name.as_deref(), Some("Other"));
    // Only the changed root needs a list. Its second matching scan does not.
    assert_eq!(at(&phone).questions, 1);
}

#[tokio::test(start_paused = true)]
async fn a_monitored_button_is_read_again_on_an_event_or_incomplete_video() {
    for case in [
        "movement",
        "late video",
        "gap",
        "layout",
        "lock",
        "during arm",
        "switch",
    ] {
        let (phone, control, how) = monitored_phone(true).await;
        let tap = TapRead { how, ..reading() };
        assert_eq!(
            control.tap_read(tap.clone(), first).await.outcome,
            Outcome::Sent
        );
        sleep(Duration::from_millis(450)).await;
        {
            let mut p = at(&phone);
            p.video_until = Some(Instant::now());
            match case {
                "movement" => flicker(&mut p),
                "late video" => p.video_until = None,
                "gap" => p.video_since = Some(Instant::now()),
                "layout" => p.heard.as_ref().unwrap().log.changed(false),
                "lock" => {
                    p.front = Front::Locked;
                    tell(p.heard.as_ref().unwrap(), p.front.clone());
                }
                "during arm" => p
                    .at_arm
                    .push_back(|p| p.heard.as_ref().unwrap().log.changed(false)),
                _ => {
                    p.front = Front::App(BANK.into());
                    tell(p.heard.as_ref().unwrap(), p.front.clone());
                }
            }
        }
        let report = control.tap_read(tap, first).await;
        let p = at(&phone);
        if matches!(case, "lock" | "switch" | "during arm") {
            assert_eq!(report.outcome, Outcome::NotSent, "{case}");
            assert_eq!(p.events, [Event::Down, Event::Up]);
        } else {
            assert!(p.trees_read > 1, "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_monitored_read_never_replays_a_pin_in_the_app_name() {
    let (phone, control, how) = monitored_phone(false).await;
    {
        let mut p = at(&phone);
        let tree = tree_of(&mut p);
        tree.app_name = Some("Example 4702".into());
        tree.elements.push(RawElement {
            name: Some("PIN".into()),
            value: Some("4702".into()),
            ..Default::default()
        });
    }
    let first = control.read_tree(how.clone()).await.unwrap();
    assert!(first.app.name.is_none());
    assert_eq!(first.elements[1].value_status, tree::ValueStatus::Withheld);
    first.told.set();
    let scans = at(&phone).trees_read;
    // No listener event. The first screen must not be eligible for reuse.
    tree_of(&mut at(&phone)).app_name = Some("Example".into());
    let next = control.read_tree(how).await.unwrap();
    assert_eq!(next.app.name.as_deref(), Some("Example"));
    assert!(at(&phone).trees_read > scans);
}

#[tokio::test(start_paused = true)]
async fn three_quick_home_reads_keep_one_redacted_capture_across_slow_direct_checks() {
    for protected in [false, true] {
        let phone = watched();
        {
            let mut p = at(&phone);
            p.front = Front::Home;
            p.stream = None;
            p.front_delay = Duration::from_millis(2172);
            p.read_delay = Duration::from_millis(1750);
            let tree = tree_of(&mut p);
            tree.app_name = Some(" ".into());
            tree.has_ids = false;
            tree.elements[0].identifier = None;
            tree.elements.push(RawElement {
                name: Some("sample-4702".into()),
                value: Some("sample-4702".into()),
                traits: Some(0),
                ..Default::default()
            });
            tree.elements.push(RawElement {
                name: Some("Widget".into()),
                value: Some("sample-5803".into()),
                traits: Some(0),
                ..Default::default()
            });
        }
        telling(&phone);
        sleep(Duration::from_millis(1)).await;
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        let control = start(&phone);
        let how = Read {
            quick: true,
            reader: "cli".into(),
            keep_out: if protected { vec![BANK.into()] } else { vec![] },
            ..Read::default()
        };
        let first = control.read_tree(how.clone()).await.unwrap();
        first.told.set();
        let mut last = first.screen_id.clone();
        assert_eq!(at(&phone).trees_read, 1);
        assert_eq!(first.elements[1].withheld, ["name"]);
        assert!(first.elements[2].withheld.is_empty());
        for e in &first.elements[1..] {
            assert_eq!(e.value_status, tree::ValueStatus::Withheld);
            assert!(e.value.is_none());
        }
        for delay in [1911, 2311] {
            sleep(Duration::from_millis(100)).await;
            let questions = at(&phone).questions;
            at(&phone).front_delay = Duration::from_millis(delay);
            let start = Instant::now();
            let next = control.read_tree(how.clone()).await.unwrap();
            next.told.set();
            assert_ne!(last, next.screen_id);
            last = next.screen_id;
            assert_eq!(first.captured_at, next.captured_at);
            assert!(first.elements == next.elements);
            assert!(
                !serde_json::to_string(&next.elements)
                    .unwrap()
                    .contains("sample-")
            );
            assert_eq!(at(&phone).trees_read, 1);
            assert_eq!(at(&phone).questions, questions);
            assert_eq!(start.elapsed(), Duration::ZERO);
            println!(
                "Home protected={protected}, repeat {:?}, zero scans or process lists",
                start.elapsed()
            );
        }
        assert_eq!(at(&phone).connected_at.len(), 1);
        // Elapsed time alone never invalidates an uninterrupted listener.
        sleep(Duration::from_secs(12)).await;
        let later = control.read_tree(how.clone()).await.unwrap();
        later.told.set();
        assert_eq!(later.captured_at, first.captured_at);
        assert_eq!(at(&phone).trees_read, 1);
        at(&phone).heard.as_ref().unwrap().log.changed(false);
        control.read_tree(how).await.unwrap();
        assert_eq!(at(&phone).trees_read, 2);
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_clean_monitored_home_surface_can_be_delivered_again() {
    for case in [
        "layout",
        "lock",
        "protected",
        "app",
        "card",
        "field",
        "missing",
        "untold",
        "ids",
    ] {
        let phone = watched();
        {
            let mut p = at(&phone);
            p.front = Front::Home;
            p.stream = None;
            let tree = tree_of(&mut p);
            tree.app_name = Some(" ".into());
            match case {
                "app" => tree.app_name = Some("Example".into()),
                "card" => tree.elements[0].traits = Some(1 << 62),
                "field" => tree.elements[0].traits = Some(1 << 18),
                "missing" => tree.has_gaps = true,
                _ => {}
            }
        }
        telling_as(&phone, Front::Home);
        sleep(Duration::from_millis(1)).await;
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        let control = start(&phone);
        let mut how = Read {
            quick: true,
            reader: "cli".into(),
            ..Read::default()
        };
        if case == "protected" {
            how.keep_out.push(BANK.into());
        }
        let first = control.read_tree(how.clone()).await.unwrap();
        if case != "untold" {
            first.told.set();
        }
        let scans = at(&phone).trees_read;
        match case {
            "layout" => at(&phone).heard.as_ref().unwrap().log.changed(false),
            "lock" => {
                switch_to(&phone, Front::Locked);
            }
            "protected" => {
                switch_to(&phone, Front::App(BANK.into()));
            }
            "ids" => how.quick = false,
            _ => {}
        }
        tree_of(&mut at(&phone)).elements[0].name = Some("new".into());
        let result = control.read_tree(how.clone()).await;
        if matches!(case, "lock" | "protected") {
            assert!(matches!(result, Err(Unread::Locked | Unread::Refused(_))));
            assert_eq!(at(&phone).trees_read, scans);
            switch_to(&phone, Front::Home);
            let returned = control.read_tree(how).await.unwrap();
            assert_eq!(returned.elements[0].name.as_deref(), Some("new"));
            assert!(at(&phone).trees_read > scans);
        } else {
            assert_eq!(
                result.unwrap().elements[0].name.as_deref(),
                Some("new"),
                "{case}"
            );
            assert!(at(&phone).trees_read > scans, "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_unconfirmed_first_scan_cannot_start_a_protected_comparison() {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.stream = None;
        p.endless = 1;
    }
    let control = start(&phone);
    let how = Read {
        quick: true,
        ..keep_out(BANK)
    };
    assert_eq!(
        control.read_tree(how.clone()).await.unwrap_err(),
        Unread::CleanupUnconfirmed
    );
    assert_eq!(at(&phone).tree_requests, 1);
    control.read_tree(how).await.unwrap();
    let p = at(&phone);
    assert_eq!((p.connected_at.len(), p.tree_requests), (2, 3));
}

#[tokio::test(start_paused = true)]
async fn an_unmonitored_protected_home_repeat_still_needs_one_new_scan() {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.front = Front::Home;
        p.stream = None;
        tree_of(&mut p).app_name = Some(" ".into());
    }
    let control = start(&phone);
    let how = Read {
        quick: true,
        ..keep_out(BANK)
    };
    for scans in [2, 3] {
        control.read_tree(how.clone()).await.unwrap().told.set();
        assert_eq!(at(&phone).trees_read, scans);
    }
}

#[tokio::test(start_paused = true)]
async fn a_monitored_screen_expires_on_layout_policy_or_channel_changes() {
    for case in [
        "layout",
        "other reader",
        "policy",
        "takeover",
        "closed",
        "away and back",
        "untold",
        "field",
    ] {
        let (phone, control, mut how) = monitored_phone(false).await;
        how.reader = "first".into();
        if case == "field" {
            tree_of(&mut at(&phone)).elements[0].traits = Some(1 << 18);
        }
        let seen = control.read_tree(how.clone()).await.unwrap();
        let scans = at(&phone).trees_read;
        if case != "untold" {
            seen.told.set();
        }
        match case {
            "layout" => at(&phone).heard.as_ref().unwrap().log.changed(false),
            "other reader" => how.reader = "second".into(),
            "policy" => how.keep_out.push(WEB.into()),
            "takeover" => {
                control.hand_over("taken_over").await;
                control.hand_back();
            }
            "closed" => at(&phone).heard = None,
            "away and back" => {
                let p = at(&phone);
                let h = p.heard.as_ref().unwrap();
                tell(h, other_app());
                tell(h, p.front.clone());
                h.log.reconciled();
            }
            _ => {}
        }
        tree_of(&mut at(&phone)).elements[0].name = Some("changed".into());
        let next = control.read_tree(how).await.unwrap();
        assert_eq!(next.elements[0].name.as_deref(), Some("changed"), "{case}");
        assert!(at(&phone).trees_read > scans, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_monitor_cannot_replay_a_screen_after_a_lock_or_protected_transition() {
    for front in [Front::Locked, Front::App(BANK.into())] {
        let (phone, control, how) = monitored_phone(false).await;
        control.read_tree(how.clone()).await.unwrap();
        assert_eq!(at(&phone).trees_read, 1);
        switch_to(&phone, front);
        let result = control.read_tree(how).await;
        assert!(matches!(result, Err(Unread::Locked | Unread::Refused(_))));
        assert_eq!(at(&phone).trees_read, 1);
    }
}

#[tokio::test(start_paused = true)]
async fn timed_protected_screen_without_video() {
    let phone = phone();
    at(&phone).stream = None;
    at(&phone).front_delay = Duration::from_secs(1);
    at(&phone).read_delay = Duration::from_millis(1700);
    let control = start(&phone);
    let how = Read {
        quick: true,
        reader: "reader".into(),
        ..keep_out(WEB)
    };
    let mut previous = None;
    for (questions, scans, ms) in [(3, 2, 6400), (2, 1, 3700)] {
        let before = at(&phone).questions;
        let reads = at(&phone).trees_read;
        let began = Instant::now();
        let tree = control.read_tree(how.clone()).await.unwrap();
        tree.told.set();
        assert_ne!(
            previous.replace(tree.screen_id.clone()),
            Some(tree.screen_id)
        );
        let p = at(&phone);
        println!(
            "screen: {:?}, {} questions, {} readings",
            began.elapsed(),
            p.questions - before,
            p.trees_read - reads
        );
        assert_eq!(p.times_armed, 0);
        assert_eq!(
            (p.questions - before, p.trees_read - reads),
            (questions, scans)
        );
        assert_eq!(began.elapsed(), Duration::from_millis(ms));
    }
}

#[tokio::test(start_paused = true)]
async fn a_previous_screen_only_counts_for_an_immediate_exact_repeat() {
    for case in [
        "untold",
        "different reader",
        "policy",
        "part",
        "changed",
        "expired",
        "intervening",
    ] {
        let phone = phone();
        at(&phone).stream = None;
        let control = start(&phone);
        let mut how = Read {
            quick: true,
            reader: "first".into(),
            ..keep_out(WEB)
        };
        let tree = control.read_tree(how.clone()).await.unwrap();
        assert_eq!(at(&phone).trees_read, 2);
        if case != "untold" {
            tree.told.set();
        }
        match case {
            "different reader" => how.reader = "second".into(),
            "policy" => how.keep_out.push(BANK.into()),
            "part" => how.is_part = true,
            "changed" => tree_of(&mut at(&phone)).elements[0].name = Some("new".into()),
            "expired" => sleep(Duration::from_secs(11)).await,
            "intervening" => {
                control.front().await.unwrap();
            }
            _ => {}
        }
        control.read_tree(how).await.unwrap();
        assert_eq!(at(&phone).trees_read, 4, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn every_scan_including_a_repeat_still_checks_the_app_afterwards() {
    for during in [1, 2, 3] {
        let phone = phone();
        at(&phone).stream = None;
        let control = start(&phone);
        let how = Read {
            quick: true,
            ..keep_out(BANK)
        };
        at(&phone).during_later_tree = Some((during, |p| p.front = Front::App(BANK.into())));
        if during == 3 {
            control.read_tree(how.clone()).await.unwrap();
        }
        let result = control.read_tree(how).await;
        assert!(matches!(result, Err(Unread::Refused(Reason::KeptOut(_)))));
        assert_eq!(at(&phone).trees_read, during);
    }
}

#[tokio::test(start_paused = true)]
async fn timed_typing_with_a_late_first_notification() {
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    at(&phone).front_delay = Duration::from_secs(1);
    at(&phone).arm_delay = Duration::from_millis(2400);
    at(&phone).read_delay = Duration::from_millis(1550);
    at(&phone).slow_read = Some(SlowRead {
        number: 1,
        quick: false,
        elapsed: Duration::from_millis(3070),
        no_data: false,
    });
    telling_after(&phone, Duration::from_millis(9300));
    let text = "가나다라마바사아자차카타파하".repeat(5);
    let request = Type {
        field: Field::Focused,
        seen: Some(seen),
        ..typing(&text)
    };
    let began = Instant::now();
    let report = control.type_text_and(request, Wait::Checked).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(written(&phone), text);
    let p = at(&phone);
    println!(
        "type: {:?}, {} questions, {} readings",
        began.elapsed(),
        p.questions,
        p.trees_read
    );
    assert_eq!(p.trees_read, 3);
    assert!(p.questions <= 9);
    assert!(began.elapsed() < Duration::from_secs(19));
}

#[tokio::test(start_paused = true)]
async fn the_screen_is_read_as_text_without_any_input() {
    let phone = phone();
    let control = start(&phone);
    let tree = control.read_tree(Read::default()).await.unwrap();
    assert!(tree.complete);
    assert_eq!(tree.app.bundle_id.as_deref(), Some(APP));
    assert_eq!(tree.elements[0].name.as_deref(), Some("확인"));
    let quick = Read {
        quick: true,
        ..Read::default()
    };
    let quick = control.read_tree(quick).await.unwrap();
    assert!(quick.complete);
    assert_eq!(quick.not_requested, ["identifier"]);
    assert_ne!(quick.screen_id, tree.screen_id);
    assert_eq!(at(&phone).events, []);
    assert_eq!(at(&phone).times_armed, 0);
    // What it gives is what the accessibility check takes.
    let report = orchardhand::check::check(&tree.json(), [WEB]).unwrap();
    assert!(
        !report
            .plain(orchardhand::check::Language::English)
            .is_empty()
    );
    control.close().await;
    assert!(at(&phone).finished);
}

#[tokio::test(start_paused = true)]
async fn a_locked_phone_is_not_read() {
    let phone = phone();
    at(&phone).front = Front::Locked;
    let control = start(&phone);
    let locked = control.read_tree(Read::default()).await;
    assert_eq!(locked.unwrap_err(), Unread::Locked);
    assert_eq!(at(&phone).trees_read, 0);
}

#[tokio::test(start_paused = true)]
async fn an_app_to_keep_out_of_is_not_read() {
    // It is in front already, or nobody can say.
    for front in [Front::App(APP.into()), Front::Hidden] {
        let phone = phone();
        at(&phone).front = front;
        let control = start(&phone);
        let refused = control.read_tree(keep_out(&APP.to_uppercase())).await;
        assert!(matches!(refused.unwrap_err(), Unread::Refused(_)));
        assert_eq!(at(&phone).trees_read, 0);
    }
    // Any change of app during the reading, because either may have been read.
    let enters: Then = |p| p.front = Front::App(WEB.into());
    let leaves: Then = |p| p.front = Front::Home;
    for (change, app) in [(enters, WEB), (leaves, WEB)] {
        let phone = phone();
        at(&phone).during_tree = Some(change);
        let control = start(&phone);
        let refused = control.read_tree(keep_out(app)).await;
        assert!(matches!(refused.unwrap_err(), Unread::Refused(_)));
        assert_eq!(at(&phone).trees_read, 1);
        // Nobody to keep out of: the screen comes, but not the name of its app.
        at(&phone).during_tree = Some(|p| p.front = Front::App(APP.into()));
        let tree = control.read_tree(Read::default()).await.unwrap();
        assert_eq!(tree.app.bundle_id, None);
    }
}

fn says(names: &[&str]) -> Vec<RawElement> {
    let element = |name: &&str| RawElement {
        name: Some((*name).into()),
        traits: Some(1),
        ..RawElement::default()
    };
    names.iter().map(element).collect()
}

fn names(tree: &Tree) -> Vec<&str> {
    tree.elements
        .iter()
        .filter_map(|e| e.name.as_deref())
        .collect()
}

/// Something else shows during the first reading only, and the app in front stays the same.
fn shows_for_a_moment(phone: &Shared) {
    let mut p = at(phone);
    p.during_second_tree = Some(|p| p.tree.as_mut().unwrap().elements = says(&["one", "two"]));
    p.tree.as_mut().unwrap().elements = says(&["other", "two"]);
}

#[tokio::test(start_paused = true)]
async fn with_apps_to_keep_out_of_only_text_of_a_still_screen_is_given() {
    let at_once: Then = |p| flash(p, Duration::ZERO);
    let soon_after: Then = |p| flash(p, Duration::from_millis(250));
    let later: Then = |p| flash(p, Duration::from_millis(400));
    let ends: Then = |p| p.stream = None;
    // What the stream does during the first reading, and how many readings that takes.
    for (then, readings) in [(at_once, 2), (soon_after, 2), (later, 1), (ends, 3)] {
        for is_result in [false, true] {
            let phone = phone();
            at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
            at(&phone).during_tree = Some(then);
            if readings > 1 {
                shows_for_a_moment(&phone);
            }
            let how = Read {
                is_result,
                ..keep_out(WEB)
            };
            let tree = start(&phone).read_tree(how).await.unwrap();
            assert!(!names(&tree).contains(&"other"), "{readings}");
            assert!(tree.warnings.is_empty());
            assert_eq!(at(&phone).trees_read, readings, "{is_result}");
        }
    }
    // Nobody to keep out of.
    let phone = phone();
    at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
    at(&phone).during_tree = Some(at_once);
    start(&phone).read_tree(Read::default()).await.unwrap();
    assert_eq!(at(&phone).trees_read, 1);
}

#[tokio::test(start_paused = true)]
async fn of_a_screen_that_never_rests_only_what_stays_is_given() {
    let moving = Scene {
        is_still: false,
        changed: None,
        ..Scene::default()
    };
    let screen = |names: &[&str]| says(names);
    // What each of the three readings finds, and what the caller gets.
    for (first, second, third, given, readings) in [
        (
            ["a", "b", "0:01"],
            ["a", "b", "0:02"],
            [""; 3],
            Some(&["a", "b", "0:02"][..]),
            2,
        ),
        (
            ["a", "b", "x"],
            ["a", "b", "y"],
            ["a", "b", "z"],
            Some(&["a", "b"][..]),
            3,
        ),
        (
            ["a", "b", "x"],
            ["c", "d", "y"],
            ["c", "d", "y"],
            Some(&["c", "d", "y"][..]),
            3,
        ),
        (["a", "b", "x"], ["c", "d", "y"], ["a", "b", "x"], None, 3),
    ] {
        let phone = phone();
        at(&phone).stream = Some(Arc::new(watch::Sender::new(moving)));
        at(&phone).read_delay = Duration::from_millis(100);
        at(&phone).tree.as_mut().unwrap().elements = screen(&first);
        let control = start(&phone);
        let changing = async {
            for (read, next) in [(1, second), (2, third)] {
                wait_while!(at(&phone).trees_read < read, Duration::from_millis(1));
                at(&phone).tree.as_mut().unwrap().elements = screen(&next);
            }
        };
        let tree = tokio::select! {
            tree = control.read_tree(keep_out(WEB)) => tree,
            () = async { changing.await; std::future::pending().await } => unreachable!(),
        };
        assert_eq!(at(&phone).trees_read, readings);
        match given {
            Some(given) => {
                let tree = tree.unwrap();
                assert_eq!(names(&tree), given);
                assert!(tree.has_all_elements());
                assert_eq!(tree.warnings.len(), usize::from(given.len() < 3));
            }
            None => assert_eq!(tree.unwrap_err(), Unread::Refused(Reason::KeptChanging)),
        }
    }
}

/// Reading, tapping by name and reading again, as an agent does. The stream begins with
/// the tap and goes on for a while.
#[tokio::test(start_paused = true)]
async fn without_a_stream_a_text_takes_two_readings_and_the_rest_stays_the_same() {
    let streams: Then = |p| p.stream = Some(Arc::new(watch::Sender::new(STILL)));
    // The readings of each step, without apps to keep out of and with one.
    for (is_on, expected) in [
        (false, [[1, 2, 2], [2, 2, 2]]),
        (true, [[1, 1, 2], [1, 1, 2]]),
    ] {
        let mut counts = Vec::new();
        for how in [Read::default(), keep_out(WEB)] {
            let phone = phone();
            tree_of(&mut at(&phone)).elements[0].name = Some("사진".into());
            if !is_on {
                at(&phone).stream = None;
                at(&phone).at_arm = [streams].into();
            }
            at(&phone).change_delay = Some(Duration::from_millis(50));
            let control = start(&phone);
            let mut readings = Vec::new();
            let count = || at(&phone).trees_read;
            let tree = control.read_tree(how.clone()).await.unwrap();
            readings.push(count());
            let tap = TapRead {
                how: how.clone(),
                seen: Some(tree.screen_id.clone()),
                ..reading()
            };
            let report = control.tap_read(tap, first).await;
            assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
            readings.push(count() - readings[0]);
            let result = Read {
                is_result: true,
                ..how
            };
            let before = count();
            control.read_tree(result).await.unwrap();
            readings.push(count() - before);
            counts.push(readings);
        }
        assert_eq!(counts, expected, "{is_on}");
    }
}

/// Also what a tap gives back to choose from, and what it says about the choice.
#[tokio::test(start_paused = true)]
async fn what_a_tap_that_was_not_sent_says_is_from_a_still_screen() {
    let phone = phone();
    at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
    at(&phone).during_tree = Some(|p| flash(p, Duration::ZERO));
    shows_for_a_moment(&phone);
    let tap = TapRead {
        how: keep_out(WEB),
        ..reading()
    };
    let (seen, last) = std::sync::mpsc::channel();
    let pick = move |tree: &Tree| {
        seen.send(names(tree).join(" ")).unwrap();
        Err("there is no such button".to_owned())
    };
    let report = start(&phone).tap_read(tap, pick).await;
    assert_not_sent(&report, &phone);
    assert!(matches!(report.reason, Some(Reason::NotPicked(_))));
    assert_eq!(last.try_iter().last().unwrap(), "one two");
}

#[tokio::test(start_paused = true)]
async fn the_app_switcher_is_not_read_when_there_are_apps_to_keep_out_of() {
    let phone = phone();
    let control = start(&phone);
    control.go(Go::Recents, vec![]).await;
    let refused = control.read_tree(keep_out(WEB)).await;
    assert!(matches!(refused.unwrap_err(), Unread::Refused(_)));
    assert_eq!(at(&phone).trees_read, 0);
}

#[tokio::test(start_paused = true)]
async fn why_there_is_no_screen_is_passed_on() {
    let phone = phone();
    at(&phone).tree = Err(Unread::CleanupUnconfirmed);
    let control = start(&phone);
    let unread = control.read_tree(Read::default()).await.unwrap_err();
    assert_eq!(unread, Unread::CleanupUnconfirmed);
    // The rest goes on.
    assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
}

/// From now on, this phone tells what is in front, with a sign of life every 100 ms.
fn telling(phone: &Shared) {
    telling_after(phone, Duration::ZERO);
}

/// Like [`telling`], but the first news takes a while.
fn telling_after(phone: &Shared, wait: Duration) {
    at(phone).heard = Some(Publisher::default());
    let phone = phone.clone();
    tokio::spawn(async move {
        sleep(wait).await;
        loop {
            {
                let p = at(&phone);
                let Some(heard) = &p.heard else { return };
                tell(heard, p.front.clone());
            }
            sleep(Duration::from_millis(100)).await;
        }
    });
}

struct Publisher {
    latest_only: bool,
    tx: watch::Sender<Option<Heard>>,
    log: FrontLog,
}
impl Default for Publisher {
    fn default() -> Self {
        Self {
            latest_only: false,
            tx: watch::Sender::new(None),
            log: Default::default(),
        }
    }
}
impl std::ops::Deref for Publisher {
    type Target = watch::Sender<Option<Heard>>;
    fn deref(&self) -> &Self::Target {
        &self.tx
    }
}

fn tell(heard: &Publisher, front: Front) {
    publish_front(heard, front, FrontLog::record);
}

fn publish_front(heard: &Publisher, front: Front, record: fn(&FrontLog, &Front)) {
    let now = Instant::now();
    let last = heard.borrow().clone().filter(|h| h.front == front);
    heard.send_modify(|slot| {
        record(&heard.log, &front);
        *slot = Some(Heard {
            front,
            since: last.map_or(now, |last| last.since),
            asked: now,
            moving_since: None,
        });
    });
}

/// Like [`telling`], but news about another app comes this much later than the app,
/// while the signs of life go on.
fn telling_late(phone: &Shared, late: Duration) {
    at(phone).heard = Some(Publisher::default());
    let phone = phone.clone();
    tokio::spawn(async move {
        let mut fronts = VecDeque::new();
        loop {
            {
                let p = at(&phone);
                let Some(heard) = &p.heard else { return };
                fronts.push_back((Instant::now(), p.front.clone()));
                while fronts.get(1).is_some_and(|(at, _)| at.elapsed() >= late) {
                    fronts.pop_front();
                }
                tell(heard, fronts[0].1.clone());
            }
            sleep(Duration::from_millis(20)).await;
        }
    });
}

/// It tells of this app from now on, whatever is in front.
fn telling_as(phone: &Shared, front: Front) {
    let heard = Publisher::default();
    tell(&heard, front.clone());
    at(phone).heard = Some(heard);
    let phone = phone.clone();
    tokio::spawn(async move {
        loop {
            sleep(Duration::from_millis(100)).await;
            tell(at(&phone).heard.as_ref().unwrap(), front.clone());
        }
    });
}

/// Something else comes to the front, and the phone says so at once.
fn switch_to(phone: &Shared, front: Front) -> Instant {
    let mut p = at(phone);
    p.front = front.clone();
    tell(p.heard.as_ref().unwrap(), front);
    Instant::now()
}

/// Also while a finger is down.
fn lifts(phone: &Shared) -> usize {
    let p = at(phone);
    p.events.iter().filter(|e| **e == Event::Up).count()
}

/// Typing that has been under way for a second.
async fn typing_told(phone: &Shared) -> (tokio::task::JoinHandle<Report>, Events) {
    typing_on(phone, start(phone)).await
}

async fn typing_on(phone: &Shared, control: Control) -> (tokio::task::JoinHandle<Report>, Events) {
    at(phone).elements = field();
    let events = control.events();
    let text = "가나다라마바사아자차카타파하".repeat(6);
    let request = typing(&text);
    let typing = tokio::spawn(async move { control.type_text(request).await });
    while key_downs(phone).len() < 20 {
        sleep(Duration::from_millis(5)).await;
    }
    (typing, events)
}

fn changes(told: &[Told]) -> Vec<&Told> {
    let changed = |e: &&Told| e.kind == EventKind::AppChanged;
    told.iter().filter(changed).collect()
}

#[tokio::test(start_paused = true)]
async fn news_that_starts_during_an_input_counts_from_then_on() {
    let phone = phone();
    telling_after(&phone, Duration::from_secs(1));
    let (typing, _) = typing_told(&phone).await;
    assert!(at(&phone).heard.as_ref().unwrap().borrow().is_none());
    // No answer comes in time to stop it.
    at(&phone).front_delay = Duration::from_millis(2500);
    while at(&phone).heard.as_ref().unwrap().borrow().is_none() {
        sleep(Duration::from_millis(5)).await;
    }
    sleep(Duration::from_millis(100)).await;
    let before = key_downs(&phone).len();
    switch_to(&phone, Front::Home);
    let report = typing.await.unwrap();
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(key_downs(&phone).len() <= before + 1);
}

#[tokio::test(start_paused = true)]
async fn typing_stops_at_once_when_the_phone_tells_of_another_app() {
    for front in [
        Front::Home,
        Front::Locked,
        Front::App("com.example.web".into()),
    ] {
        let phone = phone();
        telling(&phone);
        // News that is never late, so it keeps up with the keys.
        let limits = Limits {
            news: Duration::from_millis(100),
            ..Limits::default()
        };
        let control = Control::start(Fake(phone.clone()), limits);
        let (typing, mut events) = typing_on(&phone, control).await;
        let asked = at(&phone).questions;
        sleep(Duration::from_secs(2)).await;
        // Slow answers would not matter, because nobody asks yet.
        assert_eq!(at(&phone).questions, asked);
        let gone = switch_to(&phone, front.clone());
        let report = typing.await.unwrap();
        assert!(*key_downs(&phone).last().unwrap() <= gone);
        assert!(held_keys(&phone).is_empty());
        assert_eq!(report.outcome, Outcome::Unknown);
        let expected = here().unwrap();
        let wrong = Reason::WrongApp {
            expected,
            actual: front,
        };
        assert_eq!(report.reason, Some(wrong));
        let told = told(&mut events).await;
        let [change] = changes(&told)[..] else {
            panic!("{told:?}");
        };
        assert_eq!((change.app.as_ref(), change.reason.as_ref()), (None, None));
    }
}

#[tokio::test(start_paused = true)]
async fn typing_goes_on_by_asking_when_the_phone_tells_nothing_any_more() {
    // Nobody listens any more, or the signs of life stay away.
    for is_closed in [true, false] {
        for has_changed in [true, false] {
            let phone = phone();
            telling(&phone);
            // A device without history falls back to asking on silence.
            at(&phone).heard.as_mut().unwrap().latest_only = true;
            let (typing, _) = typing_told(&phone).await;
            let asked = at(&phone).questions;
            let heard = at(&phone).heard.take();
            let _kept = heard.filter(|_| !is_closed);
            if has_changed {
                at(&phone).front = Front::Home;
            }
            let silent = Instant::now();
            let report = typing.await.unwrap();
            assert!(at(&phone).questions > asked);
            assert!(held_keys(&phone).is_empty());
            if has_changed {
                let last = *key_downs(&phone).last().unwrap();
                // Asked every 100 ms, and one key may go out until the answer.
                let most = if is_closed { 150 } else { 1150 };
                assert!(
                    last - silent <= Duration::from_millis(most),
                    "{:?}",
                    last - silent
                );
                assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
            } else {
                assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn typing_asks_when_something_unclear_comes_to_the_front() {
    let phone = phone();
    telling(&phone);
    let (typing, mut events) = typing_told(&phone).await;
    let asked = at(&phone).questions;
    {
        // Only the phone's own news is unclear, as with another keyboard.
        let p = at(&phone);
        tell(p.heard.as_ref().unwrap(), Front::Unclear("two".into()));
    }
    let report = typing.await.unwrap();
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    assert!(at(&phone).questions > asked);
    assert!(changes(&told(&mut events).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_input_that_opens_another_app_is_not_stopped_by_it() {
    let phone = phone();
    telling(&phone);
    at(&phone).front_after_touch = Some(Front::Home);
    let control = start(&phone);
    let mut events = control.events();
    look(&control).await;
    let report = control.tap(middle()).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(report.front_changed, Some(true));
    // The same as the last tap of several.
    at(&phone).front = here_front();
    at(&phone).after_touches = Some((4, |p| p.front = Front::Home));
    look(&control).await;
    let report = control.batch(steps(vec![point(); 3])).await;
    assert_eq!((report.done.len(), report.stopped), (3, None));
    assert_eq!(report.done[2].front_changed, Some(true));
    assert!(changes(&told(&mut events).await).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_long_press_ends_when_another_app_comes() {
    let phone = phone();
    telling(&phone);
    let control = start(&phone);
    look(&control).await;
    let pressing = running(&control, long_press()).await;
    sleep(Duration::from_millis(500)).await;
    let gone = switch_to(&phone, Front::Home);
    let report = pressing.await.unwrap();
    assert_eq!(at(&phone).events.last(), Some(&Event::Up));
    assert_eq!(at(&phone).times.last(), Some(&gone));
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
}

#[tokio::test(start_paused = true)]
async fn each_quick_tap_has_one_result_when_the_batch_stops_between_taps() {
    for sent in [1, 4] {
        let phone = phone();
        telling(&phone);
        let control = start(&phone);
        let mut events = control.events();
        let clerk = Arc::new(Clerk::default());
        let mut batch = many_points(&phone, &control, 5).await;
        batch.gate = Some(clerk.clone());
        at(&phone).after_touches = Some((sent, |p| p.front = Front::Home));

        let report = control.batch(batch).await;
        let stopped = report.stopped.unwrap();
        assert_eq!(taps(&phone), sent);
        assert_eq!(report.done.len(), sent);
        assert_eq!(
            (stopped.step, stopped.report.outcome),
            (sent, Outcome::NotSent)
        );
        let mut told = told(&mut events).await;
        told.retain(|e| e.kind == EventKind::Tap);
        let heard = clerk.heard.lock().unwrap();
        assert_eq!(heard.len(), sent + 1);
        for (i, step) in report.done.iter().chain([&stopped.report]).enumerate() {
            let expected = if i < sent {
                Outcome::Sent
            } else {
                Outcome::NotSent
            };
            assert_eq!((heard[i].0, heard[i].1), (i, expected));
            let state = if i < sent {
                State::Sent
            } else {
                State::NotSent
            };
            assert_eq!(states(&told, step.input), [State::Queued, state]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn quick_taps_stop_at_once_when_another_app_comes() {
    let web = Front::App("com.example.web".into());
    for keep_out in [vec![], vec!["com.example.web".to_owned()]] {
        let phone = phone();
        let control = start(&phone);
        telling(&phone);
        let batch = Batch {
            keep_out,
            ..many_points(&phone, &control, 12).await
        };
        let is_kept_out = !batch.keep_out.is_empty();
        let mut events = control.events();
        let run = tokio::spawn({
            let control = control.clone();
            async move { control.batch(batch).await }
        });
        while lifts(&phone) < 7 {
            sleep(Duration::from_millis(5)).await;
        }
        switch_to(&phone, web.clone());
        let report = run.await.unwrap();
        assert_eq!(taps(&phone), 7);
        let stopped = report.stopped.unwrap();
        let reason = stopped.report.reason.unwrap();
        assert_eq!(
            matches!(reason, Reason::KeptOut(_)),
            is_kept_out,
            "{reason}"
        );
        // Every tap is accounted for, and only the last ones are uncertain.
        assert!(report.done.len() >= 7 - Limits::default().quick_taps);
        let uncertain = match stopped.report.outcome {
            Outcome::Unknown => 1 + stopped.more_sent,
            _ => 0,
        };
        assert_eq!(report.done.len() + uncertain, 7);
        let told = told(&mut events).await;
        assert_eq!(changes(&told).len(), 1);
        let written = serde_json::to_string(&changes(&told)[0]).unwrap();
        assert!(
            written.contains("app.changed") && !written.contains("web"),
            "{written}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_is_told_once() {
    let phone = phone();
    let control = start(&phone);
    control.front().await.unwrap();
    let mut events = control.events();
    at(&phone).front_lost = true;
    assert!(control.front().await.is_err());
    control.front().await.unwrap();
    let told = told(&mut events).await;
    let kinds: Vec<_> = told.iter().map(|e| (e.kind, e.state)).collect();
    assert_eq!(kinds, [(EventKind::Lost, None)]);
    // Silence counts too.
    at(&phone).front_delay = Duration::from_secs(60);
    assert!(control.front().await.is_err());
    assert!(control.front().await.is_err());
    let told = self::told(&mut events).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].kind, EventKind::Lost);
}

#[tokio::test(start_paused = true)]
async fn presses_of_home_in_a_row_never_open_the_app_switcher() {
    let phone = phone();
    at(&phone).front_delay = Duration::ZERO;
    let control = start(&phone);
    for go in [Go::Home, Go::Home] {
        let report = control.go(go, vec![]).await;
        assert_eq!((report.reason, report.front), (None, Some(Front::Home)));
        assert!(!at(&phone).switcher);
    }
    // Its own two presses are the only ones that count together.
    control.go(Go::Recents, vec![]).await;
    assert!(at(&phone).switcher);
    let p = at(&phone);
    let presses: Vec<_> = p.events.iter().zip(&p.times).collect();
    assert_eq!(presses.len(), 8);
    for i in [2, 4] {
        assert!(*presses[i].1 - *presses[i - 1].1 >= Duration::from_millis(600));
    }
}

#[tokio::test(start_paused = true)]
async fn a_moving_screen_is_shown_when_the_phone_tells_of_every_app() {
    let away: Then = |p| p.front = Front::App("com.example.bank".into());
    let away_and_back: Then = |p| {
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::App("com.example.bank".into()));
        tell(heard, p.front.clone());
    };
    let silent: Then = |p| p.heard = None;
    for (then, is_shown) in [
        (None, true),
        (Some(away), false),
        (Some(away_and_back), true),
        (Some(silent), false),
    ] {
        let phone = phone();
        telling(&phone);
        let moving = Scene {
            is_still: false,
            changed: None,
            ..Scene::default()
        };
        at(&phone).stream = Some(Arc::new(watch::Sender::new(moving)));
        at(&phone).before_picture = then;
        let control = start(&phone);
        let batch = Batch {
            keep_out: vec!["com.example.bank".into()],
            show: false,
            ..steps([Step::Capture])
        };
        let started = Instant::now();
        let report = control.batch(batch).await;
        assert_eq!(report.stopped.is_none(), is_shown, "{:?}", report.stopped);
        assert_eq!(report.done.iter().any(|r| r.capture.is_some()), is_shown);
        // Never one from around the news.
        let is_back = then.is_some() && is_shown;
        assert_eq!(at(&phone).captures, if is_back { 2 } else { 1 });
        assert!(started.elapsed() >= Duration::from_secs(1) || !is_shown);
    }
}

#[tokio::test(start_paused = true)]
async fn a_slow_phone_still_shows_where_the_batch_ended() {
    for step in [Step::Open(launch(APP)), Step::Go(Go::Home)] {
        for tells in [false, true] {
            for delay in [50, 500, 1000, 1500, 2300] {
                let phone = phone();
                at(&phone).readable = false;
                at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
                at(&phone).front_delay = Duration::from_millis(delay);
                at(&phone).picture_delay = Duration::from_millis(800);
                if tells {
                    telling(&phone);
                }
                let batch = Batch {
                    keep_out: vec!["com.example.bank".into()],
                    ..steps([step.clone()])
                };
                let started = Instant::now();
                let report = start(&phone).batch(batch).await;
                assert_eq!(report.stopped, None, "{step:?} {delay}");
                assert_eq!(report.not_shown, None, "{step:?} {delay}");
                assert!(report.capture.is_some(), "{step:?} {delay}");
                assert!(started.elapsed() < Duration::from_secs(30));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_batch_says_why_nothing_is_shown() {
    let bank = || Front::App("com.example.bank".into());
    let moving = Scene {
        is_still: false,
        changed: None,
        ..Scene::default()
    };
    let to_bank: Then = |p| p.front = Front::App("com.example.bank".into());
    for (scene, then, reason) in [
        (moving, None, Reason::ScreenMoved),
        (STILL, Some(to_bank), Reason::KeptOut(bank())),
    ] {
        let phone = phone();
        at(&phone).readable = false;
        at(&phone).stream = Some(Arc::new(watch::Sender::new(scene)));
        at(&phone).before_picture = then;
        let batch = Batch {
            keep_out: vec!["com.example.bank".into()],
            ..steps([Step::Pause(Duration::from_millis(1))])
        };
        let report = start(&phone).batch(batch).await;
        assert_eq!(report.stopped, None);
        assert!(report.capture.is_none() && report.screen.is_none());
        assert_eq!(report.not_shown, Some(reason));
    }
}

/// Small parts of the Home Screen can go on moving, so only news can tell that no other app
/// came. Right after connecting there is none yet.
#[tokio::test(start_paused = true)]
async fn the_first_picture_waits_for_the_first_news() {
    let moving = Scene {
        is_still: false,
        ..STILL
    };
    let picture = async |after: Option<u64>, then: Option<Then>| {
        let phone = phone();
        at(&phone).front = Front::Home;
        at(&phone).stream = Some(Arc::new(watch::Sender::new(moving)));
        at(&phone).before_picture = then;
        match after {
            Some(after) => telling_after(&phone, Duration::from_millis(after)),
            None => at(&phone).heard = Some(Publisher::default()),
        }
        let control = start(&phone).keeping_out(vec!["com.example.bank".into()]);
        let front = control.front().await.unwrap();
        let started = Instant::now();
        let shot = control.capture_of(front).await;
        (shot.map(|_| ()), started.elapsed())
    };
    for after in [0, 500, 1500, 3000, 5000] {
        let (shot, took) = picture(Some(after), None).await;
        assert_eq!(shot, Ok(()), "{after}");
        assert!(
            took < Duration::from_millis(after + 5000),
            "{after} {took:?}"
        );
    }
    // An app that comes meanwhile is still noticed.
    let to_bank: Then = |p| p.front = Front::App("com.example.bank".into());
    assert!(picture(Some(3000), Some(to_bank)).await.0.is_err());
    // And without any news, it still ends.
    let (shot, took) = picture(None, None).await;
    assert_eq!(shot, Err(Reason::ScreenMoved));
    assert!(took < Duration::from_secs(12), "{took:?}");
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_comes_before_the_news_is_enough() {
    let run = async |tells: bool| {
        let phone = phone();
        at(&phone).front_delay = Duration::from_millis(500);
        if tells {
            telling(&phone);
        }
        let control = start(&phone);
        look(&control).await;
        let batch = many_points(&phone, &control, 9).await;
        let started = Instant::now();
        assert_eq!(control.batch(batch).await.stopped, None);
        let batch = started.elapsed();
        let mut single = Duration::ZERO;
        for _ in 0..4 {
            let seen = Some(control.capture().await.unwrap().id);
            let started = Instant::now();
            let report = control.tap(Tap { seen, ..middle() }).await;
            assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
            single += started.elapsed();
        }
        (batch, single)
    };
    let (asked, told) = (run(false).await, run(true).await);
    let more = Duration::from_millis(50);
    assert!(told.0 <= asked.0 + more, "{told:?} {asked:?}");
    assert!(told.1 <= asked.1 + more, "{told:?} {asked:?}");
}

#[tokio::test(start_paused = true)]
async fn late_news_never_makes_an_input_into_another_app_look_right() {
    // The answers are no faster. Right after connecting, both are that slow at once.
    for late in [0, 300, 500, 900, 1100, 1400, 1700] {
        let phone = phone();
        telling_late(&phone, Duration::from_millis(late));
        at(&phone).front_delay = Duration::from_millis(1500);
        let (typing, _) = typing_told(&phone).await;
        let before = key_downs(&phone).len();
        at(&phone).front = Front::Home;
        let report = typing.await.unwrap();
        assert_eq!(report.outcome, Outcome::Unknown, "{late}");
        let more = key_downs(&phone).len() - before;
        assert!(more <= Limits::default().unproven_keys, "{late}: {more}");
        assert!(held_keys(&phone).is_empty());

        // Another app comes with the third of twelve taps.
        let phone = self::phone();
        let control = start(&phone);
        telling_late(&phone, Duration::from_millis(late));
        at(&phone).after_touches = Some((3, |p| p.front = Front::Home));
        let batch = many_points(&phone, &control, 12).await;
        let report = control.batch(batch).await;
        assert!(taps(&phone) <= 3 + Limits::default().quick_taps, "{late}");
        let stopped = report.stopped.unwrap();
        // The third one opened it. None of those after it counts as sent.
        assert!(report.done.len() <= 3, "{late}: {}", report.done.len());
        match stopped.report.outcome {
            Outcome::Unknown => {}
            // An answer came before the fourth.
            Outcome::NotSent => {
                assert_eq!((taps(&phone), report.done.len()), (3, 3), "{late}");
                assert_eq!(report.done[2].front_changed, Some(true), "{late}");
            }
            Outcome::Sent => panic!("{late}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn after_a_while_letters_need_only_the_news() {
    // With a sign of life every 20 ms.
    for late in [0, 300, 700, 900] {
        let phone = phone();
        telling_late(&phone, Duration::from_millis(late));
        at(&phone).front_delay = Duration::from_millis(1500);
        let control = start(&phone);
        at(&phone).elements = field();
        let first = control.type_text(typing("a")).await;
        assert_eq!(first.outcome, Outcome::Sent);
        sleep(Limits::default().news_warm).await;
        at(&phone).events.clear();
        let (typing, _) = typing_on(&phone, control).await;
        sleep(Duration::from_secs(2)).await;
        let asked = at(&phone).questions;
        sleep(Duration::from_secs(2)).await;
        assert_eq!(at(&phone).questions, asked, "{late}");
        let before = key_downs(&phone).len();
        at(&phone).front = Front::Home;
        let report = typing.await.unwrap();
        assert_eq!(report.outcome, Outcome::Unknown, "{late}");
        let more = key_downs(&phone).len() - before;
        assert!(more <= Limits::default().unproven_keys, "{late}: {more}");
        assert!(held_keys(&phone).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn during_a_long_text_the_phone_is_asked_now_and_then_although_it_tells_by_itself() {
    let phone = phone();
    // It leaves out the change.
    telling_late(&phone, Duration::from_secs(600));
    at(&phone).front_delay = Duration::from_millis(1100);
    let control = start(&phone);
    at(&phone).elements = field();
    control.type_text(typing("a")).await;
    sleep(Limits::default().news_warm).await;
    at(&phone).events.clear();
    let text = "가나다라마바사아자차카타파하".repeat(20);
    let typing = tokio::spawn(async move { control.type_text(typing(&text)).await });
    while key_downs(&phone).len() < 100 {
        sleep(Duration::from_millis(5)).await;
    }
    at(&phone).front = Front::Home;
    let gone = Instant::now();
    let report = typing.await.unwrap();
    assert_eq!(report.outcome, Outcome::Unknown);
    let most = Limits::default().recheck_news + Duration::from_millis(1300);
    assert!(*key_downs(&phone).last().unwrap() <= gone + most);
}

const BANK: &str = "com.example.bank";

#[tokio::test(start_paused = true)]
async fn what_the_caller_gets_to_see_is_asked_from_the_phone() {
    for late in [0, 400, 700, 1700] {
        // In ms, with the reading from 1500 to 1800.
        for came in [0, 800, 1200, 1450, 1600, 1750] {
            for in_batch in [false, true] {
                let phone = phone();
                at(&phone).front_delay = Duration::from_millis(50);
                let control = start(&phone);
                telling_late(&phone, Duration::from_millis(late));
                sleep(Duration::from_secs(6)).await;
                at(&phone).read_delay = Duration::from_millis(300);
                let p = phone.clone();
                tokio::spawn(async move {
                    sleep(Duration::from_millis(came)).await;
                    at(&p).front = Front::App(BANK.into());
                });
                sleep(Duration::from_millis(1500)).await;
                let case = format!("{late} {came} {in_batch}");
                if in_batch {
                    let batch = Batch {
                        keep_out: vec![BANK.into()],
                        expect: None,
                        ..steps([Step::Pause(Duration::ZERO)])
                    };
                    let report = control.batch(batch).await;
                    assert!(
                        report.screen.is_none() && report.capture.is_none(),
                        "{case}"
                    );
                } else {
                    let read = control.read_tree(keep_out(BANK)).await;
                    assert!(matches!(read, Err(Unread::Refused(_))), "{case}");
                }
                let front = control.front().await;
                assert_eq!(front, Ok(Front::App(BANK.into())), "{case}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_is_behind_the_news_is_asked_again() {
    let phone = phone();
    let control = start(&phone);
    assert_eq!(control.front().await, Ok(here_front()));
    // The list still has the app from before for a moment.
    let bank = Front::App(BANK.into());
    let heard = Publisher::default();
    tell(&heard, bank.clone());
    at(&phone).heard = Some(heard);
    let p = phone.clone();
    tokio::spawn(async move {
        sleep(Duration::from_millis(50)).await;
        at(&p).front = Front::App(BANK.into());
    });
    assert_eq!(control.front().await, Ok(bank));
    // They still differ after a while.
    let phone = self::phone();
    let control = start(&phone);
    assert_eq!(control.front().await, Ok(here_front()));
    telling_as(&phone, Front::App(BANK.into()));
    assert!(matches!(control.front().await, Ok(Front::Unclear(_))));
}

#[tokio::test(start_paused = true)]
async fn a_tap_into_another_app_is_never_reported_as_the_app_from_before() {
    for late in [0, 900, 1100, 1400, 1700] {
        for delay in [50, 500, 1500] {
            let phone = phone();
            at(&phone).front_delay = Duration::from_millis(delay);
            telling_late(&phone, Duration::from_millis(late));
            at(&phone).front_after_touch = Some(Front::App("com.example.bank".into()));
            let control = start(&phone);
            look(&control).await;
            let batch = Batch {
                keep_out: vec!["com.example.bank".into()],
                show: false,
                ..steps([point()])
            };
            let report = control.batch(batch).await;
            let stopped = report.stopped.map(|s| s.report);
            let last = stopped.as_ref().or(report.done.last()).unwrap();
            let is_told =
                last.front_changed == Some(true) || matches!(last.reason, Some(Reason::KeptOut(_)));
            assert!(is_told, "{late} {delay}: {last:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_screen_that_only_seems_still_does_not_make_old_news_true() {
    for (flickers, most) in [(true, 0), (false, 1)] {
        let phone = phone();
        at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
        at(&phone).flickers = flickers;
        telling_late(&phone, Duration::from_millis(1700));
        let control = start(&phone);
        look(&control).await;
        assert_eq!(control.tap(middle()).await.outcome, Outcome::Sent);
        sleep(Duration::from_secs(5)).await;
        look(&control).await;
        let before = taps(&phone);
        // Nothing on the screen shows this, and the news is on its way.
        at(&phone).front = Front::Home;
        let report = control.tap(middle()).await;
        assert_eq!(taps(&phone) - before, most);
        if flickers {
            assert_eq!(report.outcome, Outcome::NotSent);
            assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn late_news_never_lets_a_picture_of_another_app_out() {
    for late in [0, 300, 500, 1000, 1700] {
        for (is_moving, flickers) in [(true, false), (false, false), (false, true)] {
            let phone = phone();
            telling_late(&phone, Duration::from_millis(late));
            at(&phone).flickers = flickers;
            // Another app comes without a change on screen only where it flickers.
            let scene = Scene {
                is_still: !is_moving,
                changed: None,
                ..Scene::default()
            };
            at(&phone).stream = Some(Arc::new(watch::Sender::new(scene)));
            at(&phone).before_picture = Some(|p| {
                p.front = Front::App("com.example.bank".into());
                if !p.flickers {
                    flash(p, Duration::ZERO);
                }
            });
            let batch = Batch {
                keep_out: vec!["com.example.bank".into()],
                show: false,
                ..steps([Step::Capture])
            };
            let report = start(&phone).batch(batch).await;
            assert!(report.done.iter().all(|r| r.capture.is_none()), "{late}");
            assert!(report.stopped.is_some(), "{late}");
        }
    }
}

// --- Tapping what was just read ----------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_front_change_cannot_hide_a_failed_stop_and_start_another_result_scan() {
    let phone = watched();
    let control = start(&phone);
    at(&phone).during_tree = Some(|p| {
        tree_of(p).has_ended = false;
        p.front = Front::Home;
        flicker(p);
    });
    at(&phone).during_second_tree = Some(|p| tree_of(p).has_ended = true);
    let how = Read {
        is_result: true,
        ..keep_out(BANK)
    };
    let first = control.read_tree(how.clone()).await;
    assert_eq!(at(&phone).tree_requests, 1);
    assert_eq!(first.unwrap_err(), Unread::CleanupUnconfirmed);
    let next = control.read_tree(how).await.unwrap();
    assert!(next.warnings.is_empty());
    assert_eq!(at(&phone).tree_requests, 2);
}

#[tokio::test(start_paused = true)]
async fn a_failed_stop_cannot_supply_a_screen_id_or_trigger_another_result_scan() {
    let phone = watched();
    let control = start(&phone);
    at(&phone).during_tree = Some(|p| {
        tree_of(p).has_ended = false;
        flicker(p);
    });
    let how = Read {
        is_result: true,
        ..Read::default()
    };
    let tree = control.read_tree(how).await.unwrap();
    assert!(tree.warnings.contains(&"cleanup_unconfirmed"));
    assert_eq!(at(&phone).tree_requests, 1);
    tree_of(&mut at(&phone)).has_ended = true;
    let tap = TapRead {
        seen: Some(tree.screen_id),
        ..reading()
    };
    let report = control.tap_read(tap, first).await;
    assert_eq!(
        (report.outcome, report.reason),
        (Outcome::NotSent, Some(Reason::OldMark))
    );
    assert_eq!(at(&phone).tree_requests, 1);
    assert_eq!(taps(&phone), 0);
}

#[tokio::test(start_paused = true)]
async fn after_a_reading_without_an_end_a_new_connection_reads_again_once() {
    let phone = phone();
    at(&phone).endless = 1;
    let control = start(&phone);
    let tree = control.read_tree(Read::default()).await.unwrap();
    assert!(!tree.elements.is_empty());
    let report = control.tap_read(reading(), first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    assert_eq!(at(&phone).connected_at.len(), 2);
    // The new connection does not help either.
    at(&phone).endless = 2;
    sleep(Duration::from_secs(60)).await;
    let stuck = async || control.read_tree(Read::default()).await.map(drop);
    for expected in [Ok(()), Ok(()), Err(Unread::CleanupUnconfirmed)] {
        assert_eq!(stuck().await, expected);
        assert!(at(&phone).connected_at.len() <= 3);
    }
    // It is only tried again after a while.
    sleep(Duration::from_secs(60)).await;
    assert_eq!(stuck().await, Ok(()));
    assert_eq!(at(&phone).connected_at.len(), 4);
}

#[tokio::test(start_paused = true)]
async fn there_is_no_new_connection_for_a_reading_while_a_finger_may_be_down() {
    let phone = phone();
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    at(&phone).deaf = true;
    assert!(!control.stop().await);
    task.await.unwrap();
    at(&phone).is_stuck = true;
    let how = Read::default;
    let refused = control.read_tree(how()).await;
    assert_eq!(refused.unwrap_err(), Unread::CleanupUnconfirmed);
    assert_eq!(at(&phone).connected_at.len(), 1);
    // Lifted first, and only then replaced.
    at(&phone).deaf = false;
    sleep(Duration::from_secs(5)).await;
    assert_eq!(at(&phone).events.last(), Some(&Event::Up));
    control.read_tree(how()).await.unwrap();
    assert_eq!(at(&phone).connected_at.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn what_rests_on_a_picture_keeps_its_connection() {
    let phone = phone();
    let control = start(&phone);
    let shot = control.capture().await.unwrap();
    at(&phone).is_stuck = true;
    let tap = Tap {
        seen: Some(shot.id),
        ..middle()
    };
    let report = control.tap(tap).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    assert_eq!(at(&phone).connected_at.len(), 1);
}

fn reading() -> TapRead {
    TapRead {
        how: Read::default(),
        seen: None,
        expect: here(),
        press: Press::Once,
        wait: Wait::Sent,
    }
}

fn first(tree: &Tree) -> Result<String, String> {
    Ok(tree.elements[0].id.clone())
}

#[tokio::test(start_paused = true)]
async fn an_element_that_was_just_read_can_be_tapped_without_a_capture() {
    for expect in [here(), None] {
        let phone = phone();
        at(&phone).covered = None;
        tree_of(&mut at(&phone)).elements[0].name = Some("사진".into());
        let control = start(&phone);
        let tap = TapRead {
            expect,
            ..reading()
        };
        let report = control.tap_read(tap, first).await;
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        assert_eq!(report.basis, Some(Basis::Tree));
        assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
        assert_eq!(at(&phone).trees_read, 1);
        assert_eq!(at(&phone).captures, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_is_tapped_unless_the_reading_shows_where() {
    type Case = (fn(&mut RawTree), fn(&Reason) -> bool);
    let cases: [Case; 10] = [
        // Control Center, while the app below still counts as in front.
        (
            |t| t.app_name = Some(" ".into()),
            |r| *r == Reason::CoveredBySystem,
        ),
        (|t| t.app_name = None, |r| *r == Reason::CoveredBySystem),
        (
            |t| t.app_name = Some("\u{200b}\u{200d}".into()),
            |r| *r == Reason::CoveredBySystem,
        ),
        // The next reading would not work.
        (
            |t| t.has_ended = false,
            |r| matches!(r, Reason::NoScreen(_)),
        ),
        (
            |t| t.orientation = None,
            |r| *r == Reason::OrientationUnknown,
        ),
        (
            |t| t.orientation = Some(Orientation::UpsideDown),
            |r| *r == Reason::OrientationUnknown,
        ),
        (
            |t| t.orientation = Some(Orientation::LandscapeLeft),
            |r| *r == Reason::Landscape,
        ),
        (
            |t| t.orientation = Some(Orientation::LandscapeRight),
            |r| *r == Reason::Landscape,
        ),
        (
            |t| t.elements[0].traits = Some(1 | 1 << 8),
            |r| *r == Reason::Disabled,
        ),
        (
            |t| t.elements[0].frame = Some([0.0, 900.0, 10.0, 10.0]),
            |r| *r == Reason::OffScreen,
        ),
    ];
    for (i, (change, is_right)) in cases.into_iter().enumerate() {
        let phone = phone();
        if let Ok(tree) = &mut at(&phone).tree {
            change(tree);
        }
        let report = start(&phone).tap_read(reading(), first).await;
        assert_not_sent(&report, &phone);
        assert!(is_right(report.reason.as_ref().unwrap()), "{i}: {report:?}");
    }
    for (picked, why) in [
        (Err("two have that name".to_owned()), "two have that name"),
        (Ok("e9".to_owned()), "no element is called e9"),
    ] {
        let phone = phone();
        let report = start(&phone)
            .tap_read(reading(), move |_| picked.clone())
            .await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::NotPicked(why.into())));
    }
}

#[tokio::test(start_paused = true)]
async fn another_app_is_neither_picked_from_nor_tapped() {
    let phone = phone();
    // It comes while the screen is read, so nobody knows which of them was read.
    at(&phone).during_tree = Some(|p| p.front = Front::App(WEB.into()));
    let control = start(&phone);
    let report = control.tap_read(reading(), |_| panic!()).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::Moved));
    let report = control.tap_read(reading(), |_| panic!()).await;
    assert_not_sent(&report, &phone);
    assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
    at(&phone).front = Front::App(APP.into());
    let kept_out = TapRead {
        how: keep_out(APP),
        ..reading()
    };
    let report = control.tap_read(kept_out, |_| panic!()).await;
    assert_not_sent(&report, &phone);
    assert!(matches!(report.reason, Some(Reason::KeptOut(_))));
    at(&phone).front = Front::Locked;
    let report = control.tap_read(reading(), |_| panic!()).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::NotInFront(Front::Locked)));
}

/// A phone with one slider in the middle of its way.
fn with_slider() -> Shared {
    let phone = phone();
    tree_of(&mut at(&phone)).elements[0] = RawElement {
        value: Some("50%".into()),
        frame: Some([50.0, 380.0, 300.0, 40.0]),
        traits: Some(1 << 12),
        ..RawElement::default()
    };
    phone
}

fn sliding(keep_out: Vec<String>) -> SlideRead {
    SlideRead {
        how: Read {
            keep_out,
            ..Read::default()
        },
        expect: here(),
        to: 90.0,
    }
}

#[tokio::test(start_paused = true)]
async fn a_slider_is_not_touched_when_another_app_came_during_the_reading() {
    for (tells, kept_out) in [(false, false), (false, true), (true, false), (true, true)] {
        let phone = with_slider();
        if tells {
            telling(&phone);
        }
        at(&phone).during_tree = Some(|p| {
            let web = Front::App(WEB.into());
            p.front = web.clone();
            if let Some(heard) = &p.heard {
                tell(heard, web);
            }
        });
        let keep_out = if kept_out { vec![WEB.into()] } else { vec![] };
        let control = start(&phone);
        let report = control.slide_read(sliding(keep_out), |_| panic!()).await;
        assert_not_sent(&report, &phone);
    }
}

#[tokio::test(start_paused = true)]
async fn a_slider_is_let_go_at_once_when_another_app_comes() {
    let phone = with_slider();
    telling(&phone);
    let control = start(&phone);
    let slide = tokio::spawn(async move { control.slide_read(sliding(vec![]), first).await });
    while at(&phone).events.len() < 10 {
        sleep(Duration::from_millis(1)).await;
    }
    let gone = switch_to(&phone, Front::Home);
    let report = slide.await.unwrap();
    // Nothing but the lifting came after it.
    assert_eq!(at(&phone).events.len(), 11);
    assert_eq!(at(&phone).events.last(), Some(&Event::Up));
    assert_eq!(at(&phone).times.last(), Some(&gone));
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(matches!(report.reason, Some(Reason::WrongApp { .. })));
}

#[tokio::test(start_paused = true)]
async fn after_an_unknown_input_somebody_has_to_read_the_screen_first() {
    let phone = phone();
    let control = start(&phone);
    let long = TapRead {
        press: Press::Long(Duration::from_secs(9)),
        ..reading()
    };
    // Nobody got the result.
    let left = tokio::time::timeout(Duration::from_secs(4), control.tap_read(long, first)).await;
    assert!(left.is_err());
    sleep(Duration::from_millis(100)).await;
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    let next = control.tap_read(reading(), |_| panic!()).await;
    assert_eq!(next.reason, Some(Reason::LookFirst));
    // Elements are missing, so this does not show enough.
    let whole = at(&phone).tree.clone();
    if let Ok(tree) = &mut at(&phone).tree {
        tree.has_gaps = true;
    }
    control.read_tree(Read::default()).await.unwrap();
    let next = control.tap_read(reading(), |_| panic!()).await;
    assert_eq!(next.reason, Some(Reason::LookFirst));
    at(&phone).tree = whole;
    // Nobody was shown the rest.
    let part = Read {
        is_part: true,
        ..Read::default()
    };
    control.read_tree(part).await.unwrap();
    let next = control.tap_read(reading(), |_| panic!()).await;
    assert_eq!(next.reason, Some(Reason::LookFirst));
    control.read_tree(Read::default()).await.unwrap();
    let next = control.tap_read(reading(), first).await;
    assert_eq!(next.outcome, Outcome::Sent, "{:?}", next.reason);
}

async fn swiped(control: &Control, seen: &str) -> Report {
    let swipe = SwipeRead {
        how: Read::default(),
        seen: seen.into(),
        direction: Direction::Down,
        wait: Wait::Drawn,
    };
    control.swipe_read(swipe).await
}

#[tokio::test(start_paused = true)]
async fn a_swipe_goes_out_once_for_each_reading() {
    let phone = phone();
    let control = start(&phone);
    let first_one = control.read_tree(Read::default()).await.unwrap().screen_id;
    let second = control.read_tree(Read::default()).await.unwrap().screen_id;
    let report = swiped(&control, &first_one).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    assert_eq!(report.basis, Some(Basis::Tree));
    assert_eq!(at(&phone).events.last(), Some(&Event::Up));
    let count = at(&phone).events.len();
    // Both were read before it.
    for used in [first_one, second] {
        assert_eq!(
            swiped(&control, &used).await.reason,
            Some(Reason::UsedScreen)
        );
    }
    // A tap counts as well.
    let next = control.read_tree(Read::default()).await.unwrap().screen_id;
    let tap = control.tap_read(reading(), first).await;
    assert_eq!(tap.outcome, Outcome::Sent, "{:?}", tap.reason);
    assert_eq!(
        swiped(&control, &next).await.reason,
        Some(Reason::UsedScreen)
    );
    assert_eq!(at(&phone).events.len(), count + 2);
}

#[tokio::test(start_paused = true)]
async fn a_swipe_begins_only_where_it_may() {
    let swipe = |seen: String, direction| SwipeRead {
        how: Read::default(),
        seen,
        direction,
        wait: Wait::Drawn,
    };
    for (direction, tried) in [
        (Direction::Down, [0.70, 0.66, 0.62, 0.58]),
        (Direction::Up, [0.35, 0.39, 0.43, 0.47]),
    ] {
        let phone = phone();
        let control = start(&phone);
        let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
        let asked = Arc::new(Mutex::new(Vec::new()));
        let ask = |last: bool| {
            let asked = asked.clone();
            move |_: &Tree, point: Point| {
                let mut asked = asked.lock().unwrap();
                asked.push(point.y());
                last && asked.len() == 4
            }
        };
        let none = control
            .swipe_read_from(swipe(seen.clone(), direction), ask(false))
            .await;
        assert!(matches!(none.reason, Some(Reason::NotPicked(_))));
        assert_not_sent(&none, &phone);
        assert!(at(&phone).events.is_empty());
        let is_about = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let all = std::mem::take(&mut *asked.lock().unwrap());
        assert!(
            all.iter().zip(tried).all(|(a, b)| is_about(*a, b)),
            "{all:?}"
        );
        assert_eq!(all.len(), tried.len());
        // Nothing went out, so the reading still counts.
        let sent = control
            .swipe_read_from(swipe(seen, direction), ask(true))
            .await;
        assert_eq!(sent.outcome, Outcome::Sent, "{:?}", sent.reason);
        assert!(is_about(at(&phone).finger.y(), tried[3]));
    }
}

#[tokio::test(start_paused = true)]
async fn what_was_read_shortly_before_a_swipe_is_read_only_once_more() {
    let same: Then = |_| {};
    // The caller did not get this value.
    let withheld: Then = |p| tree_of(p).elements[0].value = Some("hunter33".into());
    for (name, wait, change, readings) in [
        ("recent", 5, same, 1),
        ("old", 11, same, 2),
        ("something else that is withheld", 5, withheld, 2),
    ] {
        let phone = phone();
        at(&phone).stream = None;
        {
            let mut phone = at(&phone);
            let first = &mut tree_of(&mut phone).elements[0];
            first.name = Some("암호".into());
            first.value = Some("hunter22".into());
            // A field for a password.
            first.traits = Some(1 << 24);
        }
        let control = start(&phone);
        let seen = control.read_tree(Read::default()).await.unwrap();
        assert_eq!(seen.elements[0].value_status, tree::ValueStatus::Withheld);
        sleep(Duration::from_secs(wait)).await;
        change(&mut at(&phone));
        let before = at(&phone).trees_read;
        let report = swiped(&control, &seen.screen_id).await;
        assert_eq!(report.outcome, Outcome::Sent, "{name} {:?}", report.reason);
        assert_eq!(at(&phone).trees_read - before, readings, "{name}");
        let now = control.read_tree(Read::default()).await.unwrap();
        let status = now.elements[0].value_status;
        assert_eq!(status, tree::ValueStatus::Withheld, "{name}");
    }
    // The new reading is not good enough when the screen moved after it. A stream that broke
    // says nothing, so two readings count only when both are recent.
    let breaks_off: Then = |p| p.stream = Some(Arc::new(watch::Sender::new(STILL)));
    let ends: Then = |p| p.stream = None;
    for (name, wait, then, readings) in [
        ("moved", 5, flicker as Then, 2),
        ("a new stream", 5, breaks_off, 1),
        ("a new stream", 11, breaks_off, 2),
        ("no stream", 5, ends, 1),
        ("no stream", 11, ends, 2),
    ] {
        let phone = watched();
        let control = start(&phone);
        let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
        sleep(Duration::from_secs(wait)).await;
        let before = at(&phone).trees_read;
        at(&phone).at_arm = [then].into();
        let report = swiped(&control, &seen).await;
        assert_eq!(report.outcome, Outcome::Sent, "{name} {:?}", report.reason);
        let read = at(&phone).trees_read - before;
        assert_eq!(read, readings, "{name} after {wait} s");
    }
    // The stream ended after the caller had read, and the screen is another one.
    let ended = watched();
    let control = start(&ended);
    let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
    ends(&mut at(&ended));
    tree_of(&mut at(&ended)).elements[0].name = Some("삭제".into());
    let report = swiped(&control, &seen).await;
    assert_eq!(report.reason, Some(Reason::Moved));
    assert_not_sent(&report, &ended);
    // Another app says the same.
    let phone = phone();
    at(&phone).stream = None;
    let control = start(&phone);
    let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
    at(&phone).front = other_app();
    let report = swiped(&control, &seen).await;
    assert_ne!(report.outcome, Outcome::Sent);
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_swipe_is_refused_when_the_reading_does_not_show_the_same_app() {
    let changes: [(Then, Reason); 5] = [
        (
            |p| tree_of(p).elements[0].name = Some("삭제".into()),
            Reason::Moved,
        ),
        (|p| tree_of(p).has_gaps = true, Reason::Incomplete),
        (|p| tree_of(p).elements.clear(), Reason::Incomplete),
        (
            |p| tree_of(p).app_name = Some(" ".into()),
            Reason::CoveredBySystem,
        ),
        (|p| tree_of(p).app_name = None, Reason::CoveredBySystem),
    ];
    for (change, reason) in changes {
        let phone = phone();
        let control = start(&phone);
        let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
        change(&mut at(&phone));
        let report = swiped(&control, &seen).await;
        assert_eq!(report.reason, Some(reason));
        assert_not_sent(&report, &phone);
    }
    // It lay on its side already.
    for (orientation, reason) in [
        (None, Reason::OrientationUnknown),
        (Some(Orientation::UpsideDown), Reason::OrientationUnknown),
        (Some(Orientation::LandscapeLeft), Reason::Landscape),
        (Some(Orientation::LandscapeRight), Reason::Landscape),
    ] {
        let phone = phone();
        tree_of(&mut at(&phone)).orientation = orientation;
        let control = start(&phone);
        let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
        assert_eq!(swiped(&control, &seen).await.reason, Some(reason));
        assert!(at(&phone).events.is_empty());
    }
}

/// The tree of a phone, which has one element from the start.
fn tree_of(phone: &mut Phone) -> &mut RawTree {
    phone.tree.as_mut().unwrap()
}

fn add(phone: &mut Phone, name: &str, frame: [f64; 4]) {
    let new = RawElement {
        name: Some(name.into()),
        value: Some("하나".into()),
        frame: Some(frame),
        traits: Some(1 << 6),
        ..RawElement::default()
    };
    tree_of(phone).elements.push(new);
}

const TOP: [f64; 4] = [0.0, 0.0, 400.0, 20.0];

/// The screen moves for a moment, now.
fn flicker(phone: &mut Phone) {
    let scene = Scene {
        is_still: true,
        changed: Some(Instant::now()),
        ..Scene::default()
    };
    phone.stream.as_ref().unwrap().send_replace(scene);
}

fn watched() -> Shared {
    let phone = phone();
    let still = Scene {
        is_still: true,
        changed: None,
        ..Scene::default()
    };
    at(&phone).stream = Some(Arc::new(watch::Sender::new(still)));
    at(&phone).read_delay = Duration::from_secs(1);
    // Nothing that is always read twice.
    tree_of(&mut at(&phone)).elements[0].name = Some("사진".into());
    phone
}

#[tokio::test(start_paused = true)]
async fn focus_checks_the_second_reading_without_arming_a_touch() {
    for turns in [false, true] {
        let phone = watched();
        tree_of(&mut at(&phone)).elements[0].handle = Some(vec![7; 20]);
        if turns {
            at(&phone).during_second_tree =
                Some(|p| tree_of(p).orientation = Some(Orientation::LandscapeRight));
        }
        let report = start(&phone).focus_read(reading(), first).await;
        let state = at(&phone);
        assert_eq!(state.trees_read, 2);
        assert_eq!(state.times_armed, 0);
        assert!(state.events.is_empty());
        if turns {
            assert_eq!(report.outcome, Outcome::NotSent);
            assert_eq!(report.reason, Some(Reason::Landscape));
            assert!(state.focus_requests.is_empty());
        } else {
            assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
            assert_eq!(state.focus_requests, [vec![7; 20]]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_screen_nobody_watched_is_read_again_before_the_tap() {
    let changes: [(Then, Reason); 11] = [
        (
            |p| tree_of(p).elements[0].frame.as_mut().unwrap()[1] += 1.0,
            Reason::Moved,
        ),
        (
            |p| tree_of(p).elements[0].name = Some("삭제".into()),
            Reason::Moved,
        ),
        (
            |p| tree_of(p).elements[0].traits = Some(1 | 1 << 8),
            Reason::Moved,
        ),
        (|p| tree_of(p).elements.clear(), Reason::Incomplete),
        (|p| tree_of(p).has_gaps = true, Reason::Incomplete),
        (
            |p| tree_of(p).app_name = Some(" ".into()),
            Reason::CoveredBySystem,
        ),
        (
            |p| tree_of(p).orientation = Some(Orientation::LandscapeLeft),
            Reason::Landscape,
        ),
        // The same button, but of another dialog.
        (
            |p| tree_of(p).elements[1].name = Some("모두 지울까요?".into()),
            Reason::Moved,
        ),
        (
            |p| tree_of(p).elements[1].value = Some("모두".into()),
            Reason::Moved,
        ),
        (|p| tree_of(p).elements[1].traits = Some(1), Reason::Moved),
        (|p| add(p, "알림", [0.0, 0.0, 400.0, 800.0]), Reason::Moved),
    ];
    for (i, (change, reason)) in changes.into_iter().enumerate() {
        let phone = phone();
        at(&phone).stream = None;
        add(&mut at(&phone), "저장할까요?", TOP);
        at(&phone).at_arm = [change].into();
        let control = start(&phone);
        let report = control.tap_read(reading(), first).await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(reason), "{i}");
        assert_eq!(at(&phone).trees_read, 2);
        // The new screen comes along.
        assert_eq!(
            report.tree.is_some(),
            matches!(report.reason, Some(Reason::Moved | Reason::Landscape)),
            "{i}"
        );
    }
    // Only a clock went on.
    let phone = phone();
    at(&phone).stream = None;
    add(&mut at(&phone), "9:59", TOP);
    at(&phone).at_arm = [(|p| tree_of(p).elements[1].name = Some("10:00".into())) as Then].into();
    let report = start(&phone).tap_read(reading(), first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    assert_eq!(at(&phone).trees_read, 2);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
}

#[tokio::test(start_paused = true)]
async fn a_watched_screen_is_read_again_only_after_a_change() {
    // Getting ready comes after each reading.
    let none: Then = |_| {};
    for (during, after, readings, reason) in [
        (None, vec![], 1, None),
        (Some(flicker as Then), vec![], 2, None),
        (None, vec![flicker as Then], 2, None),
        (None, vec![flicker, flicker], 3, None),
        // It never stays the same after a reading.
        (
            None,
            vec![flicker, flicker, flicker],
            3,
            Some(Reason::Moved),
        ),
        (Some(flicker), vec![none, none, flicker], 2, None),
    ] {
        let phone = watched();
        at(&phone).during_tree = during;
        at(&phone).at_arm = after.into();
        let report = start(&phone).tap_read(reading(), first).await;
        assert_eq!(report.reason, reason);
        assert_eq!(at(&phone).trees_read, readings);
        assert_eq!(at(&phone).events.is_empty(), reason.is_some());
    }
    // What the tap before did, right when this one begins.
    let phone = watched();
    let control = start(&phone);
    control.front().await.unwrap();
    flicker(&mut at(&phone));
    let report = control.tap_read(reading(), first).await;
    assert_eq!(report.reason, None);
    assert_eq!(at(&phone).trees_read, 1);
    // A cursor that blinks, for example, in every reading.
    let phone = watched();
    let blinking = phone.clone();
    tokio::spawn(async move {
        sleep(Duration::from_millis(500)).await;
        loop {
            flicker(&mut at(&blinking));
            sleep(Duration::from_secs(1)).await;
        }
    });
    let report = start(&phone).tap_read(reading(), first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    assert_eq!(at(&phone).trees_read, 3);
}

#[tokio::test(start_paused = true)]
async fn what_has_a_number_or_a_risk_is_read_again_before_the_tap() {
    let named: fn(&mut Phone, &str) = |p, name| tree_of(p).elements[0].name = Some(name.into());
    let question: Then = |p| add(p, "계정을 삭제할까요?", TOP);
    for (name, value, around, readings) in [
        ("사진", None, None, 1),
        ("사진 3장", None, None, 2),
        ("사진", Some("12"), None, 2),
        ("삭제", None, None, 2),
        ("확인", None, None, 2),
        ("사진", None, Some(question), 2),
    ] {
        let phone = watched();
        named(&mut at(&phone), name);
        tree_of(&mut at(&phone)).elements[0].value = value.map(str::to_owned);
        if let Some(around) = around {
            around(&mut at(&phone));
        }
        let report = start(&phone).tap_read(reading(), first).await;
        assert_eq!(report.outcome, Outcome::Sent, "{name} {:?}", report.reason);
        assert_eq!(at(&phone).trees_read, readings, "{name} {value:?}");
    }
    // Another number, and nothing told that the screen changed.
    let of_the_name: Then = |p| tree_of(p).elements[0].name = Some("90달러".into());
    let of_the_value: Then = |p| tree_of(p).elements[0].value = Some("90달러".into());
    for change in [of_the_name, of_the_value] {
        let phone = watched();
        named(&mut at(&phone), "10달러");
        tree_of(&mut at(&phone)).elements[0].value = Some("10달러".into());
        at(&phone).at_arm = [change].into();
        let report = start(&phone).tap_read(reading(), first).await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::Moved));
    }
}

#[tokio::test(start_paused = true)]
async fn a_payment_is_checked_again_after_the_baseline_picture() {
    let (phone, control, how) = monitored_phone(true).await;
    let ms = Duration::from_millis;
    {
        let mut p = at(&phone);
        tree_of(&mut p).elements[0].name = Some("Pay $10".into());
        p.image = still_png();
        p.picture_delay = ms(800);
        // After refusal, protection rules can require another scan to
        // return the new screen. Check the order at capture time instead.
        p.before_picture = Some(|p| assert_eq!(p.trees_read, 1));
    }
    // Two 150 ms scans would both see the old amount if they came before
    // the picture. The phone reports no motion or layout change.
    let later = phone.clone();
    let start = Instant::now();
    tokio::spawn(async move {
        sleep(ms(600)).await;
        tree_of(&mut at(&later)).elements[0].name = Some("Pay $90".into());
    });
    let tap = TapRead {
        how,
        wait: Wait::Seen,
        ..reading()
    };
    let report = control.tap_read(tap, first).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::Moved));
    let p = at(&phone);
    assert_eq!(p.captures, 1);
    assert!(p.pictured[0] >= start + ms(600));
}

/// A watched phone that takes this long for each answer about the app in front, and was
/// tapped by name a while ago.
async fn tapped_before(answers: u64) -> (Shared, Control) {
    let phone = watched();
    at(&phone).flickers = true;
    at(&phone).front_delay = Duration::from_millis(answers);
    let control = start(&phone);
    let report = control.tap_read(reading(), first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    sleep(Duration::from_secs(3)).await;
    (phone, control)
}

/// How many questions one more tap by name takes until the finger goes down.
async fn questions_of_a_tap(phone: &Shared, control: &Control) -> usize {
    let before = at(phone).questions;
    let _ = control.tap_read(reading(), first).await;
    sleep(Duration::from_secs(3)).await;
    // The last one goes out after the tap.
    at(phone).questions - before - 1
}

fn other_app() -> Front {
    Front::App("com.example.bank".into())
}

#[tokio::test(start_paused = true)]
async fn the_answer_at_the_end_of_a_reading_is_enough_for_a_tap_on_what_was_read() {
    // Also where a pulse is on the screen all the time.
    for flickers in [false, true] {
        let (phone, control) = tapped_before(900).await;
        at(&phone).flickers = flickers;
        // One before the reading and one after it.
        assert_eq!(questions_of_a_tap(&phone, &control).await, 2, "{flickers}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_old_answer_is_not_enough_for_a_tap() {
    let slow_to_answer: Then = |p| p.front_delay = Duration::from_millis(1600);
    let slow_to_get_ready: Then = |p| p.arm_delay = Duration::from_millis(150);
    for (name, change) in [("answer", slow_to_answer), ("ready", slow_to_get_ready)] {
        let (phone, control) = tapped_before(900).await;
        change(&mut at(&phone));
        let count = questions_of_a_tap(&phone, &control).await;
        assert!(count > 2, "{name}: {count}");
    }
}

/// Another app comes this long after a tap by name began, and nothing may be tapped.
/// It is answered 0.9 s after each question, and reading takes a second.
async fn nothing_is_tapped_in_another_app(
    phone: &Shared,
    control: &Control,
    after: u64,
    comes: impl FnOnce(&mut Phone) + Send + 'static,
) {
    let sent = at(phone).events.len();
    let tap = TapRead {
        how: Read {
            keep_out: vec!["com.example.bank".into()],
            ..Read::default()
        },
        ..reading()
    };
    let other = phone.clone();
    tokio::spawn(async move {
        sleep(Duration::from_millis(after)).await;
        comes(&mut at(&other));
    });
    let report = control.tap_read(tap, first).await;
    assert_eq!(at(phone).front, other_app());
    assert_ne!(report.outcome, Outcome::Sent);
    assert_eq!(at(phone).events.len(), sent);
}

#[tokio::test(start_paused = true)]
async fn an_app_that_comes_right_after_an_answer_is_not_tapped() {
    // The phone tells of it, or the whole screen changes, or both.
    for (tells, moves) in [(true, false), (false, true), (true, true)] {
        let (phone, control) = tapped_before(900).await;
        // It comes while the phone gets ready.
        at(&phone).arm_delay = Duration::from_millis(20);
        if tells {
            let heard = Publisher::default();
            tell(&heard, Front::App(APP.into()));
            at(&phone).heard = Some(heard);
        }
        // Where it tells, nothing is asked before the reading.
        let after = if tells { 1910 } else { 2810 };
        nothing_is_tapped_in_another_app(&phone, &control, after, move |p| {
            p.front = other_app();
            if let Some(heard) = &p.heard {
                tell(heard, p.front.clone());
            }
            if moves {
                flicker(p);
            }
        })
        .await;
    }
}

/// The same for a swipe up or down on a reading from just before it, whose finger moves for
/// a while. So this counts when it goes down.
async fn questions_of_a_swipe(phone: &Shared, control: &Control) -> usize {
    let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
    let before = at(phone).questions;
    let events = at(phone).events.len();
    let looks = phone.clone();
    let counted = tokio::spawn(async move {
        while at(&looks).events.len() == events {
            sleep(Duration::from_millis(1)).await;
        }
        at(&looks).questions
    });
    let report = swiped(control, &seen).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    counted.await.unwrap() - before
}

#[tokio::test(start_paused = true)]
async fn the_answer_at_the_end_of_a_reading_is_enough_for_a_swipe_up_or_down() {
    let (phone, control) = tapped_before(900).await;
    assert_eq!(questions_of_a_swipe(&phone, &control).await, 2);
    let slow_to_answer: Then = |p| p.front_delay = Duration::from_millis(1600);
    let slow_to_get_ready: Then = |p| p.arm_delay = Duration::from_millis(150);
    for (name, change) in [("answer", slow_to_answer), ("ready", slow_to_get_ready)] {
        let (phone, control) = tapped_before(900).await;
        change(&mut at(&phone));
        let count = questions_of_a_swipe(&phone, &control).await;
        assert!(count > 2, "{name}: {count}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_app_that_comes_right_after_an_answer_gets_no_swipe() {
    for (tells, moves) in [(true, false), (false, true), (true, true)] {
        let (phone, control) = tapped_before(900).await;
        at(&phone).arm_delay = Duration::from_millis(20);
        if tells {
            let heard = Publisher::default();
            tell(&heard, Front::App(APP.into()));
            at(&phone).heard = Some(heard);
        }
        let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
        let sent = at(&phone).events.len();
        let after = if tells { 1910 } else { 2810 };
        let other = phone.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(after)).await;
            let mut p = at(&other);
            p.front = other_app();
            if let Some(heard) = &p.heard {
                tell(heard, p.front.clone());
            }
            if moves {
                flicker(&mut p);
            }
        });
        let report = swiped(&control, &seen).await;
        assert_eq!(at(&phone).front, other_app());
        assert_ne!(report.outcome, Outcome::Sent, "{tells} {moves}");
        assert_eq!(at(&phone).events.len(), sent);
    }
}

#[tokio::test(start_paused = true)]
async fn a_screen_that_moved_around_the_question_needs_a_new_one() {
    let (phone, control) = tapped_before(900).await;
    let stream = at(&phone).stream.clone().unwrap();
    nothing_is_tapped_in_another_app(&phone, &control, 1850, move |p| {
        p.front = other_app();
        let soon = Instant::now() + Duration::from_millis(500);
        p.lags = Some((Front::App(APP.into()), soon));
        let changed = Some(Instant::now());
        stream.send_replace(Scene {
            is_still: false,
            changed,
            ..Scene::default()
        });
        tokio::spawn(async move {
            sleep(Duration::from_millis(400)).await;
            stream.send_replace(Scene {
                is_still: true,
                changed,
                ..Scene::default()
            });
        });
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn news_are_not_enough_right_after_a_screen_that_moved_for_long() {
    let phone = watched();
    // It tells of another app only a while after it came.
    telling_late(&phone, Duration::from_millis(1500));
    let control = start(&phone);
    let report = control.tap_read(reading(), first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    let sent = at(&phone).events.len();
    sleep(Duration::from_secs(3)).await;
    at(&phone).read_delay = Duration::from_millis(100);
    let stream = at(&phone).stream.clone().unwrap();
    let changed = Some(Instant::now());
    stream.send_replace(Scene {
        is_still: false,
        changed,
        ..Scene::default()
    });
    sleep(Duration::from_secs(4)).await;
    at(&phone).front = other_app();
    sleep(Duration::from_millis(200)).await;
    stream.send_replace(Scene {
        is_still: true,
        changed,
        settled: Some(Instant::now()),
    });
    let report = control.tap_read(reading(), first).await;
    assert_ne!(report.outcome, Outcome::Sent);
    assert_eq!(at(&phone).events.len(), sent);
}

#[tokio::test(start_paused = true)]
async fn without_a_stream_and_news_there_is_always_a_new_question() {
    for ends in [false, true] {
        let (phone, control) = tapped_before(900).await;
        if !ends {
            at(&phone).stream = None;
        }
        // The one that ends does so just before the question.
        let stops = phone.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(1850)).await;
            at(&stops).stream = None;
        });
        nothing_is_tapped_in_another_app(&phone, &control, 2800, |p| p.front = other_app()).await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_input_right_after_another_goes_by_a_new_question() {
    let point = |x, y| Point::new(x, y).unwrap();
    for kind in ["point", "swipe", "scroll", "name"] {
        let (phone, control) = tapped_before(250).await;
        at(&phone).read_delay = match kind {
            "name" => Duration::from_millis(100),
            _ => Duration::ZERO,
        };
        let seen = Some(control.capture().await.unwrap().id);
        // The tap opens another app, and the answer to the first question is still behind.
        at(&phone).front_after_touch = Some(other_app());
        let late = if kind == "name" { 700 } else { 200 };
        let until = Instant::now() + Duration::from_secs(60);
        at(&phone).lags = Some((Front::App(APP.into()), until));
        let opens = TapRead {
            wait: if kind == "name" {
                Wait::Sent
            } else {
                Wait::Checked
            },
            ..reading()
        };
        let lags = phone.clone();
        let ups = at(&phone).events.len();
        tokio::spawn(async move {
            while at(&lags).events.len() < ups + 2 {
                sleep(Duration::from_millis(1)).await;
            }
            let until = Instant::now() + Duration::from_millis(late);
            at(&lags).lags = Some((Front::App(APP.into()), until));
        });
        let opened = control.tap_read(opens, first).await;
        assert_eq!(opened.outcome, Outcome::Sent, "{kind} {:?}", opened.reason);
        let sent = at(&phone).events.len();
        let report = match kind {
            "point" => {
                let tap = Tap {
                    expect: here(),
                    seen,
                    target: Target::Point(point(0.5, 0.5)),
                    press: Press::Once,
                    wait: Wait::Sent,
                };
                control.tap(tap).await
            }
            "swipe" => control.swipe(swipe((0.5, 0.7), (0.5, 0.3), 300)).await,
            "scroll" => control.scroll(scroll_to(None)).await,
            _ => control.tap_read(reading(), first).await,
        };
        assert_ne!(report.outcome, Outcome::Sent, "{kind}");
        assert_eq!(at(&phone).events.len(), sent, "{kind}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_reading_with_something_missing_is_not_picked_from() {
    let gaps: Then = |p| tree_of(p).has_gaps = true;
    let no_ids: Then = |p| tree_of(p).has_ids = false;
    for missing in [gaps, no_ids] {
        let phone = phone();
        missing(&mut at(&phone));
        let report = start(&phone).tap_read(reading(), |_| panic!()).await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::Incomplete));
    }
    // Nobody asked for the identifiers.
    let phone = phone();
    let mut quick = reading();
    quick.how.quick = true;
    let report = start(&phone).tap_read(quick, first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
}

#[tokio::test(start_paused = true)]
async fn nothing_else_may_be_where_the_tap_goes() {
    for before in [true, false] {
        for (frame, is_there) in [
            ([0.0, 0.0, 400.0, 800.0], true),
            // Side by side, like keys.
            ([0.0, 0.0, 1.0, 1.0], false),
        ] {
            let phone = phone();
            add(&mut at(&phone), "다른 것", frame);
            if before {
                tree_of(&mut at(&phone)).elements.reverse();
            }
            let pick = |tree: &Tree| {
                let mut all = tree.elements.iter();
                let wanted = all.find(|e| e.name.as_deref() == Some("확인"));
                Ok(wanted.unwrap().id.clone())
            };
            let report = start(&phone).tap_read(reading(), pick).await;
            let what = Overlap {
                kind: tree::Kind::Text,
                frame: [0, 0, 400, 800],
                aim: Aim::Missing,
            };
            assert_eq!(report.reason, is_there.then_some(Reason::Overlapped(what)));
            assert_eq!(at(&phone).events.is_empty(), is_there);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn whatever_goes_wrong_before_the_touch_nothing_was_sent() {
    let unreadable: Then = |p| p.tree = Err(Unread::Disconnected("cut".into()));
    let slow: Then = |p| p.read_delay = Duration::from_secs(600);
    let lost: Then = |p| p.during_tree = Some(|p| p.front_lost = true);
    let lost_later: Then = |p| {
        // So the screen is read again.
        p.stream = None;
        p.at_arm = [(|p| p.front_lost = true) as Then].into();
    };
    let never_ready: Then = |p| p.arm_delay = Duration::from_secs(600);
    for (i, trouble) in [unreadable, slow, lost, lost_later, never_ready]
        .into_iter()
        .enumerate()
    {
        let phone = phone();
        trouble(&mut at(&phone));
        let control = start(&phone);
        let report = control.tap_read(reading(), first).await;
        assert_not_sent(&report, &phone);
        assert_ne!(report.reason, Some(Reason::LookFirst), "{i}");
        {
            let mut p = at(&phone);
            p.read_delay = Duration::ZERO;
            p.arm_delay = Duration::ZERO;
            p.tree = Ok(tree_of(&mut at(&self::phone())).clone());
        }
        sleep(Duration::from_secs(5)).await;
        let next = control.tap_read(reading(), first).await;
        assert_eq!(next.outcome, Outcome::Sent, "{i}: {:?}", next.reason);
    }
    // Stopped, or an error in the code of the caller.
    let phone = phone();
    at(&phone).arm_delay = Duration::from_secs(2);
    let control = Arc::new(start(&phone));
    let tapping = tokio::spawn({
        let control = control.clone();
        async move { control.tap_read(reading(), first).await }
    });
    sleep(Duration::from_secs(1)).await;
    control.stop().await;
    assert_not_sent(&tapping.await.unwrap(), &phone);
    let report = control.tap_read(reading(), |_| panic!("on purpose")).await;
    assert_not_sent(&report, &phone);
    let next = control.tap_read(reading(), first).await;
    assert_eq!(next.outcome, Outcome::Sent, "{:?}", next.reason);
    // Nobody is there to answer.
    let phone = self::phone();
    at(&phone).dies = true;
    let report = start(&phone).tap_read(reading(), first).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::Stopped));
    // With the finger down, nobody knows.
    let phone = self::phone();
    at(&phone).broken = Some((1, Break::Panic));
    let report = start(&phone).tap_read(reading(), first).await;
    assert_eq!(report.outcome, Outcome::Unknown);
}

#[tokio::test(start_paused = true)]
async fn nobody_knows_if_an_app_opened_when_this_ends_meanwhile() {
    let phone = phone();
    at(&phone).dies = true;
    let app = Launch {
        app: WEB.into(),
        ..Launch::default()
    };
    let report = start(&phone).open(app).await;
    assert_eq!(report.outcome, Outcome::Unknown);
}

#[tokio::test(start_paused = true)]
async fn a_tap_can_name_the_screen_that_it_was_chosen_from() {
    let phone = phone();
    add(&mut at(&phone), "저장할까요?", TOP);
    let control = start(&phone);
    let read = async || {
        let tree = control.read_tree(Read::default()).await.unwrap();
        TapRead {
            seen: Some(tree.screen_id),
            ..reading()
        }
    };
    let old = read().await;
    // Not the same reading, but it says the same.
    let report = control.tap_read(old.clone(), first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    at(&phone).events.clear();

    tree_of(&mut at(&phone)).elements[1].name = Some("모두 지울까요?".into());
    let report = control.tap_read(old.clone(), |_| panic!()).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::Moved));
    // Now the caller has seen it.
    let now = TapRead {
        seen: report.tree.map(|tree| tree.screen_id),
        ..reading()
    };
    let report = control.tap_read(now, first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    at(&phone).events.clear();

    for _ in 0..8 {
        read().await;
    }
    let report = control.tap_read(old, |_| panic!()).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::OldMark));
}

#[tokio::test(start_paused = true)]
async fn a_change_that_callers_cannot_see_only_counts_right_before_the_tap() {
    fn amount(phone: &mut Phone) -> &mut RawElement {
        &mut tree_of(phone).elements[1]
    }
    // Not the time of the reading, which can have any digits.
    fn says(tree: &Tree, text: &str) -> bool {
        let mut elements = tree.elements.iter();
        elements.any(|e| serde_json::to_string(e).unwrap().contains(text))
    }
    let other: Then = |p| amount(p).value = Some("9000".into());
    let share: Then = |p| amount(p).value = Some("90%".into());
    let field = 1 << 18;
    for (traits, before, change) in [
        (Some(field), "1000", other),
        (Some(1 << 24 | field), "1000", other),
        // Unknown things.
        (Some(0), "1000", other),
        (None, "1000", other),
        // Somebody typed it, so it is no clock or progress.
        (Some(field), "10%", share),
        (Some(1 << 10), "10%", share),
    ] {
        for was_read_before in [true, false] {
            let phone = phone();
            at(&phone).stream = None;
            add(&mut at(&phone), "금액", TOP);
            amount(&mut at(&phone)).traits = traits;
            amount(&mut at(&phone)).value = Some(before.into());
            let arrived = ::time::OffsetDateTime::UNIX_EPOCH + Duration::from_nanos(100_090_001);
            at(&phone).tree.as_mut().unwrap().arrived = Some(arrived);
            let control = start(&phone);
            let mut tap = reading();
            let mut is_told = true;
            if was_read_before {
                let tree = control.read_tree(Read::default()).await.unwrap();
                assert!(!says(&tree, "1000"));
                is_told = says(&tree, before);
                tap.seen = Some(tree.screen_id);
                change(&mut at(&phone));
            } else {
                at(&phone).at_arm = [change].into();
            }
            let report = control.tap_read(tap, first).await;
            if !is_told {
                // An answer would tell what was withheld.
                assert_eq!(report.outcome, Outcome::Sent, "{traits:?}");
                continue;
            }
            assert_not_sent(&report, &phone);
            assert_eq!(report.reason, Some(Reason::Moved), "{traits:?}");
            assert!(!says(&report.tree.unwrap(), "9000"));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn one_reading_is_good_for_many_taps() {
    fn field(phone: &mut Phone) -> &mut RawElement {
        &mut tree_of(phone).elements[1]
    }
    let phone = phone();
    add(&mut at(&phone), "Note", TOP);
    // On a web page, where the identifier decides whether the value is withheld.
    field(&mut at(&phone)).traits = Some(1 << 17 | 1 << 18);
    field(&mut at(&phone)).value = Some("some words".into());
    let control = start(&phone);
    let changes: [(Then, bool); 5] = [
        (|_| {}, true),
        (|p| field(p).value = Some("others".into()), false),
        (|p| field(p).name = Some("Password".into()), false),
        (|p| field(p).value = Some("hunter2".into()), true),
        // Now nothing is withheld, because nothing is there.
        (|p| field(p).value = None, false),
    ];
    for quick in [true, false] {
        field(&mut at(&phone)).traits = Some(1 << 17 | 1 << 18);
        field(&mut at(&phone)).name = Some("Note".into());
        field(&mut at(&phone)).value = Some("some words".into());
        at(&phone).tree.as_mut().unwrap().has_ids = !quick;
        for (i, (change, counts)) in changes.into_iter().enumerate() {
            let how = Read {
                quick,
                ..Read::default()
            };
            let tree = control.read_tree(how).await.unwrap();
            let is_shown = tree.elements[1].value.is_some();
            assert_eq!(is_shown, !quick && i < 3);
            let tap = TapRead {
                how: Read {
                    quick: true,
                    ..Read::default()
                },
                seen: Some(tree.screen_id),
                ..reading()
            };
            for _ in 0..2 {
                let sent = control.tap_read(tap.clone(), first).await;
                assert_eq!(sent.outcome, Outcome::Sent, "{i}: {:?}", sent.reason);
            }
            change(&mut at(&phone));
            let report = control.tap_read(tap, first).await;
            // Nobody is told about what was not shown.
            let counts = counts || quick && i == 1;
            assert_eq!(report.outcome == Outcome::Sent, counts, "{quick} {i}");
            if !counts {
                assert_eq!(report.reason, Some(Reason::Moved));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn after_a_caller_left_no_earlier_reading_counts() {
    let phone = phone();
    let control = start(&phone);
    let tree = control.read_tree(Read::default()).await.unwrap();
    let old = TapRead {
        seen: Some(tree.screen_id),
        ..reading()
    };
    let task = tokio::spawn({
        let control = control.clone();
        let tap = TapRead {
            wait: Wait::Settled,
            ..old.clone()
        };
        async move { control.tap_read(tap, first).await }
    });
    wait_while!(
        at(&phone).events.last() != Some(&Event::Up),
        Duration::from_millis(1)
    );
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    sleep(Duration::from_secs(5)).await;
    control.read_tree(Read::default()).await.unwrap();
    let report = control.tap_read(old, first).await;
    assert_eq!(report.reason, Some(Reason::Moved));
}

#[tokio::test(start_paused = true)]
async fn a_finger_that_is_lifted_late_makes_every_reading_old() {
    let phone = phone();
    let control = start(&phone);
    let task = running(&control, long_press()).await;
    at(&phone).deaf = true;
    task.await.unwrap();
    let read = async || {
        let tree = control.read_tree(Read::default()).await.unwrap();
        TapRead {
            seen: Some(tree.screen_id),
            ..reading()
        }
    };
    let while_down = read().await;
    assert_ne!(at(&phone).events.last(), Some(&Event::Up));
    at(&phone).deaf = false;
    let report = control.tap_read(while_down, first).await;
    assert_eq!(report.outcome, Outcome::NotSent);
    assert_eq!(report.reason, Some(Reason::Moved));
    assert_eq!(at(&phone).events.last(), Some(&Event::Up));
    let report = control.tap_read(read().await, first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
}

#[tokio::test(start_paused = true)]
async fn after_an_unknown_input_a_look_of_someone_else_is_not_enough() {
    let phone = phone();
    let control = start(&phone);
    let tree = control.read_tree(Read::default()).await.unwrap();
    let old = TapRead {
        seen: Some(tree.screen_id),
        ..reading()
    };
    at(&phone).broken = Some((1, Break::Lose));
    let report = control.tap_read(old.clone(), first).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    sleep(Duration::from_secs(5)).await;
    let downs = at(&phone).events.len();
    control.read_tree(Read::default()).await.unwrap();
    let report = control.tap_read(old, first).await;
    assert_eq!(report.reason, Some(Reason::Moved));
    assert_eq!(at(&phone).events.len(), downs);
}

#[tokio::test(start_paused = true)]
async fn each_reader_has_screens_of_their_own() {
    let phone = phone();
    let control = start(&phone);
    let by = |reader: &str| Read {
        reader: reader.into(),
        ..Read::default()
    };
    let read = async |reader: &str| {
        let tree = control.read_tree(by(reader)).await.unwrap();
        tree.told.set();
        tree.screen_id
    };
    // `None` when it can be tapped.
    let tap = async |reader: &str, screen: &str| {
        let tap = TapRead {
            how: by(reader),
            seen: Some(screen.into()),
            ..reading()
        };
        control.tap_read(tap, first).await.reason
    };
    let quiet = read("quiet").await;
    let mut busy = Vec::new();
    for _ in 0..9 {
        busy.push(read("busy").await);
    }
    assert_eq!(tap("quiet", &quiet).await, None);
    assert_eq!(tap("busy", &busy[1]).await, None);
    assert_eq!(tap("busy", &busy[0]).await, Some(Reason::OldMark));
    assert_eq!(tap("busy", &quiet).await, Some(Reason::OldMark));
    assert_eq!(tap("quiet", &busy[8]).await, Some(Reason::OldMark));
    // There is an end to it. Then those with the most have fewer.
    for reader in 0..20 {
        for _ in 0..8 {
            read(&reader.to_string()).await;
        }
    }
    assert_eq!(tap("quiet", &quiet).await, None);
    assert_eq!(tap("busy", &busy[1]).await, Some(Reason::OldMark));
}

#[tokio::test(start_paused = true)]
async fn a_screen_can_be_named_once_its_reader_got_it() {
    let phone = phone();
    let control = start(&phone);
    let how = Read {
        reader: "agent".into(),
        ..Read::default()
    };
    for is_told in [true, false] {
        let tree = control.read_tree(how.clone()).await.unwrap();
        if is_told {
            tree.told.set();
        }
        let tap = TapRead {
            how: how.clone(),
            seen: Some(tree.screen_id),
            ..reading()
        };
        let reason = control.tap_read(tap, first).await.reason;
        assert_eq!(reason, (!is_told).then_some(Reason::OldMark));
    }
}

#[tokio::test(start_paused = true)]
async fn readers_that_have_left_take_no_place_from_others() {
    let phone = phone();
    let control = start(&phone);
    let others: Vec<String> = (0..63).map(|reader| reader.to_string()).collect();
    for reader in &others {
        let how = Read {
            reader: reader.clone(),
            ..Read::default()
        };
        control.read_tree(how).await.unwrap().told.set();
    }
    for (gone, reason) in [(others, None), (Vec::new(), Some(Reason::OldMark))] {
        let how = Read {
            gone,
            ..Read::default()
        };
        let tree = control.read_tree(how.clone()).await.unwrap();
        for _ in 0..7 + usize::from(reason.is_some()) {
            control.read_tree(how.clone()).await.unwrap();
        }
        let tap = TapRead {
            seen: Some(tree.screen_id),
            ..reading()
        };
        assert_eq!(control.tap_read(tap, first).await.reason, reason);
    }
}

#[tokio::test(start_paused = true)]
async fn a_screen_of_another_app_is_another_screen() {
    let app = |id: &str| Front::App(id.into());
    // With the app in the request, and without.
    for expect in [Some(Expect::App(WEB.into())), None] {
        for (read_in, tapped_in) in [(app(APP), app(WEB)), (Front::Home, app(WEB))] {
            let phone = phone();
            at(&phone).front = read_in;
            let control = start(&phone);
            let tree = control.read_tree(Read::default()).await.unwrap();
            at(&phone).front = tapped_in.clone();
            let tap = TapRead {
                seen: Some(tree.screen_id),
                expect: expect.clone(),
                ..reading()
            };
            let report = control.tap_read(tap, |_| panic!()).await;
            assert_not_sent(&report, &phone);
            let reason = report.reason.unwrap();
            assert!(matches!(reason, Reason::WrongApp { .. }), "{reason:?}");
            assert_eq!(reason.front(), Some(&tapped_in));
        }
    }
    // Nobody knows which app was read.
    let phone = phone();
    let control = start(&phone);
    at(&phone).during_tree = Some(|p| p.front = Front::App(WEB.into()));
    let tree = control.read_tree(Read::default()).await.unwrap();
    let tap = TapRead {
        seen: Some(tree.screen_id),
        expect: None,
        ..reading()
    };
    let report = control.tap_read(tap, |_| panic!()).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::NoExpectedApp));
}

#[tokio::test(start_paused = true)]
async fn a_reading_of_nobody_knows_which_app_is_no_look() {
    let phone = phone();
    let control = start(&phone);
    at(&phone).broken = Some((1, Break::Lose));
    let report = control.tap_read(reading(), first).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    sleep(Duration::from_secs(5)).await;
    at(&phone).during_tree = Some(|p| p.front = Front::App(WEB.into()));
    control.read_tree(Read::default()).await.unwrap();
    at(&phone).front = Front::App(APP.into());
    let next = control.tap_read(reading(), first).await;
    assert_eq!(next.reason, Some(Reason::LookFirst));
    control.read_tree(Read::default()).await.unwrap();
    let next = control.tap_read(reading(), first).await;
    assert_eq!(next.outcome, Outcome::Sent, "{:?}", next.reason);
}

fn no_more_than(inputs: usize, control: &Control) -> Control {
    let left = Mutex::new(inputs);
    control.asking_first(move || {
        let mut left = left.lock().unwrap();
        *left = left.checked_sub(1).ok_or("not now")?;
        Ok(())
    })
}

#[tokio::test(start_paused = true)]
async fn nothing_goes_down_without_permission() {
    let phone = phone();
    let all = start(&phone);
    all.open(launch(WEB)).await;
    all.open(launch(APP)).await;
    at(&phone).launched.clear();
    let control = no_more_than(0, &all);
    let volume = KeyPress {
        key: Key::Button(Button::VolumeUp),
        expect: here(),
        seen: None,
    };
    let swipe = Swipe {
        expect: here(),
        seen: None,
        from: Point::new(0.5, 0.5).unwrap(),
        to: Point::new(0.5, 0.2).unwrap(),
        hold: Duration::ZERO,
        time: Duration::from_millis(300),
    };
    let reports = [
        control.tap(middle()).await,
        control.tap_read(reading(), first).await,
        control.scroll(scroll_to(None)).await,
        control.swipe(swipe).await,
        control.press_key(volume.clone()).await,
        control.go(Go::Home, vec![]).await,
        control.go(Go::Recents, vec![]).await,
        control.go(Go::Back, vec![]).await,
        control.open(launch(WEB)).await,
    ];
    for (i, report) in reports.iter().enumerate() {
        assert_eq!(
            report.reason,
            Some(Reason::Refused("not now".into())),
            "{i}"
        );
        assert_not_sent(report, &phone);
    }
    for step in [
        point(),
        one_swipe(),
        Step::Go(Go::Home),
        Step::Open(launch(WEB)),
    ] {
        let report = control.batch(steps(vec![step])).await;
        let why = Reason::Refused("not now".into());
        assert_eq!(stop(&report), (0, Outcome::NotSent, why));
    }
    assert!(at(&phone).events.is_empty() && at(&phone).launched.is_empty());
    // Only for requests through that handle.
    assert_eq!(all.press_key(volume).await.outcome, Outcome::Sent);
}

#[tokio::test(start_paused = true)]
async fn no_key_goes_down_without_permission() {
    let phone = phone();
    at(&phone).elements = field();
    let control = no_more_than(0, &start(&phone));
    let paste = Type {
        method: Method::Paste,
        ..typing("👍")
    };
    let again = Type {
        clear: true,
        ..typing("hi")
    };
    let why = Reason::Refused("not now".into());
    for text in [typing("hi"), paste, again] {
        let report = control.type_text(text).await;
        assert_eq!(report.reason, Some(why.clone()));
        assert_not_sent(&report, &phone);
    }
    let report = control.press_key(key(Key::Return)).await;
    assert_eq!(report.reason, Some(why));
    assert_not_sent(&report, &phone);
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_whole_way_of_a_finger_is_asked_about_before_it_goes_down() {
    let phone = phone();
    let control = start(&phone);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let is_refused = Arc::new(AtomicBool::new(true));
    let (kept, refuses) = (asked.clone(), is_refused.clone());
    control.avoiding(move |front, way| {
        kept.lock().unwrap().push((front.cloned(), way.to_vec()));
        if refuses.load(Ordering::SeqCst) {
            return Err(Reason::OffLimits);
        }
        Ok(())
    });
    let swipe = Swipe {
        expect: here(),
        seen: None,
        from: Point::new(0.2, 0.8).unwrap(),
        to: Point::new(0.75, 0.25).unwrap(),
        hold: Duration::from_millis(500),
        time: Duration::from_millis(300),
    };
    let up = Scroll {
        direction: Direction::Up,
        ..scroll_to(None)
    };
    let long = Tap {
        press: Press::Long(Duration::from_secs(1)),
        ..middle()
    };
    // How often it is asked: the second tap of two goes down again.
    let mut times = Vec::new();
    for refused in [true, false] {
        is_refused.store(refused, Ordering::SeqCst);
        for kind in 0..7 {
            at(&phone).events.clear();
            asked.lock().unwrap().clear();
            let report = match kind {
                0 => control.tap(middle()).await,
                1 => control.tap(twice()).await,
                2 => control.tap(long.clone()).await,
                3 => control.swipe(swipe.clone()).await,
                4 => control.scroll(scroll_to(None)).await,
                5 => control.scroll(up.clone()).await,
                _ => control.scroll(scroll_to(Some("없음"))).await,
            };
            let asked = asked.lock().unwrap();
            assert!(asked.iter().all(|(front, _)| *front == here()), "{kind}");
            if refused {
                assert_not_sent(&report, &phone);
                assert_eq!(report.reason, Some(Reason::OffLimits), "{kind}");
                assert_eq!(asked.len(), 1, "{kind}");
                continue;
            }
            assert_eq!(report.outcome, Outcome::Sent, "{kind}: {:?}", report.reason);
            // Every finger that went down was asked about.
            assert_eq!(asked.len(), swipes(&phone), "{kind}");
            times.push(asked.len());
            if kind == 3 {
                let (first, last) = (asked[0].1[0], *asked[0].1.last().unwrap());
                let is_near = |a: Point, b: Point| (a.x() - b.x()).hypot(a.y() - b.y()) < 1e-9;
                assert!(is_near(first, swipe.from) && is_near(last, swipe.to));
            }
        }
    }
    assert_eq!(times, [1, 2, 1, 1, 1, 1, 2]);
}

/// Two fingers with a part of the screen that nothing may touch around this place, and
/// whether they went out. No finger may go down otherwise.
async fn goes_past(gesture: Gesture, place: (f64, f64)) -> bool {
    let phone = phone();
    let control = start(&phone);
    control.avoiding(move |front, way| {
        assert_eq!(front.cloned(), here());
        let is_near = |at: &Point| (at.x() - place.0).abs().max((at.y() - place.1).abs()) < 0.02;
        match way.iter().any(is_near) {
            true => Err(Reason::OffLimits),
            false => Ok(()),
        }
    });
    let report = control.gesture(gesture).await;
    if report.outcome == Outcome::Sent {
        return true;
    }
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::OffLimits));
    assert!(at(&phone).fingers.is_empty());
    false
}

#[tokio::test(start_paused = true)]
async fn a_pinch_keeps_both_fingers_out_of_where_nothing_may_touch() {
    // Where each finger starts, passes by and ends.
    for x in [0.4, 0.3, 0.2, 0.6, 0.7, 0.8] {
        assert!(!goes_past(two(0.2, 0.6, 0.0), (x, 0.5)).await, "{x}");
        assert!(!goes_past(two(0.6, 0.2, 0.0), (x, 0.5)).await, "{x}");
    }
    // Between the fingers and beside their way.
    for place in [(0.5, 0.5), (0.3, 0.6), (0.9, 0.5)] {
        assert!(goes_past(two(0.2, 0.6, 0.0), place).await, "{place:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_rotation_keeps_both_fingers_out_of_where_nothing_may_touch() {
    // A circle on a screen that is twice as high as wide.
    let on_circle = |degrees: f64| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        (0.5 + 0.3 * cos, 0.5 + 0.15 * sin)
    };
    for degrees in [0.0, 45.0, 90.0] {
        for finger in [0.0, 180.0] {
            let place = on_circle(degrees + finger);
            assert!(!goes_past(two(0.6, 0.6, 90.0), place).await, "{place:?}");
        }
    }
    // The part of the circle that no finger comes to, and its middle.
    for place in [on_circle(-45.0), on_circle(135.0), (0.5, 0.5)] {
        assert!(goes_past(two(0.6, 0.6, 90.0), place).await, "{place:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn changes_during_the_last_permission_veto_even_an_ordinary_key_or_tap() {
    let changes: [(&str, Then); 9] = [
        ("protected arrival", |p| process_state(p, BANK, 8)),
        ("protected exit", |p| process_state(p, BANK, 4)),
        ("protected sleep", |p| process_state(p, BANK, 2)),
        ("protected termination", |p| process_state(p, BANK, 1)),
        ("touch", |p| p.heard.as_ref().unwrap().log.changed(true)),
        ("overlay", |p| p.heard.as_ref().unwrap().log.changed(false)),
        ("lock", |p| {
            let heard = p.heard.as_ref().unwrap();
            tell(heard, Front::Locked);
            tell(heard, here_front());
        }),
        ("other app", |p| process_state(p, WEB, 8)),
        ("current exit", |p| process_state(p, APP, 2)),
    ];
    for action in ["text", "batch", "type_read", "key", "tap"] {
        for (event, change) in changes {
            let (phone, control, mut typed) = before_a_text_by_reading(true).await;
            let heard = Publisher::default();
            tell(&heard, here_front());
            heard.log.reconciled();
            {
                let mut p = at(&phone);
                p.heard = Some(heard);
                if matches!(action, "text" | "key" | "tap") {
                    p.readable = true;
                    p.elements = field();
                }
            }
            let copy = phone.clone();
            let called = Arc::new(AtomicBool::new(false));
            let ran = called.clone();
            let keep_out = vec![BANK.to_owned()];
            let control = control.keeping_out(keep_out.clone()).asking_first(move || {
                ran.store(true, Ordering::Relaxed);
                change(&mut at(&copy));
                Ok(())
            });
            let report = match action {
                "text" => control.type_text(typing("7")).await,
                "batch" => {
                    let mut batch = steps([enter("7", Field::Focused)]);
                    batch.keep_out = keep_out;
                    control.batch(batch).await.stopped.unwrap().report
                }
                "type_read" => {
                    typed.how.keep_out = keep_out;
                    typed.text = "7".into();
                    control.type_read(typed).await
                }
                "key" => control.press_key(key(Key::Down)).await,
                _ => control.tap(middle()).await,
            };
            assert!(
                called.load(Ordering::Relaxed),
                "{action} {event} {:?}",
                report.reason
            );
            assert_eq!(report.reason, Some(Reason::Interrupted), "{action} {event}");
            assert_not_sent(&report, &phone);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_key_report_still_checks_permission_history_on_its_first_poll() {
    let phone = phone();
    at(&phone).elements = field();
    telling_as(&phone, here_front());
    let copy = phone.clone();
    let changed = Arc::new(AtomicBool::new(false));
    let ran = changed.clone();
    let control = start(&phone)
        .keeping_out(vec![BANK.into()])
        .asking_first(move || {
            spend_budget();
            let copy = copy.clone();
            let ran = ran.clone();
            tokio::spawn(async move {
                process_state(&at(&copy), BANK, 2);
                ran.store(true, Ordering::Relaxed);
            });
            Ok(())
        });
    let report = control.type_text(typing("7")).await;
    assert!(changed.load(Ordering::Relaxed));
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::Interrupted));
}

#[tokio::test(start_paused = true)]
async fn permission_is_asked_right_before_the_first_key() {
    let again = Type {
        clear: true,
        ..typing("hi")
    };
    // Also where the keys begin with a pause.
    for text in [typing("hi"), typing(" hi"), typing("한"), again] {
        let phone = phone();
        at(&phone).elements = field();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        let control = start(&phone).asking_first(move || {
            kept.lock().unwrap().push(Instant::now());
            Ok(())
        });
        let what = text.text.clone();
        control.type_text(text).await;
        let first = at(&phone).times[0];
        assert_eq!(asked.lock().unwrap()[0], first, "{what}");
    }
}

#[tokio::test(start_paused = true)]
async fn every_key_of_a_text_needs_its_own_permission() {
    for allowed in 0..4 {
        let phone = phone();
        at(&phone).elements = field();
        let control = no_more_than(allowed, &start(&phone));
        let report = control.type_text(typing("hello")).await;
        assert_eq!(report.reason, Some(Reason::Refused("not now".into())));
        let is_down = |event: &&Event| matches!(event, Event::Key(_, true));
        assert_eq!(at(&phone).events.iter().filter(is_down).count(), allowed);
        assert!(held_keys(&phone).is_empty());
        assert_eq!(report.outcome == Outcome::NotSent, allowed == 0);
    }
}

#[tokio::test(start_paused = true)]
async fn every_input_of_a_request_needs_its_own_permission() {
    for allowed in 0..4 {
        let phone = phone();
        let all = start(&phone);
        let points = many_points(&phone, &all, 4).await;
        let report = no_more_than(allowed, &all).batch(points).await;
        let why = Reason::Refused("not now".into());
        assert_eq!(stop(&report), (allowed, Outcome::NotSent, why));
        assert_eq!(taps(&phone), allowed);
    }
    // The first one of a double tap may have done something.
    let phone = phone();
    let twice = Tap {
        press: Press::Twice,
        ..middle()
    };
    let report = no_more_than(1, &start(&phone)).tap(twice).await;
    assert_eq!((report.outcome, taps(&phone)), (Outcome::Unknown, 1));
}

// --- Text anywhere in a batch ---

fn message(text: &str) -> Page {
    Page {
        name: Some("메시지".into()),
        ..Page::holding(text)
    }
}

fn show_page(p: &mut Phone) {
    let (page, then) = p.next_page.take().unwrap();
    p.page = Some(page);
    p.keyboard = Some(Layout::Korean);
    then(p);
}

/// A tap on the field of `page`, which gives it the keyboard this many readings after it.
async fn before_a_text(page: Page, readings: usize) -> (Shared, Control, Option<ShotId>) {
    let phone = phone();
    at(&phone).readable = false;
    at(&phone).next_page = Some((page, |_| {}));
    match readings {
        0 => at(&phone).after_touches = Some((1, show_page)),
        // The first one comes before the tap.
        n => at(&phone).during_later_tree = Some((1 + n, show_page)),
    }
    let control = start(&phone);
    let seen = control.capture().await.unwrap().id;
    (phone, control, Some(seen))
}

fn seen_steps(seen: Option<ShotId>, all: impl Into<Vec<Step>>) -> Batch {
    Batch { seen, ..steps(all) }
}

/// The step that stopped sent no key.
#[track_caller]
fn assert_no_key(phone: &Shared, report: &BatchReport, step: usize, reason: &Reason) {
    let stopped = report.stopped.as_ref().unwrap();
    assert_eq!((stopped.step, report.done.len()), (step, step));
    assert_eq!(stopped.report.outcome, Outcome::NotSent, "{reason:?}");
    assert_eq!(stopped.report.reason.as_ref(), Some(reason));
    assert!(key_downs(phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_text_follows_a_tap_as_soon_as_its_field_has_the_keyboard() {
    for (readings, unread) in [(0, 0), (1, 0), (4, 0), (0, 4)] {
        let page = Page {
            unread,
            ..message("앞 ")
        };
        let (phone, control, seen) = before_a_text(page, readings).await;
        let batch = seen_steps(seen, [point(), enter("가 a 나", Field::Focused)]);
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None);
        assert_eq!(written(&phone), "앞 가 a 나", "{readings}");
        let typed = report.done[1].typed.as_ref().unwrap();
        assert_eq!(typed.verdict, Verdict::Exact);
        assert_eq!((&typed.before, &typed.after), (&None, &None));
        assert_eq!((taps(&phone), backspaces(&phone)), (1, 0));
    }
}

#[tokio::test(start_paused = true)]
async fn the_field_reading_also_vetoes_a_tap_on_a_permission_question() {
    let (phone, control, seen) = before_a_text(message(""), 0).await;
    tree_of(&mut at(&phone)).app_name = Some(String::new());
    let batch = seen_steps(seen, [point(), enter("a", Field::Focused)]);
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 0, &Reason::CoveredBySystem);
    assert_eq!(at(&phone).tree_requests, 1);
    assert_eq!(downs(&phone), 0);
}

#[tokio::test(start_paused = true)]
async fn between_a_tap_and_its_text_the_phone_stays_ready_and_one_reading_is_enough() {
    let (phone, control, seen) = before_a_text(message(""), 0).await;
    let released = at(&phone).released_after.len();
    let batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
    let batch = Batch {
        show: false,
        ..batch
    };
    assert_eq!(control.batch(batch).await.stopped, None);
    assert_eq!(written(&phone), "가");
    // Which field is tapped, whether it has the keyboard, where the letters go now, and
    // what it holds.
    assert_eq!(at(&phone).trees_read, 4);
    // Only the keyboard goes away at the end.
    assert_eq!(at(&phone).released_after.len(), released);
    assert!(!at(&phone).has_keys && at(&phone).armed);
}

#[tokio::test(start_paused = true)]
async fn after_a_text_the_phone_stays_ready_until_it_is_idle_or_handed_over() {
    for hands_over in [false, true] {
        let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
        let batch = seen_steps(Some(seen), [enter("가", Field::Focused)]);
        assert_eq!(control.batch(batch).await.stopped, None);
        assert_eq!(written(&phone), "가");
        assert!(at(&phone).armed && !at(&phone).has_keys);
        assert!(at(&phone).unplugged > 0);
        if hands_over {
            control.hand_over("test").await;
        } else {
            sleep(Duration::from_secs(40)).await;
        }
        assert!(!at(&phone).armed, "{hands_over}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_first_text_of_a_batch_and_a_single_one_find_their_field() {
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    let batch = seen_steps(Some(seen), [enter("가", Field::Focused), point()]);
    assert_eq!(control.batch(batch).await.stopped, None);
    let text = Type {
        field: Field::Focused,
        ..typing("나")
    };
    let report = control.type_text(text).await;
    assert_eq!(
        (report.outcome, report.reason),
        (Outcome::Sent, Some(Reason::TextAdded))
    );
    assert_eq!(written(&phone), "가나");
}

#[tokio::test(start_paused = true)]
async fn without_a_field_that_surely_takes_text_no_key_goes_out() {
    let text = |name: Option<&str>, value: &str| Page {
        name: name.map(Into::into),
        ..Page::holding(value)
    };
    let password = Page {
        is_password: true,
        ..message("")
    };
    let nothing: Then = |_| {};
    let cases: [(Page, Then, Reason); 10] = [
        (
            message(""),
            |p| {
                p.keyboard = None;
                let mut key = p.page.as_ref().unwrap().element(None);
                (key.name, key.traits) = (Some("я".into()), Some(1 << 5));
                p.tree.as_mut().unwrap().elements.push(key);
            },
            Reason::KeyboardUnknown,
        ),
        (password, nothing, Reason::SecureField),
        (message("••••"), nothing, Reason::SecureField),
        (text(Some("Password"), ""), nothing, Reason::SecureField),
        (text(None, "비밀번호"), nothing, Reason::SecureField),
        (text(None, ""), nothing, Reason::FieldUnclear),
        (message(""), |p| p.page = None, Reason::NoField),
        // The field is there, but no keyboard came up.
        (message(""), |p| p.keyboard = None, Reason::NoField),
        (
            message(""),
            |p| p.tree.as_mut().unwrap().app_name = Some(" ".into()),
            Reason::CoveredBySystem,
        ),
        (
            message(""),
            |p| p.tree.as_mut().unwrap().orientation = Some(Orientation::LandscapeLeft),
            Reason::Landscape,
        ),
    ];
    for (page, change, reason) in cases {
        let (phone, control, seen) = before_a_text(page, 0).await;
        at(&phone).next_page.as_mut().unwrap().1 = change;
        let batch = seen_steps(
            seen,
            [point(), enter("가", Field::Focused), Step::Go(Go::Home)],
        );
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &reason);
        assert_eq!(at(&phone).front, Front::App(APP.into()));
    }
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_leaves_the_keyboard_in_another_field_gets_no_text() {
    // The page has its field at the top, and nothing is in the middle. Also when the
    // phone gives an empty screen for a moment before the tap.
    for unread in [0, 4] {
        let page = Page {
            unread,
            ..message("")
        };
        let (phone, control, seen) = on_a_page(page, Layout::Korean).await;
        let batch = seen_steps(Some(seen), [point(), enter("가", Field::Focused)]);
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 0, &Reason::FieldUnclear);
        assert_eq!(taps(&phone), 0);
    }

    // On the field itself, it may have had the keyboard before.
    let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
    let on_it = Step::Tap {
        target: Target::Point(Point::new(0.5, 0.15).unwrap()),
        press: Press::Once,
    };
    let batch = seen_steps(Some(seen), [on_it, enter("가", Field::Focused)]);
    assert_eq!(control.batch(batch).await.stopped, None);
    assert_eq!(written(&phone), "가");
}

#[tokio::test(start_paused = true)]
async fn a_field_that_changes_before_the_first_key_gets_none() {
    let another = |p: &mut Phone| {
        p.page = Some(Page {
            name: Some("Other".into()),
            ..Page::default()
        });
    };
    let password = |p: &mut Phone| p.page.as_mut().unwrap().is_password = true;
    let gone = |p: &mut Phone| p.page = None;
    let cases: [(Then, Reason); 3] = [
        (another, Reason::FieldChanged),
        (password, Reason::SecureField),
        (gone, Reason::NoField),
    ];
    for (change, reason) in cases {
        let (phone, control, seen) = before_a_text(message(""), 0).await;
        // Once for the tap, and once more when the field was found.
        at(&phone).at_arm = VecDeque::from([(|_| {}) as Then, change]);
        let batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &reason);
        assert!(!at(&phone).armed);
    }

    // While it looks for the field.
    let elsewhere = |p: &mut Phone| p.front = Front::App("com.example.other".into());
    let wrong = Reason::WrongApp {
        expected: here().unwrap(),
        actual: Front::App("com.example.other".into()),
    };
    let (phone, control, seen) = before_a_text(message(""), 0).await;
    at(&phone).during_second_tree = Some(elsewhere);
    let batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &wrong);
}

#[tokio::test(start_paused = true)]
async fn another_text_in_the_field_ends_the_batch_and_nothing_is_deleted() {
    let page = Page {
        replaces: Some(("나", "너")),
        ..message("")
    };
    let (phone, control, seen) = before_a_text(page, 0).await;
    let batch = seen_steps(
        seen,
        [point(), enter("가나", Field::Focused), Step::Go(Go::Home)],
    );
    let report = control.batch(batch).await;
    let stopped = report.stopped.unwrap();
    assert_eq!((stopped.step, stopped.report.outcome), (1, Outcome::Sent));
    assert_eq!(stopped.report.reason, Some(Reason::WordsChanged(vec![1])));
    assert_eq!((&*written(&phone), backspaces(&phone)), ("가너", 0));
    assert_eq!(at(&phone).front, Front::App(APP.into()));
}

#[tokio::test(start_paused = true)]
async fn a_batch_can_finish_a_shifted_letter_after_checking_six_keys() {
    // After checking "abcdef", 100 or 90 ms remain. Releasing g takes
    // 15 ms of the 60 ms before Shift, then H needs another 35 ms.
    let text = "abcdefgH";
    for (read_ms, fits) in [(3255, true), (3265, false)] {
        let (phone, control, seen) = on_a_page(Page::default(), Layout::Korean).await;
        at(&phone).front_delay = Duration::ZERO;
        at(&phone).read_delay = Duration::ZERO;
        at(&phone).slow_read = Some(SlowRead {
            number: 1,
            quick: false,
            elapsed: Duration::from_millis(read_ms),
            no_data: false,
        });
        let batch = Batch {
            seen: Some(seen),
            time: Some(Duration::from_secs(4)),
            show: false,
            ..steps([enter(text, Field::Vouched(Layout::Korean))])
        };
        let report = control.batch(batch).await;
        if fits {
            assert_eq!(report.stopped, None);
            assert_eq!(written(&phone), text);
            assert_eq!(
                report.done[0].typed.as_ref().unwrap().verdict,
                Verdict::Exact
            );
        } else {
            assert_eq!(stop(&report).2, Reason::TooLittleTime);
            assert_eq!(written(&phone), "abcdef");
        }
        assert!(held_keys(&phone).is_empty());
        assert!(!at(&phone).caps_locked);
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_finds_out_about_caps_lock_without_a_letter_to_delete() {
    for (switches, lost) in [(true, 0), (true, 1), (false, 0)] {
        let (phone, control, seen) = before_a_text(message(""), 0).await;
        at(&phone).caps_switches = switches;
        at(&phone).caps_lost = lost;
        let batch = seen_steps(seen, [point(), enter("가 a 나", Field::Focused)]);
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None, "{switches} {lost}");
        assert_eq!((&*written(&phone), backspaces(&phone)), ("가 a 나", 0));
    }
}

#[tokio::test(start_paused = true)]
async fn a_screen_that_cannot_be_read_gets_no_text_and_no_long_wait() {
    // Before the tap, and after it.
    for (at_reading, step) in [(1, 0), (2, 1)] {
        let (phone, control, seen) = before_a_text(message(""), 0).await;
        at(&phone).during_later_tree = Some((at_reading, |p| p.tree = Err(Unread::ServiceMissing)));
        let began = Instant::now();
        let batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, step, &Reason::KeyboardUnknown);
        assert_eq!(taps(&phone), step);
        assert!(began.elapsed() < Duration::from_secs(5));
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_that_ends_while_it_waits_for_the_field_types_nothing() {
    let (phone, control, seen) = before_a_text(message(""), 8).await;
    let halt = Halt::default();
    let batch = Batch {
        halt: halt.clone(),
        ..seen_steps(seen, [point(), enter("가", Field::Focused)])
    };
    let watched = phone.clone();
    tokio::spawn(async move {
        while at(&watched).trees_read < 4 {
            sleep(Duration::from_millis(5)).await;
        }
        halt.stop();
    });
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::Halted);
}

#[tokio::test(start_paused = true)]
async fn what_can_never_be_typed_or_tapped_is_refused_before_the_first_step() {
    let text = || enter("가", Field::Focused);
    let home = || Step::Go(Go::Home);
    for (all, wrong) in [
        (vec![point(), text(), point()], 2),
        (vec![point(), text(), one_swipe()], 2),
        (vec![point(), one_swipe(), text()], 2),
        (vec![home(), text()], 1),
        (vec![point(), text(), text()], 2),
        (vec![point(), enter("🙂", Field::Focused)], 1),
        (vec![point(), enter("one\ntwo", Field::Focused)], 1),
        (vec![point(), enter(&"가".repeat(5000), Field::Focused)], 1),
        (
            vec![point(), enter("가", Field::Vouched(Layout::Korean))],
            1,
        ),
    ] {
        let (phone, control, seen) = before_a_text(message(""), 0).await;
        let report = control.batch(seen_steps(seen, all)).await;
        assert_eq!(report.stopped.unwrap().step, wrong);
        assert!(at(&phone).events.is_empty());
    }
    // Another app has another screen.
    let (_phone, control, seen) = before_a_text(message(""), 0).await;
    let all = [point(), text(), home(), point()];
    assert_eq!(control.batch(seen_steps(seen, all)).await.stopped, None);
}

/// Three empty fields, on a phone that only gives the text of its screen.
async fn form() -> (Shared, Control, Option<ShotId>) {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.readable = false;
        p.form = ["받는 사람", "제목", "메시지"]
            .map(|name| (name, String::new()))
            .into();
    }
    let control = start(&phone);
    let seen = control.capture().await.unwrap().id;
    (phone, control, Some(seen))
}

/// A tap on this field of the form, while no keyboard is up.
fn on_field(i: usize, press: Press) -> Step {
    Step::Tap {
        target: Target::Point(Point::new(0.5, (320.0 + 80.0 * i as f64) / 800.0).unwrap()),
        press,
    }
}

fn held(phone: &Shared) -> Vec<String> {
    let mut p = at(phone);
    p.leave_form();
    p.form.iter().map(|(_, text)| text.clone()).collect()
}

#[tokio::test(start_paused = true)]
async fn a_text_only_goes_into_the_field_that_was_tapped() {
    // The app gives the keyboard to the last one instead.
    let elsewhere: Then = |p| p.focus(2);
    let once = || vec![on_field(0, Press::Once)];
    let twice = || vec![on_field(0, Press::Twice)];
    for (tapping, up) in [(once(), 1), (twice(), 2)] {
        for goes_elsewhere in [false, true] {
            let (phone, control, seen) = form().await;
            // The second tap of a double tap comes before anything moves.
            at(&phone).form_rises = 0.0;
            if goes_elsewhere {
                at(&phone).after_touches = Some((up, elsewhere));
            }
            let mut batch = tapping.clone();
            batch.push(enter("가", Field::Focused));
            let report = control.batch(seen_steps(seen, batch)).await;
            if goes_elsewhere {
                assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);
            } else {
                assert_eq!(report.stopped, None);
                assert_eq!(held(&phone), ["가", "", ""]);
            }
        }
    }
}

/// The address bar of a browser moves when it gets the keyboard, and selects the address.
#[tokio::test(start_paused = true)]
async fn a_text_goes_into_an_address_bar_that_moves_and_replaces_the_address() {
    let taps = [on_field(0, Press::Once), called("주소")];
    for (tap, text) in taps.into_iter().zip(["서울 날씨", "서울 a"]) {
        let (phone, control, seen) = form().await;
        {
            let mut p = at(&phone);
            p.form = vec![("주소", "example.com".into())];
            p.form_narrows = true;
            p.after_touches = Some((1, |p| {
                p.page.as_mut().unwrap().selected =
                    std::mem::take(&mut p.page.as_mut().unwrap().done);
            }));
        }
        let batch = seen_steps(seen, [tap, enter(text, Field::Focused)]);
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None);
        assert_eq!(held(&phone), [text]);
    }
}

// The centres before and after focus are the ones observed in Safari in #215.
const BAR: [f64; 4] = [16.0, 848.0, 396.0, 40.0];
const EDITING: [f64; 4] = [16.0, 554.0, 308.0, 40.0];

async fn safari_bar(by_name: bool, page: Page) -> (Shared, Control, Batch) {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.readable = false;
        let tree = tree_of(&mut p);
        tree.size = Some((428.0, 926.0));
        tree.app_name = Some("Safari".into());
        tree.elements.clear();
        p.next_page = Some((
            Page {
                frame: Some(BAR),
                ..page
            },
            |p| {
                p.page.as_mut().unwrap().frame = Some(EDITING);
                p.at_arm
                    .push_back(|p| p.page.as_mut().unwrap().frame = Some(BAR));
            },
        ));
        p.after_touches = Some((1, show_page));
    }
    let control = start(&phone);
    let seen = control.capture().await.unwrap().id;
    let tap = if by_name {
        called("주소")
    } else {
        Step::Tap {
            target: Target::Point(Point::new(214.0 / 428.0, 868.0 / 926.0).unwrap()),
            press: Press::Once,
        }
    };
    let batch = Batch {
        show: false,
        ..seen_steps(Some(seen), [tap, enter("서울", Field::Focused)])
    };
    (phone, control, batch)
}

fn address() -> Page {
    Page {
        name: Some("주소".into()),
        selected: "https://old.example".into(),
        identifier: Some("URLField".into()),
        ..Page::default()
    }
}

const SAFARI: &str = "com.apple.mobilesafari";

fn address_tap(named: Named) -> Step {
    let (pick, _) = elements::picker_for_batch(Wanted::Named(named));
    Step::TapRead {
        pick,
        press: Press::Once,
    }
}

// The two native fields Safari reported on an iPhone 13 Pro Max in #215.
fn tab_bar(app: &str, name: &'static str) -> (Shared, Control, Batch) {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.front = Front::App(app.into());
        p.readable = false;
        let tree = tree_of(&mut p);
        tree.size = Some((428.0, 926.0));
        tree.app_name = Some("Safari".into());
        tree.elements.clear();
        p.next_page = Some((
            Page {
                name: Some(name.into()),
                identifier: Some("TabBarItemTitle".into()),
                frame: Some([155.0, 858.0, 119.0, 20.0]),
                ..address()
            },
            |p| {
                let bar = p.page.as_mut().unwrap();
                bar.identifier = Some("URL".into());
                bar.frame = Some([20.0, 550.0, 300.0, 48.0]);
                p.keyboard = Some(Layout::English);
            },
        ));
        p.after_touches = Some((1, show_page));
    }
    let control = start(&phone);
    let batch = Batch {
        expect: Some(Expect::App(app.into())),
        show: false,
        ..steps([
            address_tap(Named::only(name.into(), None)),
            enter("example.com", Field::Focused),
        ])
    };
    (phone, control, batch)
}

#[tokio::test(start_paused = true)]
async fn safari_opens_the_address_for_editing_after_a_named_tap() {
    for name in ["주소", "Address"] {
        let (phone, control, batch) = tab_bar(SAFARI, name);
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None);
        assert_eq!(at(&phone).trees_read, 4);
        assert_eq!(taps(&phone), 1);
        assert_eq!(written(&phone), "example.com");
        let sent = &report.done[1];
        assert_eq!((sent.outcome, &sent.reason), (Outcome::Sent, &None));
        let typed = sent.typed.as_ref().unwrap();
        assert_eq!(typed.verdict, Verdict::Exact);
        assert_eq!((&typed.before, &typed.after), (&None, &None));
    }
}

fn monitored_address(text: &str) -> (Shared, Control, Batch) {
    let (phone, control, mut batch) = tab_bar(SAFARI, "주소");
    batch.steps[1] = enter(text, Field::Focused);
    batch.keep_out.push(BANK.into());
    telling_as(&phone, Front::App(SAFARI.into()));
    {
        let mut p = at(&phone);
        p.heard.as_ref().unwrap().log.reconciled();
        p.stream = None;
        p.front_delay = Duration::from_millis(1100);
        p.read_delay = Duration::from_millis(2300);
    }
    (phone, control, batch)
}

// Replay the iPhone 13 Pro Max timings up to the first key. After lift
// ask directly. The next list and keyboard connection overlap the third scan.
fn slow_address(text: &str) -> (Shared, Control, Batch) {
    let (phone, control, batch) = monitored_address(text);
    {
        let mut p = at(&phone);
        let ms = Duration::from_millis;
        p.arm_delay = ms(76);
        p.eager_tree = true;
        p.read_delay = ms(1510);
        p.front_delay = ms(961);
        p.orientation_delay = ms(506);
        p.release_delay = ms(908);
        p.during_tree = Some(|p| p.read_delay = Duration::from_millis(3234));
        p.during_second_tree = Some(|p| {
            p.read_delay = Duration::from_millis(3201);
            p.front_delay = Duration::from_millis(1403);
        });
        p.during_orientation = Some(|p| {
            p.orientation_delay = Duration::from_millis(377);
            p.during_orientation = Some(|p| p.front_delay = Duration::from_millis(953));
        });
        p.at_arm.push_back(|p| {
            assert!(!p.has_keys);
            p.arm_delay = Duration::from_millis(1181);
        });
        p.at_arm.push_back(keyboard_changed);
    }
    (phone, control, batch)
}

fn keyboard_changed(p: &mut Phone) {
    assert!(p.has_keys);
    p.front_delay = Duration::from_millis(1072);
    cached_change(p);
}

// A cached view can be ambiguous until the next list. No raw app
// arrival, departure or touch is reported by this update.
fn cached_change(p: &Phone) {
    let heard = p.heard.as_ref().unwrap();
    publish_front(
        heard,
        Front::Unclear("two processes".into()),
        FrontLog::record_cached,
    );
    tell(heard, p.front.clone());
    heard.log.reconciled();
}

fn process_state(p: &Phone, id: &str, state: i64) {
    let heard = p.heard.as_ref().unwrap();
    heard.log.process_state(Front::App(id.into()), state, false);
}

// The listener still reports the original app. In particular, no arrival
// precedes a departure of the protected app.
fn interruptions_before_input(front: &'static str) -> [(&'static str, i64); 10] {
    [
        (front, 4),
        (front, 2),
        (front, 1),
        (BANK, 8),
        (BANK, 4),
        ("COM.EXAMPLE.BANK", 2),
        (BANK, 1),
        (APP, 8),
        (APP, 4),
        ("com.apple.WebKit.WebContent.other", 8),
    ]
}

#[tokio::test(start_paused = true)]
async fn webkit_cannot_erase_an_interruption_before_the_first_safari_key() {
    for (id, state) in interruptions_before_input(SAFARI) {
        let (phone, control, batch) = slow_address("example.com");
        let copy = phone.clone();
        let control = control.asking_first(move || {
            let p = at(&copy);
            if p.has_keys {
                process_state(&p, id, state);
                process_state(&p, "com.apple.WebKit.WebContent", 2);
            }
            Ok(())
        });
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &Reason::Interrupted);
    }
}

#[tokio::test(start_paused = true)]
async fn webkit_leaves_after_the_last_safari_key() {
    for text in ["example.com", "안녕Hello"] {
        let (phone, control, batch) = slow_address(text);
        at(&phone).after_typing = Some((text, |p| {
            for state in [4, 4, 2] {
                process_state(p, "com.apple.WebKit.WebContent", state);
            }
        }));
        let report = control.batch(batch).await;
        assert!(at(&phone).after_typing.is_none());
        assert_eq!(report.stopped, None, "{text}");
        assert_eq!(report.done[1].outcome, Outcome::Sent);
        assert_eq!(
            report.done[1].typed.as_ref().unwrap().verdict,
            Verdict::Exact
        );
        assert_eq!(written(&phone), text);
    }
}

#[tokio::test(start_paused = true)]
async fn webkit_does_not_authorize_a_tap_on_a_secure_address_field() {
    for pin in [true, false] {
        let (phone, control, batch) = monitored_address("example.com");
        {
            let mut p = at(&phone);
            let (field, _) = p.next_page.as_mut().unwrap();
            if pin {
                field.identifier = Some("login_pin".into());
            } else {
                field.is_password = true;
            }
            p.during_tree = Some(|p| process_state(p, "com.apple.WebKit.WebContent", 4));
        }
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 0, &Reason::SecureField);
        assert_eq!(taps(&phone), 0);
    }

    // After a legitimate address tap, a web field takes focus instead.
    let (phone, control, batch) = monitored_address("example.com");
    at(&phone).during_second_tree = Some(|p| {
        p.page.as_mut().unwrap().is_web = true;
        process_state(p, "com.apple.WebKit.WebContent", 8);
    });
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::FieldChanged);
    assert_eq!(taps(&phone), 1);
}

#[tokio::test(start_paused = true)]
async fn webkit_cannot_hide_a_lock_or_touch_at_dispatch() {
    for lock in [false, true] {
        for before_key in [false, true] {
            let (phone, control, batch) = monitored_address("example.com");
            let copy = phone.clone();
            let control = control.asking_first(move || {
                let p = at(&copy);
                if p.has_keys == before_key {
                    let heard = p.heard.as_ref().unwrap();
                    if lock {
                        tell(heard, Front::Locked);
                        tell(heard, p.front.clone());
                    } else {
                        heard.log.changed(true);
                    }
                    heard.log.reconciled();
                    process_state(&p, "com.apple.WebKit.GPU", 2);
                }
                Ok(())
            });
            let report = control.batch(batch).await;
            let sent = usize::from(before_key);
            assert_no_key(&phone, &report, sent, &Reason::Interrupted);
            assert_eq!(taps(&phone), sent);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn safari_checks_the_picker_departure_723_ms_after_lift() {
    const PICKER: &str = "com.apple.StickerKit.StickerPickerService";
    for (text, event) in [
        ("example.com", PICKER),
        ("안녕Hello", PICKER),
        ("example.com", APP),
        ("안녕Hello", BANK),
        ("example.com", "com.apple.MobileSMS"),
        ("example.com", "com.apple.Preferences"),
        ("example.com", "switch"),
        ("example.com", "lock"),
        ("example.com", "touch"),
        ("example.com", "login_pin"),
        ("example.com", "secure"),
        ("example.com", "web"),
    ] {
        let (phone, control, mut batch) = slow_address(text);
        batch
            .keep_out
            .extend(["com.apple.MobileSMS".into(), "com.apple.Preferences".into()]);
        let notify = async {
            let ms = Duration::from_millis;
            let start = Instant::now();
            while !at(&phone).events.contains(&Event::Up) {
                assert!(start.elapsed() < Duration::from_secs(15), "missing lift");
                sleep(ms(10)).await;
            }
            let lifted = at(&phone).times[1];
            tokio::time::sleep_until(lifted + ms(723)).await;
            let mut p = at(&phone);
            assert_eq!(p.events, [Event::Down, Event::Up]);
            assert_eq!(p.front, Front::App(SAFARI.into()));
            let heard = p.heard.as_ref().unwrap();
            match event {
                "switch" => tell(heard, Front::App(APP.into())),
                "lock" => tell(heard, Front::Locked),
                "touch" => heard.log.changed(true),
                "login_pin" => p.page.as_mut().unwrap().identifier = Some(event.into()),
                "secure" => p.page.as_mut().unwrap().is_password = true,
                "web" => p.page.as_mut().unwrap().is_web = true,
                PICKER => {}
                id => heard.log.app_state(Front::App(id.into()), false, false),
            }
            let heard = p.heard.as_ref().unwrap();
            heard.log.app_state(Front::App(PICKER.into()), false, false);
            publish_front(heard, p.front.clone(), FrontLog::record_cached);
        };
        let (report, ()) = tokio::join!(control.batch(batch), notify);
        assert_eq!(taps(&phone), 1);
        if event == PICKER {
            assert_eq!(report.stopped, None, "{text}");
            assert_eq!(report.done[1].outcome, Outcome::Sent);
            assert_eq!(written(&phone), text);
        } else {
            let why = match event {
                "login_pin" | "secure" => Reason::SecureField,
                "web" => Reason::FieldChanged,
                _ => Reason::Interrupted,
            };
            assert_no_key(&phone, &report, 1, &why);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn safari_verifies_the_editor_after_a_change_during_tap_delivery() {
    for text in ["example.com", "안녕Hello"] {
        for pause in [false, true] {
            let (phone, control, mut batch) = slow_address(text);
            if pause {
                batch
                    .steps
                    .insert(1, Step::Pause(Duration::from_millis(100)));
            }
            at(&phone).after_touches = Some((1, |p| {
                show_page(p);
                cached_change(p);
            }));
            let report = control.batch(batch).await;
            assert_eq!(report.stopped, None, "pause={pause}");
            assert_eq!(written(&phone), text);
            assert_eq!(taps(&phone), 1);
            assert_eq!(
                report.done.last().unwrap().typed.as_ref().unwrap().verdict,
                Verdict::Exact
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn safari_preserves_a_veto_during_the_first_focus_scan_without_logging_details() {
    let list: Then = |p| tell(p.heard.as_ref().unwrap(), Front::Unclear("private".into()));
    let app: Then = |p| tell(p.heard.as_ref().unwrap(), Front::App(APP.into()));
    let protected: Then = |p| tell(p.heard.as_ref().unwrap(), Front::App(BANK.into()));
    let lock: Then = |p| tell(p.heard.as_ref().unwrap(), Front::Locked);
    for (event, note) in [
        (list, "typing interrupted by unclear foreground"),
        (app, "typing interrupted by app"),
        (protected, "typing interrupted by app"),
        (lock, "typing interrupted by lock"),
    ] {
        let (phone, control, batch) = slow_address("example.com");
        at(&phone).slow_read = Some(SlowRead {
            number: 2,
            quick: false,
            elapsed: Duration::from_millis(4445),
            no_data: false,
        });
        at(&phone).during_later_tree = Some((2, event));
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &Reason::Interrupted);
        let p = at(&phone);
        assert_eq!((p.trees_read, p.times_armed), (2, 1));
        assert_eq!(p.notes, [note]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_silent_switch_during_tap_delivery_prevents_the_first_focus_scan() {
    let (phone, control, batch) = monitored_address("example.com");
    at(&phone).after_touches = Some((1, |p| {
        show_page(p);
        p.front = Front::App(BANK.into());
    }));
    let report = control.batch(batch).await;
    assert!(report.stopped.is_some());
    assert!(key_downs(&phone).is_empty());
    assert_eq!(at(&phone).trees_read, 1);
}

#[tokio::test(start_paused = true)]
async fn safari_rechecks_web_content_after_the_address_read_finishes_first() {
    fn switch<const STATE: i64>(p: &mut Phone) {
        assert_eq!(p.trees_read, 3);
        let field = p.page.as_mut().unwrap();
        field.is_web = true;
        field.is_password = true;
        process_state(p, "com.apple.WebKit.WebContent", STATE);
    }
    let same: Then = |p| process_state(p, "com.apple.WebKit.WebContent", 8);
    let pin: Then = |p| {
        p.page.as_mut().unwrap().identifier = Some("login_pin".into());
        process_state(p, "com.apple.WebKit.WebContent", 2);
    };
    for (change, secure) in [
        (switch::<8> as Then, true),
        (switch::<4>, true),
        (switch::<2>, true),
        (switch::<1>, true),
        (pin, true),
        (same, false),
    ] {
        let (phone, control, batch) = slow_address("7");
        at(&phone).slow_read = Some(SlowRead {
            number: 3,
            quick: false,
            elapsed: Duration::from_millis(200),
            no_data: false,
        });
        *at(&phone).at_arm.back_mut().unwrap() = change;
        let report = control.batch(batch).await;
        assert!(at(&phone).at_arm.is_empty());
        if secure {
            assert_no_key(&phone, &report, 1, &Reason::SecureField);
            assert_eq!(at(&phone).trees_read, 4);
        } else {
            assert_eq!(report.stopped, None);
            assert_eq!(report.done[1].outcome, Outcome::Sent);
            assert_eq!(written(&phone), "7");
            assert_eq!(at(&phone).trees_read, 5);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn safari_cannot_ignore_web_content_during_the_final_key_permit() {
    let (phone, control, batch) = slow_address("7");
    let copy = phone.clone();
    let control = control.asking_first(move || {
        let mut p = at(&copy);
        if p.has_keys {
            p.page.as_mut().unwrap().is_password = true;
            process_state(&p, "COM.APPLE.WEBKIT.WEBCONTENT", 8);
        }
        Ok(())
    });
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::Interrupted);
}

#[tokio::test(start_paused = true)]
async fn safari_rechecks_an_input_ui_change_without_an_app_transition() {
    for (text, secure) in [("example.com", false), ("안녕Hello", false), ("7", true)] {
        let (phone, control, batch) = slow_address(text);
        at(&phone).slow_read = Some(SlowRead {
            number: 3,
            quick: false,
            elapsed: Duration::from_millis(200),
            no_data: false,
        });
        let change: Then = |p| {
            assert_eq!(p.trees_read, 3);
            p.heard.as_ref().unwrap().log.keyboard_changed();
        };
        *at(&phone).at_arm.back_mut().unwrap() = if secure {
            |p| {
                p.heard.as_ref().unwrap().log.keyboard_changed();
                p.page.as_mut().unwrap().identifier = Some("login_pin".into());
            }
        } else {
            change
        };
        let report = control.batch(batch).await;
        if secure {
            assert_no_key(&phone, &report, 1, &Reason::SecureField);
            assert_eq!(at(&phone).trees_read, 4);
        } else {
            assert_eq!(report.stopped, None);
            assert_eq!(written(&phone), text);
            assert_eq!(at(&phone).trees_read, if text.is_ascii() { 5 } else { 7 });
        }
    }
}

#[tokio::test(start_paused = true)]
async fn safari_cannot_use_an_address_read_before_the_keyboard_changed() {
    fn changed(p: &mut Phone) -> &mut Page {
        assert_eq!(
            p.trees_read, 3,
            "AX must finish before the keyboard connects"
        );
        keyboard_changed(p);
        p.page.as_mut().unwrap()
    }
    let pin: Then = |p| changed(p).identifier = Some("login_pin".into());
    let secure: Then = |p| changed(p).is_password = true;
    let web: Then = |p| changed(p).is_web = true;
    for (change, why) in [
        (pin, Reason::SecureField),
        (secure, Reason::SecureField),
        (web, Reason::FieldChanged),
    ] {
        let (phone, control, batch) = slow_address("7");
        at(&phone).slow_read = Some(SlowRead {
            number: 3,
            quick: false,
            elapsed: Duration::from_millis(200),
            no_data: false,
        });
        *at(&phone).at_arm.back_mut().unwrap() = change;
        let report = control.batch(batch).await;
        assert_eq!(key_downs(&phone).len(), 0, "{why:?}");
        assert_no_key(&phone, &report, 1, &why);
        assert_eq!(at(&phone).trees_read, 4);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_cannot_ignore_a_focus_notification_after_the_last_reading() {
    for (ambiguous, missing) in [(false, false), (true, false), (true, true)] {
        let (phone, control, batch) = slow_address("7");
        if !ambiguous {
            at(&phone).at_arm.pop_back();
        }
        at(&phone).omit_ids_at = missing.then_some(3);
        at(&phone).during_orientation = Some(|p| {
            p.during_orientation = Some(|p| p.heard.as_ref().unwrap().log.changed(false));
        });
        let report = control.batch(batch).await;
        assert!(at(&phone).during_orientation.is_none());
        assert_eq!(key_downs(&phone).len(), 0);
        assert_no_key(&phone, &report, 1, &Reason::Interrupted);
        assert_eq!(at(&phone).notes, ["typing interrupted by focus or layout"]);
    }
    let (phone, control, batch) = slow_address("7");
    let copy = phone.clone();
    let control = control.asking_first(move || {
        let p = at(&copy);
        if p.has_keys {
            p.heard.as_ref().unwrap().log.changed(false);
        }
        Ok(())
    });
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::Interrupted);
}

#[tokio::test(start_paused = true)]
async fn safari_checks_focus_even_when_arming_starts_the_first_listener() {
    for focus in [false, true] {
        let (phone, control, batch) = tab_bar(SAFARI, "주소");
        at(&phone).during_later_tree = Some((3, |p| {
            assert!(p.heard.is_none());
            let heard = Publisher::default();
            tell(&heard, p.front.clone());
            heard.log.reconciled();
            p.heard = Some(heard);
        }));
        if focus {
            at(&phone).during_orientation = Some(|p| {
                p.during_orientation = Some(|p| p.heard.as_ref().unwrap().log.changed(false));
            });
        }
        let report = control.batch(batch).await;
        if focus {
            assert_eq!(key_downs(&phone).len(), 0);
            assert_no_key(&phone, &report, 1, &Reason::Interrupted);
        } else {
            assert_eq!(report.stopped, None);
            assert_eq!(written(&phone), "example.com");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn safari_stops_if_the_replacement_reading_is_already_stale() {
    let focus: Then = |p| p.heard.as_ref().unwrap().log.changed(false);
    for change in [focus, keyboard_changed] {
        let (phone, control, batch) = slow_address("7");
        at(&phone).during_later_tree = Some((4, change));
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &Reason::Interrupted);
        assert_eq!(at(&phone).trees_read, 4);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_keeps_the_address_through_keyboard_preparation() {
    for (text, lists, reads) in [("example.com", 5, 4), ("안녕Hello", 8, 6)] {
        for (protect, retry, changed) in [
            (true, false, false),
            (true, false, true),
            (false, false, true),
            (true, true, true),
        ] {
            let (phone, control, mut batch) = slow_address(text);
            if !changed {
                *at(&phone).at_arm.back_mut().unwrap() =
                    |p| p.front_delay = Duration::from_millis(1072);
            }
            if !protect {
                batch.keep_out.clear();
            }
            at(&phone).omit_ids_at = retry.then_some(3);
            let start = Instant::now();
            let report = control.batch(batch).await;
            let elapsed = start.elapsed();
            assert_eq!(report.stopped, None, "{text}, retry={retry}, {elapsed:?}");
            assert_eq!(taps(&phone), 1);
            assert_eq!(written(&phone), text);
            assert_eq!(report.done[1].outcome, Outcome::Sent);
            assert_eq!(
                report.done[1].typed.as_ref().unwrap().verdict,
                Verdict::Exact
            );
            let first = key_downs(&phone)[0] - start;
            // Only the scan requested after the change can authorize a
            // key. Missing IDs share that scan and the same direct check.
            let expected = Duration::from_millis(if text.is_ascii() { 12909 } else { 13309 })
                + Duration::from_millis(if changed { 3201 } else { 0 });
            assert!(
                first.abs_diff(expected) < Duration::from_millis(25),
                "{first:?}"
            );
            let p = at(&phone);
            assert!(p.at_arm.is_empty());
            assert_eq!(p.orientation_requests, if text.is_ascii() { 2 } else { 3 });
            assert_eq!(p.monitor_checks, 0);
            assert_eq!(p.questions, lists);
            assert_eq!(p.trees_read, reads + usize::from(changed));
            println!(
                "{text}, protected={protect}, changed={changed}, retry={retry}, first key {first:?}, total {elapsed:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn safari_keyboard_preparation_cannot_hide_an_interruption() {
    // A new baseline, even after another ambiguous publication, must
    // preserve a veto from before the latest matching field reading.
    fn return_to_safari(p: &mut Phone, other: Option<Front>) {
        let heard = p.heard.as_ref().unwrap();
        match other {
            Some(front) => tell(heard, front),
            None => heard.log.changed(true),
        }
        cached_change(p);
    }
    let touch: Then = |p| return_to_safari(p, None);
    let lock: Then = |p| return_to_safari(p, Some(Front::Locked));
    let leave: Then = |p| return_to_safari(p, Some(Front::App(APP.into())));
    let protected: Then = |p| return_to_safari(p, Some(Front::App(BANK.into())));
    let pin: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    let list: Then = |p| return_to_safari(p, Some(Front::Unclear("2 processes at once".into())));
    for event in [touch, lock, leave, protected, list] {
        for retry in [false, true] {
            let (phone, control, batch) = slow_address("안녕Hello");
            at(&phone).omit_ids_at = retry.then_some(3);
            at(&phone).during_later_tree = Some((if retry { 4 } else { 3 }, event));
            let report = control.batch(batch).await;
            assert_eq!(taps(&phone), 1);
            assert_no_key(&phone, &report, 1, &Reason::Interrupted);
        }
    }
    for reading in [3, 4] {
        let (phone, control, batch) = slow_address("example.com");
        at(&phone).omit_ids_at = (reading == 4).then_some(3);
        at(&phone).during_later_tree = Some((reading, pin));
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &Reason::SecureField);
    }
    // No field comparison follows orientation. A direct answer alone
    // cannot clear even a transient change after the last reading.
    let (phone, control, batch) = slow_address("example.com");
    at(&phone).during_orientation = Some(|p| {
        p.during_orientation = Some(|p| {
            cached_change(p);
            p.page.as_mut().unwrap().identifier = Some("login_pin".into());
        });
    });
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::Interrupted);
}

#[tokio::test(start_paused = true)]
async fn safari_monitored_tap_and_type() {
    for (text, lists, reads) in [("example.com", 5, 4), ("안녕Hello", 8, 6)] {
        let (phone, control, batch) = monitored_address(text);
        let began = Instant::now();
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None);
        assert_eq!(written(&phone), text);
        let p = at(&phone);
        println!(
            "{text} {:?}, {} process lists, {} readings, {} monitor checks",
            began.elapsed(),
            p.questions,
            p.trees_read,
            p.monitor_checks
        );
        // Direct checks surround the tap. Each keyboard connection has its
        // own check, a renewal after the slow scan and a check before down.
        assert_eq!(
            (p.questions, p.trees_read, p.monitor_checks),
            (lists, reads, 0)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn safari_rechecks_missing_address_ids() {
    // First arm, Caps Lock probe, second arm and final comparison.
    for reading in 3..=6 {
        let (phone, control, batch) = monitored_address("안녕Hello");
        at(&phone).omit_ids_at = Some(reading);
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None, "reading {reading}");
        assert_eq!(written(&phone), "안녕Hello");
        assert_eq!(at(&phone).trees_read, 7);
        assert_eq!(
            report.done[1].typed.as_ref().unwrap().verdict,
            Verdict::Exact
        );
    }
}

#[tokio::test(start_paused = true)]
async fn safari_never_types_past_a_conflicting_address_reading() {
    let secret: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    let other: Then = |p| p.page.as_mut().unwrap().identifier = Some("other".into());
    let secure: Then = |p| p.page.as_mut().unwrap().is_password = true;
    let renamed: Then = |p| p.page.as_mut().unwrap().name = Some("Search".into());
    let moved: Then = |p| p.page.as_mut().unwrap().frame.as_mut().unwrap()[1] += 1.0;
    let resized: Then = |p| p.page.as_mut().unwrap().frame.as_mut().unwrap()[3] += 1.0;
    let app: Then = |p| tree_of(p).app_name = Some("Another".into());
    let second: Then = |p| tree_of(p).elements.push(message("").element(None));
    let lost: Then = |p| p.next_page = Some((p.page.take().unwrap(), |_| {}));
    let missing_again: Then = |p| p.omit_ids_at = Some(5);
    for (reading, change, why) in [
        (4, secure, Reason::SecureField),
        (4, renamed, Reason::FieldChanged),
        (4, moved, Reason::FieldChanged),
        (4, resized, Reason::FieldChanged),
        (4, app, Reason::FieldChanged),
        (4, second, Reason::FieldUnclear),
        (4, lost, Reason::FieldUnclear),
        (5, missing_again, Reason::FieldUnclear),
        (5, secret, Reason::SecureField),
        (5, other, Reason::FieldChanged),
        (5, moved, Reason::FieldChanged),
        (5, secure, Reason::SecureField),
    ] {
        let (phone, control, batch) = monitored_address("안녕Hello");
        at(&phone).omit_ids_at = Some(4);
        at(&phone).during_later_tree = Some((reading, change));
        let report = control.batch(batch).await;
        assert_eq!(stop(&report), (1, Outcome::Unknown, why));
        assert_eq!(at(&phone).trees_read, reading);
        assert_eq!((key_downs(&phone).len(), caps_presses(&phone)), (1, 1));
    }
}

#[tokio::test(start_paused = true)]
async fn safari_monitored_typing_stops_on_touch_lock_or_departure() {
    let touch: Then = |p| p.heard.as_ref().unwrap().log.changed(true);
    let lock: Then = |p| tell(p.heard.as_ref().unwrap(), Front::Locked);
    let back: Then = |p| {
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::App(BANK.into()));
        tell(heard, p.front.clone());
        heard.log.reconciled();
    };
    for event in [touch, lock, back] {
        for reading in 1..=6 {
            let (phone, control, batch) = monitored_address("안녕Hello");
            at(&phone).omit_ids_at = Some(4);
            at(&phone).during_later_tree = Some((reading, event));
            let report = control.batch(batch).await;
            assert!(report.stopped.is_some(), "reading {reading}");
            assert_eq!(taps(&phone), usize::from(reading > 1));
            assert_eq!(key_downs(&phone).len(), usize::from(reading > 3));
        }
    }
    let (phone, control, mut batch) = monitored_address("example.com");
    batch
        .steps
        .insert(1, Step::Pause(Duration::from_millis(100)));
    at(&phone).after_touches = Some((1, |p| {
        show_page(p);
        p.heard.as_ref().unwrap().log.changed(true);
    }));
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 2, &Reason::Interrupted);
}

#[tokio::test(start_paused = true)]
async fn safari_checks_expired_arming_before_orientation_can_hide_a_departure() {
    let (phone, control, batch) = monitored_address("7");
    at(&phone).slow_read = Some(SlowRead {
        number: 3,
        quick: false,
        elapsed: Duration::from_millis(3300),
        no_data: false,
    });
    // The listener keeps reporting Safari. By the last check before key
    // down, the phone would be back in Safari with a different editor.
    at(&phone).during_later_tree = Some((3, |p| {
        p.front = Front::App(BANK.into());
        p.during_orientation = Some(|p| {
            p.front = Front::App(SAFARI.into());
            p.page.as_mut().unwrap().identifier = Some("login_pin".into());
        });
    }));
    let report = control.batch(batch).await;
    assert_no_key(
        &phone,
        &report,
        1,
        &Reason::KeptOut(Front::App(BANK.into())),
    );
    assert!(at(&phone).during_orientation.is_some());
}

#[tokio::test(start_paused = true)]
async fn focused_id_retry_checks_the_app_and_touch_history_before_any_key() {
    let lock: Then = |p| p.front = Front::Locked;
    let leave: Then = |p| p.front = Front::App(SAFARI.into());
    let touch: Then = |p| {
        let log = &p.heard.as_ref().unwrap().log;
        log.changed(true);
        log.reconciled();
    };
    let wrong = |actual| Reason::WrongApp {
        expected: here().unwrap(),
        actual,
    };
    for (change, why, protect) in [
        (lock, wrong(Front::Locked), false),
        (leave, wrong(Front::App(SAFARI.into())), false),
        (touch, Reason::Interrupted, true),
    ] {
        let phone = phone();
        telling_as(&phone, Front::App(APP.into()));
        {
            let mut p = at(&phone);
            p.heard.as_ref().unwrap().log.reconciled();
            p.page = Some(Page {
                identifier: Some("editor".into()),
                ..message("")
            });
            p.keyboard = Some(Layout::English);
            p.omit_ids_at = Some(2);
            p.during_later_tree = Some((3, change));
        }
        let mut batch = steps([enter("7", Field::Focused)]);
        batch.show = false;
        if protect {
            batch.keep_out.push(BANK.into());
        }
        let report = start(&phone).batch(batch).await;
        assert_eq!(at(&phone).trees_read, 3);
        assert_no_key(&phone, &report, 0, &why);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_direct_checks_overrule_a_stale_monitor_before_tap_and_keys() {
    let (phone, control, batch) = monitored_address("example.com");
    at(&phone).front_delay = Duration::from_millis(3100);
    let report = control.batch(batch).await;
    assert_eq!(stop(&report).2, Reason::TooSlow);
    assert_eq!(taps(&phone), 0);
    for reading in [1, 3, 5] {
        let (phone, control, batch) = monitored_address("안녕Hello");
        at(&phone).during_later_tree = Some((reading, |p| p.front = Front::App(BANK.into())));
        let report = control.batch(batch).await;
        assert_eq!(stop(&report).2, Reason::KeptOut(Front::App(BANK.into())));
        assert_eq!(taps(&phone), usize::from(reading > 1));
        assert_eq!(key_downs(&phone).len(), usize::from(reading == 5));
    }
}

#[tokio::test(start_paused = true)]
async fn safari_requires_the_caller_to_name_the_address() {
    let by_type = Named::by_type(elements::Kind::TextField).unwrap();
    // Even a custom picker that happens to choose this element supplies no name.
    for tap in [address_tap(by_type), called("주소")] {
        let (phone, control, mut batch) = tab_bar(SAFARI, "주소");
        batch.steps[0] = tap;
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &Reason::FieldChanged);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_rejects_a_second_field_even_with_another_name() {
    let another: Then = |p| {
        let mut field = message("").element(None);
        field.traits = Some(1 << 18);
        tree_of(p).elements.push(field);
        // A later clean reading must not erase this one.
        p.during_tree = Some(|p| tree_of(p).elements.clear());
    };
    for reading in 1..=5 {
        let (phone, control, mut batch) = tab_bar(SAFARI, "Address");
        batch.steps.push(Step::Key(Key::Left));
        at(&phone).during_later_tree = Some((reading, another));
        let report = control.batch(batch).await;
        match reading {
            1 | 3 => assert_no_key(&phone, &report, 1, &Reason::FieldChanged),
            2 => assert_no_key(&phone, &report, 1, &Reason::FieldUnclear),
            4 => assert_eq!(stop(&report), (1, Outcome::Unknown, Reason::FieldChanged)),
            _ => assert_eq!(stop(&report), (2, Outcome::NotSent, Reason::FieldUnclear)),
        }
        assert_eq!(presses(&phone, keys::Stroke::LEFT), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_cannot_hand_the_address_to_a_web_field() {
    for reading in 1..=5 {
        let (phone, control, mut batch) = tab_bar(SAFARI, "주소");
        batch.steps.push(Step::Key(Key::Left));
        at(&phone).during_later_tree = Some((reading, |p| {
            if let Some((field, _)) = &mut p.next_page {
                field.is_web = true;
            } else {
                p.page.as_mut().unwrap().is_web = true;
            }
        }));
        let report = control.batch(batch).await;
        match reading {
            1..=3 => assert_no_key(&phone, &report, 1, &Reason::FieldChanged),
            4 => assert_eq!(stop(&report), (1, Outcome::Unknown, Reason::FieldChanged)),
            _ => assert_eq!(stop(&report), (2, Outcome::NotSent, Reason::FieldUnclear)),
        }
        assert_eq!(presses(&phone, keys::Stroke::LEFT), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_cannot_retry_past_an_unfocused_web_field() {
    for reading in [2, 4] {
        let (phone, control, mut batch) = tab_bar(SAFARI, "주소");
        batch.steps.push(Step::Key(Key::Left));
        at(&phone).during_later_tree = Some((reading, |p| {
            // Only this reading loses the cursor and shows a web field.
            let mut page = p.page.take().unwrap();
            page.is_web = true;
            p.next_page = Some((page, |_| {}));
            p.during_tree = Some(|p| {
                let (mut page, _) = p.next_page.take().unwrap();
                page.is_web = false;
                p.page = Some(page);
            });
        }));
        let report = control.batch(batch).await;
        if reading == 2 {
            assert_no_key(&phone, &report, 1, &Reason::FieldChanged);
        } else {
            assert_eq!(stop(&report), (1, Outcome::Unknown, Reason::FieldChanged));
        }
        assert_eq!(presses(&phone, keys::Stroke::LEFT), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_checks_the_editor_even_when_looking_at_the_keyboard_layout() {
    let (phone, control, mut batch) = tab_bar(SAFARI, "주소");
    batch.steps[1] = enter("가", Field::Focused);
    at(&phone).during_later_tree = Some((4, |p| {
        p.page.as_mut().unwrap().is_web = true;
        p.during_tree = Some(|p| p.page.as_mut().unwrap().is_web = false);
    }));
    let report = control.batch(batch).await;
    assert_eq!(stop(&report), (1, Outcome::Unknown, Reason::FieldChanged));
    assert_eq!(caps_presses(&phone), 1);
    assert_eq!(key_downs(&phone).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn safari_checks_the_actual_front_after_reading_the_armed_field() {
    const PRIVATE: &str = "com.example.private";
    for (stale_news, protected) in [(false, true), (true, true), (true, false)] {
        let (phone, control, mut batch) = tab_bar(SAFARI, "주소");
        let actual = Front::App(PRIVATE.into());
        let why = if protected {
            batch.keep_out.push(PRIVATE.into());
            Reason::KeptOut(actual)
        } else {
            Reason::WrongApp {
                expected: Expect::App(SAFARI.into()),
                actual,
            }
        };
        if stale_news {
            telling_as(&phone, Front::App(SAFARI.into()));
        }
        // The simultaneous foreground request has already seen Safari. The
        // accessibility root and the listener give no hint of the switch.
        at(&phone).during_later_tree = Some((3, |p| p.front = Front::App(PRIVATE.into())));
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &why);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_address_activation_cannot_authorize_another_field() {
    let secret: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    let password: Then = |p| p.page.as_mut().unwrap().is_password = true;
    let other: Then = |p| p.page.as_mut().unwrap().identifier = Some("other".into());
    let renamed: Then = |p| p.page.as_mut().unwrap().name = Some("Search".into());
    for (change, why) in [
        (secret, Reason::SecureField),
        (password, Reason::SecureField),
        (other, Reason::FieldChanged),
        (renamed, Reason::FieldChanged),
    ] {
        for reading in [2, 3] {
            let (phone, control, batch) = tab_bar(SAFARI, "주소");
            at(&phone).during_later_tree = Some((reading, change));
            let report = control.batch(batch).await;
            assert_no_key(&phone, &report, 1, &why);
            assert_eq!(at(&phone).trees_read, reading);
        }
    }

    // Even an app calling itself Safari must have the right bundle ID.
    for (app, name) in [(APP, "주소"), (SAFARI, "Search")] {
        let (phone, control, batch) = tab_bar(app, name);
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &Reason::FieldChanged);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_needs_one_clear_native_address_field_and_a_new_keyboard() {
    let already_open: Then = |p| p.keyboard = Some(Layout::English);
    let no_keys: Then = |p| p.keyboard = None;
    let gaps: Then = |p| tree_of(p).has_gaps = true;
    let no_ids: Then = |p| tree_of(p).has_ids = false;
    let twin: Then = |p| {
        let mut field = address().element(None);
        field.traits = Some(1 << 18);
        tree_of(p).elements.push(field);
    };
    let two_cursors: Then = |p| tree_of(p).elements.push(message("").element(None));
    let secure_cursor: Then = |p| {
        let mut field = message("").element(None);
        field.identifier = Some("login_pin".into());
        tree_of(p).elements.push(field);
    };
    for (reading, change, why) in [
        (1, already_open, Reason::FieldChanged),
        (2, no_keys, Reason::FieldChanged),
        (2, gaps, Reason::FieldChanged),
        (2, no_ids, Reason::FieldUnclear),
        (2, twin, Reason::FieldUnclear),
        (2, two_cursors, Reason::FieldUnclear),
        (2, secure_cursor, Reason::SecureField),
    ] {
        let (phone, control, batch) = tab_bar(SAFARI, "주소");
        at(&phone).during_later_tree = Some((reading, change));
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &why);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_must_keep_the_editor_identifier_through_readback() {
    for (reading, outcome) in [(3, Outcome::NotSent), (4, Outcome::Unknown)] {
        let (phone, control, mut batch) = tab_bar(SAFARI, "주소");
        batch.steps.push(Step::Key(Key::Left));
        at(&phone).during_later_tree = Some((reading, |p| {
            p.page.as_mut().unwrap().identifier = Some("TabBarItemTitle".into());
        }));
        let report = control.batch(batch).await;
        assert_eq!(stop(&report), (1, outcome, Reason::FieldChanged));
        assert_eq!(presses(&phone, keys::Stroke::LEFT), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn safari_replaces_the_withheld_address_after_the_bar_moves_twice() {
    for by_name in [false, true] {
        let (phone, control, batch) = safari_bar(by_name, address()).await;
        let reads = at(&phone).reads;
        let report = control.batch(batch).await;
        assert_eq!(report.stopped, None);
        assert_eq!(at(&phone).trees_read, 4);
        // Only a raw point needs a separate coverage check before the tap.
        assert_eq!(at(&phone).reads, reads + usize::from(!by_name));
        assert_eq!(written(&phone), "서울");
        let sent = &report.done[1];
        assert_eq!((sent.outcome, &sent.reason), (Outcome::Sent, &None));
        let typed = sent.typed.as_ref().unwrap();
        assert_eq!(typed.verdict, Verdict::Exact);
        assert_eq!((&typed.before, &typed.after), (&None, &None));
        let tree = control.read_tree(Read::default()).await.unwrap();
        let bar = &tree.elements[0];
        assert_eq!(bar.value_status, tree::ValueStatus::Withheld);
        assert!(bar.value.is_none());
        assert!(!tree.short().contains("서울"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_sole_search_field_can_move_by_its_identifier_without_a_name() {
    let page = Page {
        name: None,
        is_search: true,
        ..address()
    };
    let (phone, control, batch) = safari_bar(false, page).await;
    let report = control.batch(batch).await;
    assert_eq!(report.stopped, None);
    assert_eq!(
        report.done[1].typed.as_ref().unwrap().verdict,
        Verdict::Exact
    );
    assert_eq!(written(&phone), "서울");
}

#[tokio::test(start_paused = true)]
async fn a_missing_value_is_checked_again_and_never_treated_as_an_empty_field() {
    for missing in [false, true] {
        let page = Page {
            identifier: None,
            omit_value_at: Some(4),
            ..address()
        };
        let (phone, control, mut batch) = safari_bar(true, page).await;
        if missing {
            batch.steps.push(Step::Key(Key::Left));
            at(&phone).during_later_tree =
                Some((4, |p| p.page.as_mut().unwrap().omits_value = true));
        }
        let report = control.batch(batch).await;
        assert_eq!(written(&phone), "서울");
        assert_eq!(at(&phone).trees_read, 5);
        if missing {
            assert_eq!(stop(&report), (1, Outcome::Sent, Reason::NotConfirmed));
            assert!(!report.stopped.unwrap().report.is_partial());
            assert_eq!(presses(&phone, keys::Stroke::LEFT), 0);
        } else {
            assert_eq!(report.stopped, None);
            assert_eq!(
                report.done[1].typed.as_ref().unwrap().verdict,
                Verdict::Exact
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_moving_address_bar_never_vouches_for_another_field_or_app() {
    let different: Then = |p| p.page.as_mut().unwrap().identifier = Some("other".into());
    let secret: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    let password: Then = |p| p.page.as_mut().unwrap().is_password = true;
    let app: Then = |p| tree_of(p).app_name = Some("Another".into());
    let protected: Then = |p| tree_of(p).app_name = Some("com.example.private".into());
    for (change, why) in [
        (different, Reason::FieldChanged),
        (secret, Reason::SecureField),
        (password, Reason::SecureField),
        (app, Reason::FieldChanged),
        (protected, Reason::ScreenMoved),
    ] {
        for reading in [2, 3] {
            let (phone, control, mut batch) = safari_bar(false, address()).await;
            batch.keep_out.push("com.example.private".into());
            at(&phone).during_later_tree = Some((reading, change));
            let report = control.batch(batch).await;
            assert_no_key(&phone, &report, 1, &why);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_protected_root_stops_typing_even_when_its_tree_is_empty() {
    let (phone, control, mut batch) = safari_bar(true, address()).await;
    batch.keep_out.push("com.example.private".into());
    at(&phone).during_later_tree = Some((3, |p| {
        tree_of(p).app_name = Some("com.example.private".into());
        p.page = None;
        p.keyboard = None;
        p.during_tree = Some(|p| {
            tree_of(p).app_name = Some("Safari".into());
            p.page = Some(address());
            p.keyboard = Some(Layout::Korean);
        });
    }));
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::ScreenMoved);
    assert_eq!(at(&phone).trees_read, 3);
}

#[tokio::test(start_paused = true)]
async fn a_withheld_address_still_needs_the_right_field_and_the_right_text() {
    let other: Then = |p| p.page.as_mut().unwrap().identifier = Some("other".into());
    let password: Then = |p| p.page.as_mut().unwrap().is_password = true;
    let wrong: Then = |p| p.page.as_mut().unwrap().replaces = Some(("서울", "another value"));
    for (change, outcome, reason) in [
        (other, Outcome::Unknown, Reason::FieldChanged),
        (password, Outcome::Unknown, Reason::SecureField),
        (wrong, Outcome::Sent, Reason::OtherText),
    ] {
        let (phone, control, mut batch) = safari_bar(true, address()).await;
        batch.steps.push(Step::Key(Key::Left));
        at(&phone).during_later_tree = Some((4, change));
        let report = control.batch(batch).await;
        assert_eq!(stop(&report), (1, outcome, reason));
        assert_eq!(presses(&phone, keys::Stroke::LEFT), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_short_reminder_can_reveal_a_button_at_the_right_of_the_only_field() {
    for ambiguous in [false, true] {
        let (phone, control, seen) = on_a_page(Page::default(), Layout::Korean).await;
        tree_of(&mut at(&phone)).app_name = Some("Reminders".into());
        if ambiguous {
            let mut other = Page::default().element(None);
            other.traits = Some(1 << 18);
            other.frame = Some([20.0, 200.0, 300.0, 40.0]);
            tree_of(&mut at(&phone)).elements.push(other);
        }
        at(&phone).during_second_tree = Some(|p| {
            p.page.as_mut().unwrap().frame = Some([20.0, 100.0, 252.0, 40.0]);
        });
        let report = control
            .type_text(vouched("내일", Layout::Korean, seen))
            .await;
        assert_eq!(written(&phone), "내일");
        if ambiguous {
            assert_eq!(
                (report.outcome, report.reason),
                (Outcome::Unknown, Some(Reason::FieldChanged))
            );
        } else {
            assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
            assert_eq!(report.typed.unwrap().verdict, Verdict::Exact);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_point_can_distinguish_two_titles_while_the_one_it_hit_narrows() {
    let title = Page {
        name: Some("Title".into()),
        ..Page::default()
    };
    let mut other = title.element(None);
    other.frame = Some([0.0, 100.0, 12.0, 40.0]);
    other.traits = Some(1 << 18);
    let (phone, control, batch) = safari_bar(false, title).await;
    tree_of(&mut at(&phone)).elements.push(other);
    let report = control.batch(batch).await;
    assert_eq!(report.stopped, None);
    assert_eq!(written(&phone), "서울");
}

#[tokio::test(start_paused = true)]
async fn a_short_prefix_in_a_resized_unlabelled_field_cannot_authorize_more_keys() {
    let (phone, control, seen) = on_a_page(Page::default(), Layout::English).await;
    at(&phone).during_second_tree = Some(|p| {
        p.page.as_mut().unwrap().frame = Some([20.0, 100.0, 252.0, 40.0]);
    });
    let report = control
        .type_text(vouched("a 가 and more", Layout::English, seen))
        .await;
    assert_eq!(
        (report.outcome, report.reason),
        (Outcome::Unknown, Some(Reason::FieldChanged))
    );
    assert_eq!(written(&phone), "a 가");
}

#[tokio::test(start_paused = true)]
async fn a_single_field_can_move_and_change_width_without_an_extra_reading() {
    for delayed in [false, true] {
        for tap in [on_field(0, Press::Once), called("Subject")] {
            let (phone, control, seen) = form().await;
            at(&phone).form = vec![("Subject", String::new())];
            at(&phone).form_narrows = true;
            if delayed {
                at(&phone).after_touches = Some((1, |p| p.leave_form()));
                at(&phone).during_later_tree = Some((3, |p| p.focus(0)));
            }
            let batch = seen_steps(seen, [tap, enter("가", Field::Focused)]);
            let report = control.batch(batch).await;
            assert_eq!(report.stopped, None);
            assert_eq!(at(&phone).trees_read, if delayed { 5 } else { 4 });
            assert_eq!(taps(&phone), 1);
            assert_eq!(key_downs(&phone).len(), 2);
            assert_eq!(held(&phone), ["가"]);
        }
    }
}

fn twin(p: &mut Phone) {
    tree_of(p).has_ids = true;
    p.form.push(("Subject", String::new()));
    p.focus(1);
}

#[tokio::test(start_paused = true)]
async fn a_batch_stops_at_the_first_reading_with_two_matches() {
    fn twins_then(p: &mut Phone, remove: usize) {
        twin(p);
        let first: Then = |p| {
            p.leave_form();
            p.form.remove(0);
            p.focus(0);
        };
        let last: Then = |p| {
            p.focus(0);
            p.form.pop();
        };
        p.during_later_tree = Some((p.trees_read + 1, if remove == 0 { first } else { last }));
    }
    let changes: [Then; 3] = [twin, |p| twins_then(p, 0), |p| twins_then(p, 1)];
    for change in changes {
        // On the first reading after the tap, or when asking again for identifiers.
        for reading in [2, 3] {
            for tap in [on_field(0, Press::Once), called("Subject")] {
                let (phone, control, seen) = form().await;
                at(&phone).form = vec![("Subject", String::new())];
                if reading == 3 {
                    at(&phone).after_touches = Some((1, |p| tree_of(p).has_ids = false));
                }
                at(&phone).during_later_tree = Some((reading, change));
                let batch = seen_steps(seen, [tap, enter("가", Field::Focused), called("Subject")]);
                let report = control.batch(batch).await;
                assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);
                assert_eq!(taps(&phone), 1);
                assert_eq!(at(&phone).trees_read, reading);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_stops_as_soon_as_the_tapped_field_is_protected() {
    fn restore(p: &mut Phone) {
        p.leave_form();
        p.form[0].1.clear();
        p.focus(0);
    }
    let changes: [Then; 5] = [
        |p| p.page.as_mut().unwrap().done = "••••".into(),
        |p| {
            let field = p.page.as_mut().unwrap();
            field.is_password = true;
            field.done = "••••".into();
        },
        |p| {
            p.keyboard = None;
            p.page.as_mut().unwrap().identifier = Some("login_pin".into());
        },
        |p| {
            p.keyboard = None;
            p.page.as_mut().unwrap().done = "••a".into();
        },
        |p| p.page.as_mut().unwrap().done = "a*b".into(),
    ];
    for change in changes {
        for moving in [false, true] {
            for tap in [on_field(0, Press::Once), called("Subject")] {
                let (phone, control, seen) = form().await;
                {
                    let mut p = at(&phone);
                    p.form = vec![("Subject", String::new())];
                    p.form_rises = 0.0;
                    p.form_narrows = moving;
                    p.during_second_tree = Some(change);
                    p.during_later_tree = Some((3, restore));
                }
                let batch = seen_steps(
                    seen,
                    [
                        tap,
                        enter("가", Field::Focused),
                        Step::Key(Key::Left),
                        called("Subject"),
                    ],
                );
                let report = control.batch(batch).await;
                assert_no_key(&phone, &report, 1, &Reason::SecureField);
                assert_eq!(taps(&phone), 1);
                assert_eq!(at(&phone).trees_read, 2);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_checks_the_field_before_the_first_key() {
    let changed: Then = |p| p.page.as_mut().unwrap().done = "other".into();
    let masked: Then = |p| p.page.as_mut().unwrap().done = "••••".into();
    for (change, reason) in [
        (twin as Then, Reason::FieldChanged),
        (changed, Reason::FieldChanged),
        (masked, Reason::SecureField),
    ] {
        for tap in [on_field(0, Press::Once), called("Subject")] {
            let (phone, control, seen) = form().await;
            at(&phone).form = vec![("Subject", String::new())];
            at(&phone).during_later_tree = Some((3, change));
            let batch = seen_steps(seen, [tap, enter("가", Field::Focused), called("Subject")]);
            let report = control.batch(batch).await;
            assert_no_key(&phone, &report, 1, &reason);
            assert_eq!(taps(&phone), 1);
            assert_eq!(at(&phone).trees_read, 3);
        }
    }
}

/// Another field may have the same name, so a place has to tell them apart.
#[tokio::test(start_paused = true)]
async fn a_field_that_moves_and_has_a_twin_gets_no_text() {
    let (phone, control, seen) = form().await;
    at(&phone).form = vec![("주소", String::new())];
    at(&phone).form_narrows = true;
    at(&phone).after_touches = Some((1, |p| p.form.push(("주소", String::new()))));
    let batch = seen_steps(
        seen,
        [on_field(0, Press::Once), enter("가", Field::Focused)],
    );
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);
}

fn close_keyboard(p: &mut Phone) {
    p.leave_form();
    p.keyboard = None;
}

const NAP: Duration = Duration::from_secs(1);

/// The tap leads to a text for a place that nobody has seen.
#[track_caller]
fn assert_place_unknown(phone: &Shared, report: BatchReport, step: usize) {
    let stopped = report.stopped.expect("it went on");
    let outcome = stopped.report.outcome;
    assert_eq!((stopped.step, outcome), (step, Outcome::NotSent));
    let Some(Reason::Invalid(why)) = stopped.report.reason else {
        panic!("it has to say what to do instead");
    };
    assert!(why.contains("tap the field by its name, or end the batch before this tap"));
    assert!(at(phone).events.is_empty(), "nothing may go out before");
}

/// Each of these would put the text into another field.
#[tokio::test(start_paused = true)]
async fn only_the_first_step_can_be_a_point_for_a_text() {
    let to_field = || [on_field(0, Press::Once), enter("가", Field::Focused)];
    let another = || vec![on_field(1, Press::Once)];
    let nowhere = || vec![point_at_the_top()];
    let swipe = || vec![one_swipe()];
    let text = || vec![enter("나", Field::Focused)];
    let wait = || vec![Step::Pause(NAP)];
    let look = || vec![Step::Capture];
    let moved: Then = |p| p.form.rotate_left(1);
    // Down, and up again in another place.
    let again: Then = |p| p.form_rises = 40.0;
    let cases: [(bool, Vec<Step>, Then); 15] = [
        // With a keyboard or without one, and what the first step does to it.
        (false, another(), |_| {}),
        (true, another(), |_| {}),
        (true, nowhere(), close_keyboard),
        (false, nowhere(), |_| {}),
        (false, nowhere(), moved),
        (true, nowhere(), again),
        (true, swipe(), close_keyboard),
        (false, swipe(), |p| p.focus(2)),
        (false, swipe(), moved),
        (false, [swipe(), wait()].concat(), moved),
        (true, wait(), |_| {}),
        (false, look(), |_| {}),
        (true, text(), |_| {}),
        (true, [text(), wait()].concat(), |_| {}),
        (false, vec![called("제목")], |_| {}),
    ];
    for (has_keyboard, first, change) in cases {
        let (phone, control, _) = form().await;
        if has_keyboard {
            at(&phone).focus(2);
        }
        let seen = Some(control.capture().await.unwrap().id);
        at(&phone).after_touches = Some((1, change));
        let batch = [&first[..], &to_field()].concat();
        let report = control.batch(seen_steps(seen, batch)).await;
        assert_place_unknown(&phone, report, first.len());
    }

    // The caller has seen this one.
    let (phone, control, _) = form().await;
    at(&phone).form_rises = 0.0;
    at(&phone).focus(2);
    let seen = Some(control.capture().await.unwrap().id);
    let report = control.batch(seen_steps(seen, to_field())).await;
    assert_eq!(report.stopped, None);
    assert_eq!(held(&phone), ["가", "", ""]);
}

/// The app may open with its keyboard up, and then the fields are in other places.
#[tokio::test(start_paused = true)]
async fn after_another_app_was_opened_no_point_leads_to_a_text() {
    for leave in [
        Step::Open(launch(APP)),
        Step::Go(Go::Home),
        Step::Go(Go::Back),
    ] {
        for between in [
            vec![],
            vec![Step::Pause(NAP), Step::Capture],
            vec![one_swipe()],
        ] {
            let (phone, control, seen) = form().await;
            let first = [&[leave.clone()][..], &between].concat();
            let to_field = [on_field(0, Press::Once), enter("가", Field::Focused)];
            let batch = [&first[..], &to_field].concat();
            let report = control.batch(seen_steps(seen, batch)).await;
            assert_place_unknown(&phone, report, first.len());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_that_is_looked_for_may_come_after_any_step() {
    let to_title = || [on("제목"), enter("나", Field::Focused)];
    let first = [on_field(0, Press::Once), enter("가", Field::Focused)];
    for (before, y, texts) in [
        // The keyboard of the first field moves the second one up.
        (first.to_vec(), 0.375, ["가", "나", ""]),
        (vec![point_at_the_top()], 0.475, ["", "나", ""]),
        (vec![one_swipe()], 0.475, ["", "나", ""]),
        (vec![Step::Pause(NAP)], 0.475, ["", "나", ""]),
    ] {
        let (phone, control, seen) = form().await;
        {
            let mut p = at(&phone);
            p.readable = true;
            p.elements = vec![element(Kind::Field, "제목", y)];
        }
        let batch = [&before[..], &to_title()].concat();
        let report = control.batch(seen_steps(seen, batch)).await;
        assert_eq!(report.stopped, None);
        assert_eq!(held(&phone), texts);
    }
}

#[tokio::test(start_paused = true)]
async fn a_tap_by_name_finds_a_field_that_a_swipe_or_the_keyboard_moved() {
    let changes: [Then; 3] = [close_keyboard, |p| p.focus(2), |p| p.form.rotate_left(1)];
    for change in changes {
        let (phone, control, seen) = form().await;
        at(&phone).after_touches = Some((1, change));
        let batch = [
            one_swipe(),
            called("제목"),
            enter("가", Field::Focused),
            called("받는 사람"),
            enter("나", Field::Focused),
        ];
        let report = control.batch(seen_steps(seen, batch)).await;
        assert_eq!(report.stopped, None);
        held(&phone);
        let mut texts = at(&phone).form.clone();
        texts.retain(|(_, text)| !text.is_empty());
        texts.sort();
        assert_eq!(texts, [("받는 사람", "나".into()), ("제목", "가".into())]);
    }
}

fn point_at_the_top() -> Step {
    Step::Tap {
        target: Target::Point(Point::new(0.5, 0.1).unwrap()),
        press: Press::Once,
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_with_a_twin_is_not_tapped_for_a_text() {
    for (twin, reason) in [("받는 사람", Some(Reason::SameFields)), ("제목", None)] {
        let (phone, control, seen) = form().await;
        at(&phone).form[2].0 = twin;
        let batch = [on_field(0, Press::Once), enter("가", Field::Focused)];
        let report = control.batch(seen_steps(seen, batch)).await;
        let Some(reason) = reason else {
            assert_eq!(report.stopped, None);
            continue;
        };
        assert_no_key(&phone, &report, 0, &reason);
        assert_eq!(taps(&phone), 0);
        assert!(reason.to_string().contains("look at a picture"));
    }
}

#[tokio::test(start_paused = true)]
async fn without_identifiers_a_field_is_read_once_more_and_then_refused() {
    let batch = |seen| seen_steps(seen, [point(), enter("가", Field::Focused)]);
    let (phone, control, seen) = before_a_text(message(""), 0).await;
    tree_of(&mut at(&phone)).has_ids = false;
    let report = control.batch(batch(seen)).await;
    assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);
    // Before the tap, and twice for the cursor and the identifiers.
    assert_eq!(at(&phone).trees_read, 3);

    let (phone, control, seen) = before_a_text(message(""), 0).await;
    tree_of(&mut at(&phone)).has_ids = false;
    at(&phone).during_later_tree = Some((3, |p| tree_of(p).has_ids = true));
    assert_eq!(control.batch(batch(seen)).await.stopped, None);
    assert_eq!(written(&phone), "가");
}

#[tokio::test(start_paused = true)]
async fn a_text_after_a_tap_on_an_element_goes_into_that_one_too() {
    for (goes_elsewhere, first) in [(false, 0), (true, 0), (false, 1), (true, 1)] {
        let (phone, control, _) = form().await;
        {
            let mut p = at(&phone);
            p.readable = true;
            p.elements = vec![element(Kind::Field, "받는 사람", 0.375)];
            if goes_elsewhere {
                p.after_touches = Some((1, |p| p.focus(2)));
            }
        }
        let mut batch = vec![Step::Pause(Duration::ZERO); first];
        batch.extend([on("받는 사람"), enter("가", Field::Focused)]);
        let report = control.batch(steps(batch)).await;
        if goes_elsewhere {
            assert_no_key(&phone, &report, first + 1, &Reason::FieldUnclear);
        } else {
            assert_eq!(report.stopped, None);
            assert_eq!(held(&phone), ["가", "", ""]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_whose_identifier_alone_speaks_of_a_password_gets_no_key() {
    let page = || Page {
        identifier: Some("login_password".into()),
        ..message("")
    };
    let (phone, control, seen) = before_a_text(page(), 0).await;
    let batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
    let report = control.batch(batch).await;
    assert_no_key(&phone, &report, 1, &Reason::SecureField);

    // Also for a text on its own.
    let (phone, control, seen) = on_a_page(page(), Layout::Korean).await;
    let text = Type {
        field: Field::Focused,
        ..vouched("가", Layout::Korean, seen)
    };
    let report = control.type_text(text).await;
    assert_eq!(report.reason, Some(Reason::SecureField));
    assert!(key_downs(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_field_whose_name_does_not_say_what_it_is_for_gets_no_key() {
    for name in ["Text field", "텍스트 필드", "입력", "*", "-", "1", ""] {
        let page = Page {
            name: Some(name.into()),
            ..Page::holding("메시지")
        };
        let (phone, control, seen) = before_a_text(page, 0).await;
        let batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
        let report = control.batch(batch).await;
        assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);
    }
}

#[tokio::test(start_paused = true)]
async fn a_search_field_needs_no_name_but_may_not_speak_of_a_password() {
    let cases = [
        ("", "", None),
        ("", "검색", None),
        ("입력", "", None),
        ("", "비밀번호", Some(Reason::SecureField)),
        ("Password", "", Some(Reason::SecureField)),
    ];
    let cases = cases.map(|(name, value, reason)| (name, value, None, reason));
    let by_identifier = ("", "검색", Some("pin_code"), Some(Reason::SecureField));
    for (name, value, identifier, reason) in cases.into_iter().chain([by_identifier]) {
        let page = Page {
            name: Some(name.into()),
            identifier: identifier.map(Into::into),
            is_search: true,
            ..Page::holding(value)
        };
        let (phone, control, seen) = before_a_text(page, 0).await;
        let batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
        let report = control.batch(batch).await;
        match reason {
            None => assert_eq!((report.stopped, key_downs(&phone).len()), (None, 2)),
            Some(reason) => assert_no_key(&phone, &report, 1, &reason),
        }
    }
}

/// Some iPhones give what an empty search field says as its value.
#[tokio::test(start_paused = true)]
async fn the_hint_of_a_search_field_without_a_name_goes_with_the_first_letter() {
    for (is_search, text, is_there) in [
        (true, "가", true),
        (true, "가 a", true),
        // It held that already, so nobody can tell.
        (true, "검색", false),
        // Any field may replace what it had selected.
        (false, "가", true),
        // Another name, so some letters may have got lost.
        (false, "검색어", false),
    ] {
        let page = Page {
            name: Some(if is_search { "" } else { "메시지" }.into()),
            is_search,
            selected: "검색".into(),
            ..Page::holding("")
        };
        let (phone, control, seen) = before_a_text(page, 0).await;
        let batch = seen_steps(seen, [point(), enter(text, Field::Focused)]);
        let report = control.batch(batch).await;
        assert_eq!(report.stopped.is_none(), is_there, "{text}: {report:?}");
        assert_eq!(written(&phone), text);
    }
}

// --- Taps by name in a batch ---

fn by_name(name: &'static str) -> Picker {
    Picker::new(move |tree| {
        let mut found = tree
            .elements
            .iter()
            .filter(|e| e.name.as_deref() == Some(name));
        match (name, found.next(), found.next()) {
            ("보내기", ..) => Err(Unpicked::Never),
            (_, Some(one), None) => Ok(one.id.clone()),
            _ => Err(Unpicked::NotYet),
        }
    })
}

/// Only what has this name, and nothing that is called "보내기".
fn called(name: &'static str) -> Step {
    Step::TapRead {
        pick: by_name(name),
        press: Press::Once,
    }
}

fn enter_into(name: &'static str, text: &str) -> Step {
    let mut step = enter(text, Field::Focused);
    if let Step::Type { into, .. } = &mut step {
        *into = Some(by_name(name));
    }
    step
}

fn fill(texts: [&str; 3]) -> Vec<Step> {
    let names = ["받는 사람", "제목", "메시지"];
    let steps = names.into_iter().zip(texts);
    let steps = steps.flat_map(|(name, text)| [called(name), enter(text, Field::Focused)]);
    steps.collect()
}

#[tokio::test(start_paused = true)]
async fn one_batch_fills_a_form_by_the_names_of_its_fields() {
    let (phone, control, _) = form().await;
    let report = control.batch(steps(fill(["가나", "다", "라마"]))).await;
    assert_eq!(report.stopped, None);
    // Before the tap, for the cursor with the identifier, before the first key and after the
    // last one.
    assert_eq!((taps(&phone), at(&phone).trees_read), (3, 12));
    assert_eq!(held(&phone), ["가나", "다", "라마"]);
}

const BACKSPACE: keys::Stroke = keys::Stroke::BACKSPACE;

#[tokio::test(start_paused = true)]
async fn a_key_in_a_batch_goes_into_the_field_of_the_text_before_it() {
    let (phone, control, _) = form().await;
    let batch = [
        called("제목"),
        enter("가나다", Field::Focused),
        Step::Key(Key::Backspace),
        Step::Pause(Duration::from_millis(100)),
        Step::Key(Key::Left),
        Step::Key(Key::Backspace),
    ];
    let report = control.batch(steps(batch)).await;
    assert_eq!(report.stopped, None);
    assert_eq!(presses(&phone, BACKSPACE), 2);
    // The first one took a letter of the last syllable. The cursor was before that syllable
    // for the second one, which took the one before it.
    let (left, behind) = {
        let p = at(&phone);
        let page = p.page.as_ref().unwrap();
        (page.done.clone(), page.behind.clone())
    };
    assert_eq!((&*left, &*behind), ("", "낟"));
    assert!(held_keys(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_batch_checks_the_field_after_typing_and_again_before_a_key() {
    const TEXT: &str = "가나다";
    let moved: Then = |p| p.form_narrows = true;
    fn another(p: &mut Phone) {
        p.form.push(("Subject", TEXT.into()));
        p.focus(1);
        p.during_later_tree = Some((p.trees_read + 1, |p| {
            p.focus(0);
            p.form.pop();
        }));
    }
    let shifted: Then = |p| {
        another(p);
        p.form_narrows = true;
    };
    for reading in [4, 5] {
        for (unique, change) in [(true, moved), (false, another as Then), (false, shifted)] {
            for tap in [on_field(0, Press::Once), called("Subject")] {
                let (phone, control, seen) = form().await;
                at(&phone).form = vec![("Subject", String::new())];
                at(&phone).during_later_tree = Some((reading, change));
                let steps = [tap, enter(TEXT, Field::Focused), Step::Key(Key::Left)];
                let report = control.batch(seen_steps(seen, steps)).await;
                let arrows = presses(&phone, keys::Stroke::LEFT);
                assert_eq!(key_downs(&phone).len() - arrows, 6);
                assert_eq!(arrows, usize::from(unique));
                assert_eq!(at(&phone).trees_read, if unique { 5 } else { reading });
                if unique || reading == 5 {
                    let text = &report.done[1];
                    assert_eq!(text.outcome, Outcome::Sent);
                    assert_eq!(text.typed.as_ref().unwrap().verdict, Verdict::Exact);
                }
                if unique {
                    assert!(report.stopped.is_none());
                } else if reading == 4 {
                    assert!(report.stopped.as_ref().unwrap().report.typed.is_none());
                    assert_eq!(stop(&report), (1, Outcome::Unknown, Reason::FieldChanged));
                } else {
                    assert_eq!(stop(&report), (2, Outcome::NotSent, Reason::FieldUnclear));
                }
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_keeps_the_evidence_that_distinguishes_fields_with_the_same_name() {
    const TEXT: &str = "가나다";
    fn overlap(p: &mut Phone) {
        if tree_of(p).has_gaps {
            tree_of(p).has_gaps = false;
        } else {
            tree_of(p).elements.pop();
        }
        p.form.push(("Subject", TEXT.into()));
        p.focus(1);
    }

    for by_name in [false, true] {
        for gaps in [false, true] {
            // Only a point can distinguish two fields with the same name.
            if by_name && !gaps {
                continue;
            }
            for reading in [None, Some(4), Some(5)] {
                let (phone, control, seen) = form().await;
                {
                    let mut p = at(&phone);
                    p.form = vec![("Subject", String::new())];
                    if !gaps {
                        let mut side = p.form_elements().remove(0);
                        side.frame = Some([375.0, 380.0, 23.0, 40.0]);
                        side.value = Some(TEXT.into());
                        tree_of(&mut p).elements.push(side);
                    } else if by_name {
                        p.during_second_tree = Some(|p| tree_of(p).has_gaps = true);
                    } else {
                        tree_of(&mut p).has_gaps = true;
                    }
                    if let Some(read) = reading {
                        p.during_later_tree = Some((read, overlap));
                    } else {
                        p.during_later_tree = Some((4, |p| tree_of(p).has_gaps = false));
                    }
                }
                let tap = if by_name {
                    called("Subject")
                } else {
                    on_field(0, Press::Once)
                };
                let steps = [tap, enter(TEXT, Field::Focused), Step::Key(Key::Left)];
                let report = control.batch(seen_steps(seen, steps)).await;
                let arrows = presses(&phone, keys::Stroke::LEFT);
                assert_eq!(key_downs(&phone).len() - arrows, 6);
                assert_eq!(arrows, usize::from(reading.is_none()));
                match reading {
                    None => assert!(report.stopped.is_none()),
                    Some(5) if !gaps => {
                        assert_eq!(at(&phone).trees_read, 5);
                        assert_eq!(
                            report.done[1].typed.as_ref().unwrap().verdict,
                            Verdict::Exact
                        );
                        assert_eq!(stop(&report), (2, Outcome::NotSent, Reason::FieldUnclear));
                    }
                    // A gap on the fourth reading already prevents confirmation.
                    Some(_) => {
                        assert_eq!(at(&phone).trees_read, 4);
                        assert_eq!(stop(&report), (1, Outcome::Unknown, Reason::FieldChanged));
                    }
                }
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_in_a_batch_stays_out_of_every_other_field() {
    let other: Then = |p| p.focus(2);
    let secret: Then = |p| p.page.as_mut().unwrap().is_password = true;
    let unread: Then = |p| p.page = None;
    let another_text: Then = |p| p.page.as_mut().unwrap().behind = "라".into();
    let another_app: Then = |p| p.front = Front::Home;
    for (change, reason) in [
        (other, Some(Reason::FieldUnclear)),
        (secret, Some(Reason::SecureField)),
        (unread, Some(Reason::FieldUnclear)),
        (another_text, Some(Reason::ChangedSince)),
        (another_app, None),
    ] {
        // Once right after the text, and once after another key.
        for keys in [0, 1] {
            if keys == 1 && reason == Some(Reason::ChangedSince) {
                // The key itself changed the text.
                continue;
            }
            let (phone, control, _) = form().await;
            let mut batch = vec![called("제목"), enter("가나다", Field::Focused)];
            batch.extend((0..keys).map(|_| Step::Key(Key::Backspace)));
            batch.push(Step::Pause(Duration::from_secs(2)));
            batch.push(Step::Key(Key::Backspace));
            let last = batch.len() - 1;
            let running = tokio::spawn(async move { control.batch(steps(batch)).await });
            wait_while!(presses(&phone, BACKSPACE) < keys || key_downs(&phone).len() < 6);
            sleep(Duration::from_millis(1500)).await;
            change(&mut at(&phone));
            let report = running.await.unwrap();
            let stopped = report.stopped.expect("it went on");
            assert_eq!(stopped.report.outcome, Outcome::NotSent);
            if let Some(reason) = &reason {
                assert_eq!(
                    (stopped.step, &stopped.report.reason),
                    (last, &Some(reason.clone()))
                );
            }
            assert_eq!(presses(&phone, BACKSPACE), keys, "{reason:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn every_batch_key_requires_a_readable_field_with_the_same_identifier() {
    let missing: Then = |p| p.page.as_mut().unwrap().omits_value = true;
    let no_ids: Then = |p| tree_of(p).has_ids = false;
    let gaps: Then = |p| tree_of(p).has_gaps = true;
    let other: Then = |p| p.page.as_mut().unwrap().identifier = Some("other".into());
    let secret: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    for (change, why) in [
        (missing, Reason::FieldUnclear),
        (no_ids, Reason::FieldUnclear),
        (gaps, Reason::FieldUnclear),
        (other, Reason::FieldUnclear),
        (secret, Reason::SecureField),
    ] {
        for keys in [1, 0] {
            let (phone, control, _) = form().await;
            at(&phone).during_later_tree = Some((5 + keys, change));
            let report = control
                .batch(steps([
                    called("제목"),
                    enter("가나다", Field::Focused),
                    Step::Key(Key::Backspace),
                    Step::Key(Key::Backspace),
                ]))
                .await;
            assert_eq!(backspaces(&phone), keys);
            assert_eq!(stop(&report), (2 + keys, Outcome::NotSent, why.clone()));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_without_a_known_field_is_refused_before_the_first_step() {
    let text = || enter("가", Field::Focused);
    let key = Step::Key;
    for (batch, at_fault) in [
        (vec![key(Key::Backspace)], 0),
        (vec![called("제목"), key(Key::Backspace)], 1),
        (vec![called("제목"), text(), key(Key::Return)], 2),
        (
            vec![called("제목"), text(), key(Key::Button(Button::Lock))],
            2,
        ),
        (vec![called("제목"), text(), key(Key::Tab), key(Key::Up)], 3),
        (
            vec![called("제목"), text(), called("메시지"), key(Key::Up)],
            3,
        ),
        (
            vec![called("제목"), text(), Step::Go(Go::Home), key(Key::Up)],
            3,
        ),
        // Neither the cursor nor the keyboard are where they were.
        (vec![called("제목"), text(), key(Key::Tab), text()], 3),
        (vec![called("제목"), text(), key(Key::Up), text()], 3),
        (vec![called("제목"), text(), key(Key::Up), point()], 3),
    ] {
        let (phone, control, _) = form().await;
        let report = control.batch(steps(batch)).await;
        let stopped = report.stopped.unwrap();
        assert_eq!((stopped.step, report.done.len()), (at_fault, 0));
        assert!(matches!(stopped.report.reason, Some(Reason::Invalid(_))));
        assert_eq!((taps(&phone), key_downs(&phone).len()), (0, 0));
    }
    // The caller named the keyboard, so nobody read which field has the cursor.
    let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
    let batch = [enter("a", Field::Vouched(Layout::English)), key(Key::Up)];
    let report = control.batch(seen_steps(Some(seen), batch)).await;
    let stopped = report.stopped.unwrap();
    assert!(matches!(stopped.report.reason, Some(Reason::Invalid(_))));
    assert_eq!((stopped.step, key_downs(&phone).len()), (1, 0));
}

#[tokio::test(start_paused = true)]
async fn return_after_a_batch_still_checks_its_text() {
    let returned = |phone: &Shared| presses(phone, keys::Stroke::RETURN);
    for changes in [true, false] {
        let (phone, control, _) = form().await;
        let batch = [called("제목"), enter("가나", Field::Focused)];
        let report = control.batch(steps(batch)).await;
        assert_eq!(report.stopped, None);
        if changes {
            at(&phone).page.as_mut().unwrap().behind = "라".into();
        }
        let seen = Some(control.capture().await.unwrap().id);
        let report = control
            .press_key(KeyPress {
                seen,
                ..key(Key::Return)
            })
            .await;
        assert_eq!(returned(&phone), usize::from(!changes));
        let reason = changes.then_some(Reason::ChangedSince);
        assert_eq!(report.reason, reason);
    }
}

#[tokio::test(start_paused = true)]
async fn a_tap_by_name_waits_for_the_next_page_and_not_after_a_refusal() {
    // It comes with the fifth reading.
    let (phone, control, _) = form().await;
    at(&phone).form.clear();
    let arrives: Then = |p| p.form = vec![("제목", String::new())];
    at(&phone).during_later_tree = Some((5, arrives));
    let report = control.batch(steps([called("제목")])).await;
    assert_eq!((report.stopped, taps(&phone)), (None, 1));

    for (name, readings) in [("보내기", 1..=1), ("없음", 5..=60)] {
        let (phone, control, _) = form().await;
        let batch = steps([called("받는 사람"), called(name), called("제목")]);
        let report = control.batch(batch).await;
        let (step, outcome, reason) = stop(&report);
        assert_eq!((step, outcome), (1, Outcome::NotSent));
        assert!(matches!(reason, Reason::NotPicked(_)), "{reason:?}");
        let read = at(&phone).trees_read - 1;
        assert!(readings.contains(&read), "{name}: {read}");
        assert_eq!(taps(&phone), 1);
        // What is on the screen is not for everybody.
        assert!(report.stopped.unwrap().report.tree.is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn a_text_only_goes_into_the_field_that_was_tapped_by_its_name() {
    // The app gives the keyboard to another one.
    let (phone, control, _) = form().await;
    at(&phone).after_touches = Some((1, |p| p.focus(2)));
    let batch = [called("받는 사람"), enter("가", Field::Focused)];
    let report = control.batch(steps(batch)).await;
    assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);

    // After the tap there are two with its name.
    let (phone, control, _) = form().await;
    at(&phone).after_touches = Some((1, |p| p.form[2].0 = "받는 사람"));
    let batch = [called("받는 사람"), enter("가", Field::Focused)];
    let report = control.batch(steps(batch)).await;
    assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);

    // Only after the tap it says that it is for a password.
    let (phone, control, _) = form().await;
    let turns: Then = |p| p.page.as_mut().unwrap().identifier = Some("login_pin".into());
    at(&phone).after_touches = Some((1, turns));
    let batch = [called("받는 사람"), enter("가", Field::Focused)];
    let report = control.batch(steps(batch)).await;
    assert_no_key(&phone, &report, 1, &Reason::SecureField);

    // The next one never gets it, so the first one still has it.
    let (phone, control, _) = form().await;
    at(&phone).after_touches = Some((2, |p| p.focus(0)));
    let report = control.batch(steps(fill(["가", "나", "다"]))).await;
    assert_eq!(stop(&report), (3, Outcome::NotSent, Reason::FieldUnclear));
    assert_eq!(held(&phone), ["가", "", ""]);

    // The next batch knows nothing of that tap.
    let (phone, control, _) = form().await;
    let report = control.batch(steps([called("받는 사람")])).await;
    assert_eq!(report.stopped, None);
    at(&phone).focus(1);
    let report = control.batch(steps([enter("가", Field::Focused)])).await;
    assert_eq!(report.stopped, None);
    assert_eq!(held(&phone), ["", "가", ""]);
}

#[tokio::test(start_paused = true)]
async fn a_button_before_a_text_needs_the_name_of_the_field() {
    let (phone, control, _) = form().await;
    let batch = [called("확인"), enter("가", Field::Focused)];
    let report = control.batch(steps(batch)).await;
    assert_no_key(&phone, &report, 0, &Reason::FieldUnclear);
    assert_eq!(taps(&phone), 0);

    let button = Step::Tap {
        target: Target::Point(Point::new(0.5, 0.22).unwrap()),
        press: Press::Once,
    };
    for button in [called("확인"), button] {
        for (opened, fits) in [(1, true), (2, false)] {
            let (phone, control, seen) = form().await;
            let opens: Then = match opened {
                1 => |p| p.focus(1),
                _ => |p| p.focus(2),
            };
            at(&phone).after_touches = Some((1, opens));
            let batch = [button.clone(), enter_into("제목", "가")];
            let report = control.batch(seen_steps(seen, batch)).await;
            if fits {
                assert_eq!(report.stopped, None);
                assert_eq!(held(&phone), ["", "가", ""]);
            } else {
                assert_no_key(&phone, &report, 1, &Reason::FieldUnclear);
            }
        }
    }

    // Whoever names the keyboard has looked, and nobody has in a batch.
    let mut both = enter_into("제목", "가");
    if let Step::Type { field, .. } = &mut both {
        *field = Field::Vouched(Layout::Korean);
    }
    let (_phone, control, seen) = form().await;
    let report = control.batch(seen_steps(seen, [both])).await;
    assert!(matches!(stop(&report).2, Reason::Invalid(_)));
}

#[tokio::test(start_paused = true)]
async fn a_field_for_a_password_is_not_even_tapped_by_its_name() {
    for (traits, identifier, sends_ids, reason) in [
        (1 << 18, Some("login_pin"), true, Reason::SecureField),
        (1 << 24, None, true, Reason::SecureField),
        // Nobody looks closer then.
        (1 << 24, None, false, Reason::FieldUnclear),
    ] {
        let (phone, control, _) = form().await;
        {
            let mut p = at(&phone);
            p.form.clear();
            let tree = p.tree.as_mut().unwrap();
            tree.has_ids = sends_ids;
            tree.elements.push(RawElement {
                name: Some("이름".into()),
                identifier: identifier.map(Into::into),
                frame: Some([20.0, 300.0, 350.0, 40.0]),
                traits: Some(traits),
                ..RawElement::default()
            });
        }
        let batch = [called("이름"), enter("가", Field::Focused)];
        let report = control.batch(steps(batch)).await;
        assert_no_key(&phone, &report, 0, &reason);
        assert_eq!(taps(&phone), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn no_field_is_tapped_by_name_when_the_app_sends_no_identifiers() {
    let (phone, control, _) = form().await;
    at(&phone).tree.as_mut().unwrap().has_ids = false;
    let report = control.batch(steps(fill(["가", "나", "다"]))).await;
    assert_no_key(&phone, &report, 0, &Reason::FieldUnclear);
    assert_eq!(taps(&phone), 0);
    // Without a text, nothing depends on them.
    let report = control.batch(steps([called("제목")])).await;
    assert_eq!(report.stopped, None);
}

#[tokio::test(start_paused = true)]
async fn after_a_text_only_a_tap_by_name_needs_no_new_look() {
    for (next, is_allowed) in [
        (point(), false),
        (one_swipe(), false),
        (called("제목"), true),
    ] {
        let (phone, control, _) = form().await;
        let batch = [called("받는 사람"), enter("가", Field::Focused), next];
        let report = control.batch(steps(batch)).await;
        assert_eq!(report.stopped.is_none(), is_allowed);
        assert_eq!(taps(&phone), if is_allowed { 2 } else { 0 });
    }
}

#[tokio::test(start_paused = true)]
async fn a_tap_by_name_keeps_out_of_other_apps_and_of_what_is_covered() {
    // The list still holds after the reading for the tap.
    let (phone, control, _) = form().await;
    control.open(launch(WEB)).await;
    control.open(launch(APP)).await;
    at(&phone).launched.clear();
    let batch = Batch {
        keep_out: vec![WEB.into()],
        ..steps([called("받는 사람"), Step::Go(Go::Back)])
    };
    let report = control.batch(batch).await;
    let kept_out = Reason::KeptOut(Front::App(WEB.into()));
    assert_eq!(stop(&report), (1, Outcome::NotSent, kept_out));
    assert!(at(&phone).launched.is_empty());

    let (phone, control, _) = form().await;
    at(&phone).after_touches = Some((1, |p| p.front = Front::App(WEB.into())));
    let batch = Batch {
        keep_out: vec![WEB.into()],
        ..steps([called("받는 사람"), Step::Capture])
    };
    let report = control.batch(batch).await;
    let kept_out = |report: &Report| report.capture.is_some();
    assert!(report.stopped.is_some() && !report.done.iter().any(kept_out));

    // Something lies over the place of the second one, such as a keyboard.
    let (phone, control, _) = form().await;
    let covers: Then = |p| {
        let mut field = p.form_elements()[1].clone();
        field.name = Some("ㅂ".into());
        field.traits = Some(1 << 5);
        field.frame = Some([0.0, 200.0, 400.0, 400.0]);
        p.tree.as_mut().unwrap().elements.push(field);
    };
    at(&phone).after_touches = Some((1, covers));
    let report = control
        .batch(steps([called("받는 사람"), called("제목")]))
        .await;
    let what = Reason::Overlapped(Overlap {
        kind: tree::Kind::Key,
        frame: [0, 200, 400, 400],
        aim: Aim::Missing,
    });
    assert_eq!(stop(&report), (1, Outcome::NotSent, what));
}

/// The app of a chat was read: somebody to write to, and a field with the cursor.
async fn before_a_text_by_reading(has_board: bool) -> (Shared, Control, TypeRead) {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.readable = false;
        p.has_board = has_board;
        p.keyboard = Some(Layout::Korean);
        p.page = Some(message(""));
        let to = RawElement {
            name: Some("받는 사람".into()),
            value: Some("지우".into()),
            frame: Some([20.0, 40.0, 300.0, 40.0]),
            traits: Some(1 << 18),
            ..RawElement::default()
        };
        let mut title = says(&["지우와의 대화"]);
        title[0].frame = Some([20.0, 0.0, 300.0, 30.0]);
        p.tree = Ok(RawTree {
            size: Some((400.0, 800.0)),
            orientation: Some(Orientation::Portrait),
            app_name: Some("Chat".into()),
            elements: [title, vec![to]].concat(),
            has_ids: true,
            has_ended: true,
            ..RawTree::default()
        });
    }
    let control = start(&phone);
    let how = Read {
        quick: true,
        ..Read::default()
    };
    let seen = control.read_tree(how.clone()).await.unwrap().screen_id;
    let typed = TypeRead {
        how,
        seen,
        text: "가".into(),
        keep_words: false,
        wait: Wait::Checked,
    };
    (phone, control, typed)
}

fn key_presses(phone: &Shared) -> usize {
    let is_key = |e: &&Event| matches!(e, Event::Key(..));
    at(phone).events.iter().filter(is_key).count()
}

#[tokio::test(start_paused = true)]
async fn a_text_goes_out_after_two_readings_that_say_the_same() {
    // The keyboard hides for ours, and everything else moves.
    let moves: Then = |p| {
        for frame in tree_of(p)
            .elements
            .iter_mut()
            .filter_map(|e| e.frame.as_mut())
        {
            frame[1] += 50.0;
        }
    };
    let uncovers: Then = |p| add(p, "아래", [20.0, 700.0, 300.0, 40.0]);
    let is_cut: Then = |p| {
        tree_of(p).has_gaps = true;
        p.during_later_tree = Some((4, |p| tree_of(p).has_gaps = false));
    };
    let has_no_ids: Then = |p| {
        tree_of(p).has_ids = false;
        p.during_later_tree = Some((4, |p| tree_of(p).has_ids = true));
    };
    for (has_board, change, before_the_keys, why) in [
        (true, None, 2, None),
        (true, Some(moves), 2, None),
        (true, Some(uncovers), 2, None),
        // Nothing tells that these keys are the keyboard, or the second one is not enough.
        (false, None, 4, Some("key +0 -")),
        (true, Some(is_cut), 4, Some("a part could not be read")),
        (
            true,
            Some(has_no_ids),
            4,
            Some("the identifiers did not come"),
        ),
    ] {
        let (phone, control, typed) = before_a_text_by_reading(has_board).await;
        at(&phone).during_later_tree = change.map(|change| (3, change));
        let report = control.type_read(typed).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(written(&phone), "가");
        // The first was for the caller, and the last saw the text.
        assert_eq!(at(&phone).trees_read, 1 + before_the_keys + 1);
        let notes = std::mem::take(&mut at(&phone).notes);
        assert_eq!(notes.len(), usize::from(why.is_some()), "{notes:?}");
        assert!(why.is_none_or(|why| notes[0].contains(why)), "{notes:?}");
        // Only the keyboard goes away, so the next tap does not have to wait.
        assert!(at(&phone).armed && !at(&phone).has_keys);
    }
}

// The durations in #393 cover the whole call, including cleanup. They do not
// tell us whether a tree arrived. Try both answers for each call separately.
#[tokio::test(start_paused = true)]
async fn a_slow_matching_tree_keeps_the_keyboard_connected_but_no_data_causes_a_retry() {
    for no_data in [false, true] {
        let (phone, control, typed) = before_a_text_by_reading(true).await;
        // After the caller's reading and the check with the on-screen keyboard.
        at(&phone).slow_read = Some(SlowRead {
            number: 3,
            quick: false,
            elapsed: Duration::from_millis(8028),
            no_data,
        });
        let report = control.type_read(typed).await;
        assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
        assert_eq!(report.typed.unwrap().verdict, Verdict::Exact);
        assert_eq!(written(&phone), "가");
        assert_eq!(key_presses(&phone), 4); // Two keys, down and up.
        let p = at(&phone);
        assert!(p.slow_read.is_none());
        assert_eq!(p.times_armed, if no_data { 2 } else { 1 });
        assert_eq!(p.trees_read, if no_data { 6 } else { 4 });
        if no_data {
            assert_eq!(p.released_after.first(), Some(&0));
            assert_eq!(
                p.notes,
                ["connects the keyboard twice: the screen was not read"]
            );
        } else {
            assert!(p.notes.is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_slow_check_after_typing_never_repeats_the_text() {
    for no_data in [false, true] {
        let (phone, control, typed) = before_a_text_by_reading(true).await;
        at(&phone).slow_read = Some(SlowRead {
            number: 4,
            quick: false,
            elapsed: Duration::from_millis(8034),
            no_data,
        });
        let report = control.type_read(typed).await;
        let verdict = report.typed.unwrap().verdict;
        assert_eq!(report.outcome, Outcome::Sent);
        if no_data {
            assert_eq!(verdict, Verdict::NotCompared);
            assert_eq!(report.reason, Some(Reason::NotConfirmed));
        } else {
            assert_eq!(verdict, Verdict::Exact);
            assert_eq!(report.reason, None);
        }
        assert_eq!(written(&phone), "가");
        assert_eq!(key_presses(&phone), 4);
        let p = at(&phone);
        assert!(p.slow_read.is_none());
        assert_eq!((p.times_armed, p.trees_read), (1, 4));
        assert!(p.notes.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn no_letter_goes_out_when_something_changes_between_the_two_readings() {
    let somebody_else: Then = |p| tree_of(p).elements[1].value = Some("하나".into());
    let withheld: Then = |p| {
        let elements = &mut tree_of(p).elements;
        elements[1].name = Some("비밀번호".into());
        elements[1].value = Some("other".into());
    };
    let title: Then = |p| tree_of(p).elements[0].name = Some("하나와의 대화".into());
    let more: Then = |p| tree_of(p).elements.extend(says(&["확인"]));
    // The keyboard did not cover this, or it may be a window.
    let above: Then = |p| add(p, "하나", [20.0, 300.0, 300.0, 40.0]);
    let window: Then = |p| {
        add(p, "하나", [20.0, 700.0, 300.0, 40.0]);
        add(p, "취소", [20.0, 750.0, 300.0, 40.0]);
    };
    let other_app: Then = |p| {
        p.front = Front::App(WEB.into());
        tree_of(p).app_name = Some("Web".into());
    };
    let other_field: Then = |p| {
        tree_of(p).elements[1].traits = Some(1 << 18 | 1 << 21);
        p.page = None;
    };
    let password: Then = |p| p.page.as_mut().unwrap().is_password = true;
    for (at_reading, name, change) in [
        (3, "somebody else", somebody_else),
        (3, "a value that nobody gets", withheld),
        (3, "the title", title),
        (3, "something more", more),
        (3, "something above the keyboard", above),
        (3, "a window where the keyboard was", window),
        (3, "another app", other_app),
        (3, "another field", other_field),
        (3, "a password", password),
        (2, "the title before the first", title),
        (2, "another app at first", other_app),
    ] {
        // The second text needs Caps Lock first, which is a key too.
        for text in ["가", "가 a"] {
            let (phone, control, mut typed) = before_a_text_by_reading(true).await;
            typed.text = text.into();
            at(&phone).during_later_tree = Some((at_reading, change));
            let report = control.type_read(typed).await;
            assert_eq!(report.outcome, Outcome::NotSent, "{name}");
            assert_eq!(key_presses(&phone), 0, "{name}");
            assert!(!at(&phone).armed && !at(&phone).has_keys, "{name}");
            let is_ascii = |note: &String| note.is_ascii() && !note.contains("Web");
            assert!(at(&phone).notes.iter().all(is_ascii), "{name}");
        }
    }
}

/// Reads the screen as `how` says, changes it before the next reading, and types.
async fn type_after(
    prepare: Then,
    change: Then,
    (quick, keep_words, text): (bool, bool, &str),
) -> (Shared, Report) {
    let (phone, control, mut typed) = before_a_text_by_reading(true).await;
    prepare(&mut at(&phone));
    typed.how.quick = quick;
    typed.seen = control
        .read_tree(typed.how.clone())
        .await
        .unwrap()
        .screen_id;
    typed.keep_words = keep_words;
    typed.text = text.into();
    change(&mut at(&phone));
    at(&phone).trees_read = 0;
    let report = control.type_read(typed).await;
    (phone, report)
}

const TEXTS: [(bool, bool, &str); 4] = [
    (true, false, "가"),
    (false, false, "가"),
    (true, false, "가 a"),
    (true, true, "가"),
];

#[tokio::test(start_paused = true)]
async fn no_letter_goes_out_when_a_field_held_another_text_for_the_caller() {
    let nothing: Then = |_| {};
    let somebody_else: Then = |p| tree_of(p).elements[1].value = Some("하나".into());
    let emptied: Then = |p| tree_of(p).elements[1].value = None;
    // Callers see that a field is empty now, so they get the new screen.
    for (change, reason) in [
        (somebody_else, Reason::OtherFieldText),
        (emptied, Reason::Moved),
    ] {
        for how in TEXTS {
            let (phone, report) = type_after(nothing, change, how).await;
            assert_eq!(report.outcome, Outcome::NotSent, "{how:?}");
            assert_eq!(report.reason.as_ref(), Some(&reason), "{how:?}");
            assert_eq!(key_presses(&phone), 0, "{how:?}");
            assert!(!at(&phone).has_keys, "{how:?}");
            assert_eq!(at(&phone).trees_read, 1, "{how:?}");
            if reason == Reason::Moved {
                continue;
            }
            let said = format!("{report:?} {}", report.reason.as_ref().unwrap());
            for secret in ["지우", "하나", "받는 사람"] {
                assert!(!said.contains(secret), "{how:?}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn what_changes_by_itself_or_may_be_a_password_does_not_stop_a_text() {
    fn other(p: &mut Phone, traits: u64, name: &str, identifier: Option<&str>, value: &str) {
        let element = &mut tree_of(p).elements[1];
        element.traits = Some(traits);
        element.name = Some(name.into());
        element.identifier = identifier.map(Into::into);
        element.value = Some(value.into());
    }
    let now: Then = |p| tree_of(p).elements[1].value = Some("other".into());
    let dots: Then = |p| tree_of(p).elements[1].value = Some("••••••".into());
    let cases: [(&str, Then, Then); 6] = [
        ("progress", |p| other(p, 0, "Progress", None, "step 1"), now),
        ("password", |p| other(p, 1 << 24, "Code", None, "one"), now),
        (
            "its name",
            |p| other(p, 1 << 18, "비밀번호", None, "one"),
            now,
        ),
        (
            "its identifier",
            |p| other(p, 1 << 18, "Entry", Some("login_pin"), "one"),
            now,
        ),
        ("dots", |p| other(p, 1 << 18, "Entry", None, "•••"), dots),
        (
            "dots now",
            |p| other(p, 1 << 18, "Entry", None, "one"),
            dots,
        ),
    ];
    for (name, prepare, change) in cases {
        for how in TEXTS {
            let (phone, report) = type_after(prepare, change, how).await;
            assert_eq!(report.outcome, Outcome::Sent, "{name} {how:?}");
            assert_eq!(written(&phone), how.2, "{name} {how:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_text_of_ohand_does_not_stop_the_next_one() {
    for keep_words in [false, true] {
        let (phone, control, mut typed) = before_a_text_by_reading(true).await;
        typed.keep_words = keep_words;
        for all in ["가", "가가", "가가가"] {
            typed.seen = control
                .read_tree(typed.how.clone())
                .await
                .unwrap()
                .screen_id;
            let report = control.type_read(typed.clone()).await;
            assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
            assert_eq!(written(&phone), all);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_first_change_of_the_keyboard_needs_no_other_look_at_the_keyboard_before() {
    let somebody_else: Then = |p| tree_of(p).elements[1].value = Some("하나".into());
    for change in [None, Some(somebody_else)] {
        let (phone, control, mut typed) = before_a_text_by_reading(true).await;
        typed.text = "가 a".into();
        // One before and one after the keyboard is connected, one for what Caps Lock did.
        at(&phone).during_later_tree = change.map(|change| (5, change));
        let report = control.type_read(typed).await;
        if change.is_none() {
            assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
            assert_eq!(written(&phone), "가 a");
            assert_eq!(at(&phone).trees_read, 6);
        } else {
            assert_eq!(report.outcome, Outcome::Unknown);
            assert_eq!(report.reason, Some(Reason::Moved));
            assert_eq!(written(&phone), "");
            assert!(!at(&phone).armed && !at(&phone).has_keys);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_stays_open_when_only_a_part_of_a_text_by_reading_arrived() {
    let (phone, control, mut typed) = before_a_text_by_reading(true).await;
    typed.text = "가나다".into();
    // Two keys for the first letter, each down and up.
    at(&phone).broken = Some((4, Break::Refuse));
    let report = control.type_read(typed).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(written(&phone), "가");
    assert!(!at(&phone).armed && !at(&phone).has_keys);
}

#[tokio::test(start_paused = true)]
async fn everything_is_closed_when_the_keyboard_stays_after_a_text_by_reading() {
    let (phone, control, typed) = before_a_text_by_reading(true).await;
    at(&phone).keeps_keys = true;
    let report = control.type_read(typed).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert!(at(&phone).unplugged > 0);
    assert!(!at(&phone).armed && !at(&phone).has_keys);
}

#[tokio::test(start_paused = true)]
async fn an_app_switcher_that_was_refused_is_not_open() {
    let phone = phone();
    let all = start(&phone);
    let report = no_more_than(0, &all).go(Go::Recents, vec![]).await;
    assert_not_sent(&report, &phone);
    let read = all.read_tree(keep_out(WEB)).await;
    assert!(read.is_ok(), "{read:?}");
}

/// Half of the double press may have opened it.
#[tokio::test(start_paused = true)]
async fn an_app_switcher_that_was_refused_halfway_may_be_open() {
    let phone = phone();
    let all = start(&phone);
    no_more_than(1, &all).go(Go::Recents, vec![]).await;
    let read = all.read_tree(keep_out(WEB)).await;
    assert!(matches!(read, Err(Unread::Refused(_))), "{read:?}");
}

#[tokio::test(start_paused = true)]
async fn a_turn_while_getting_ready_brings_a_new_reading_without_a_touch() {
    for action in ["tap", "swipe", "slide", "unknown", "upside down"] {
        let phone = if action == "slide" {
            with_slider()
        } else {
            phone()
        };
        let control = start(&phone);
        let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
        let change: Then = match action {
            "unknown" => |p| tree_of(p).orientation = None,
            "upside down" => |p| tree_of(p).orientation = Some(Orientation::UpsideDown),
            _ => |p| tree_of(p).orientation = Some(Orientation::LandscapeRight),
        };
        at(&phone).at_arm.push_back(change);
        at(&phone).arm_delay = Duration::from_millis(80);
        let report = match action {
            "swipe" => swiped(&control, &seen).await,
            "slide" => control.slide_read(sliding(vec![]), first).await,
            _ => {
                control
                    .tap_read(
                        TapRead {
                            seen: Some(seen.clone()),
                            ..reading()
                        },
                        first,
                    )
                    .await
            }
        };
        assert_not_sent(&report, &phone);
        let reason = match action {
            "unknown" | "upside down" => Reason::OrientationUnknown,
            _ => Reason::Landscape,
        };
        assert_eq!(report.reason, Some(reason), "{action}");
        let fresh = report.tree.unwrap();
        assert_ne!(fresh.screen_id, seen);
        assert_eq!(
            fresh.screen.orientation,
            tree_of(&mut at(&phone)).orientation
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_turn_stops_a_named_step_even_when_the_screen_turns_back() {
    let phone = phone();
    at(&phone)
        .at_arm
        .push_back(|p| tree_of(p).orientation = Some(Orientation::LandscapeLeft));
    at(&phone).during_second_tree = Some(|p| tree_of(p).orientation = Some(Orientation::Portrait));
    let batch = steps([called("확인"), Step::Go(Go::Home)]);
    let report = start(&phone).batch(batch).await;
    assert_eq!(stop(&report), (0, Outcome::NotSent, Reason::Landscape));
    assert!(report.stopped.unwrap().report.tree.is_none());
    assert_eq!(at(&phone).trees_read, 2);
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn opening_the_orientation_service_overlaps_getting_ready() {
    async fn elapsed(name: &str, open: u64, delay: u64) -> Duration {
        let phone = phone();
        tree_of(&mut at(&phone)).elements[0].name = Some(name.into());
        at(&phone).arm_delay = Duration::from_millis(80);
        at(&phone).orientation_open = Duration::from_millis(open);
        at(&phone).orientation_delay = Duration::from_millis(delay);
        let control = start(&phone);
        let start = Instant::now();
        let report = control.tap_read(reading(), first).await;
        assert_eq!(report.outcome, Outcome::Sent);
        start.elapsed()
    }
    for (name, readings) in [("사진", 1), ("확인", 2)] {
        let baseline = elapsed(name, 0, 0).await;
        // Preparation can hide opening the service, never the question itself.
        for (open, delay, extra) in [(0, 80, 80), (20, 20, 20), (80, 20, 20), (110, 20, 50)] {
            assert_eq!(
                elapsed(name, open, delay).await,
                baseline + Duration::from_millis(extra * readings),
                "{name} {open} {delay}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_turn_that_hides_the_target_on_the_second_reading_stops_the_batch() {
    let phone = phone();
    at(&phone).stream = None;
    at(&phone).during_second_tree = Some(|p| {
        tree_of(p).orientation = Some(Orientation::LandscapeLeft);
        tree_of(p).elements[0].name = Some("취소".into());
    });
    let report = start(&phone)
        .batch(steps([called("확인"), Step::Go(Go::Home)]))
        .await;
    assert_eq!(stop(&report), (0, Outcome::NotSent, Reason::Landscape));
    assert_eq!(at(&phone).trees_read, 2);
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_turn_does_not_show_the_app_that_came_during_the_new_reading() {
    let phone = phone();
    at(&phone)
        .at_arm
        .push_back(|p| tree_of(p).orientation = Some(Orientation::LandscapeRight));
    at(&phone).during_second_tree = Some(|p| p.front = Front::App(WEB.into()));
    let report = start(&phone)
        .tap_read(
            TapRead {
                how: keep_out(WEB),
                ..reading()
            },
            first,
        )
        .await;
    assert_not_sent(&report, &phone);
    assert!(report.tree.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_tap_checks_the_direction_once_the_phone_is_ready() {
    for delay in [80, 110] {
        let phone = phone();
        tree_of(&mut at(&phone)).elements[0].name = Some("사진".into());
        at(&phone).arm_delay = Duration::from_millis(80);
        // With a question sent at the start of arming, the old reply would
        // be available on the same poll as readiness, or even later.
        at(&phone).orientation_delay = Duration::from_millis(delay);
        at(&phone)
            .at_arm
            .push_back(|p| tree_of(p).orientation = Some(Orientation::LandscapeRight));
        let report = start(&phone).tap_read(reading(), first).await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::Landscape));
        assert_eq!(
            report.tree.unwrap().screen.orientation,
            Some(Orientation::LandscapeRight)
        );
    }
}

// --- Taps that lead to another app ---

fn at_the_top(phone: &Shared) {
    tree_of(&mut at(phone)).elements[0].frame = Some(TOP);
}

#[tokio::test(start_paused = true)]
async fn a_checked_tap_reports_only_a_confirmed_switch_between_apps() {
    for wait in [Wait::Checked, Wait::Drawn, Wait::Settled] {
        for front in [
            Front::App(APP.into()),
            Front::App(WEB.into()),
            Front::Home,
            Front::Locked,
        ] {
            let phone = phone();
            at_the_top(&phone);
            at(&phone).front_after_touch = Some(front.clone());
            let tap = TapRead { wait, ..reading() };
            let report = start(&phone).tap_read(tap, first).await;
            assert_eq!(report.outcome, Outcome::Sent, "{wait:?}");
            let switched = front == Front::App(WEB.into());
            assert_eq!(
                report.reason,
                switched.then_some(Reason::OtherApp),
                "{wait:?} {front:?}"
            );
            if switched {
                assert_eq!(report.front, Some(front));
                assert_eq!(report.front_changed, Some(true));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn reporting_a_switch_does_not_delay_the_tap_answer() {
    let times = async |then: Option<Then>| {
        let phone = phone();
        at(&phone).front_delay = Duration::from_millis(100);
        at(&phone).change_delay = Some(Duration::from_millis(300));
        at(&phone).after_touches = then.map(|then| (1, then));
        let tap = TapRead {
            wait: Wait::Seen,
            ..reading()
        };
        let began = Instant::now();
        let report = start(&phone).tap_read(tap, first).await;
        (report, began.elapsed())
    };
    let (report, usual) = times(None).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!(report.front, None);
    let (report, time) = times(Some(|p| p.front = Front::App(WEB.into()))).await;
    assert_eq!(report.reason, Some(Reason::OtherApp));
    assert_eq!(time, usual);
}

#[tokio::test(start_paused = true)]
async fn a_batch_stops_where_another_app_came() {
    let tap = || Step::TapRead {
        pick: Picker::new(|tree| Ok(tree.elements[0].id.clone())),
        press: Press::Once,
    };
    for (said, next) in [
        ("tap", tap()),
        ("swipe", one_swipe()),
        ("open", Step::Open(launch(APP))),
        ("home", Step::Go(Go::Home)),
        (
            "another destination",
            Step::Wait(Condition::Front(here().unwrap()), Duration::from_secs(5)),
        ),
    ] {
        let phone = phone();
        at(&phone).after_touches = Some((1, |p| p.front = Front::App(WEB.into())));
        let report = start(&phone).batch(steps([tap(), next])).await;
        assert_eq!(taps(&phone), 1, "{said}");
        assert!(at(&phone).launched.is_empty());
        let stopped = report.stopped.unwrap();
        assert_eq!((stopped.step, stopped.report.outcome), (0, Outcome::Sent));
        assert_eq!(stopped.report.reason, Some(Reason::OtherApp), "{said}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_may_check_or_wait_for_the_app_that_came() {
    let web = Condition::Front(Expect::App(WEB.into()));
    for next in [
        Step::Check(web.clone()),
        Step::Wait(web, Duration::from_secs(5)),
    ] {
        let phone = phone();
        at(&phone).after_touches = Some((1, |p| p.front = Front::App(WEB.into())));
        let tap = Step::TapRead {
            pick: Picker::new(|tree| Ok(tree.elements[0].id.clone())),
            press: Press::Once,
        };
        let report = start(&phone).batch(steps([tap, next])).await;
        assert!(report.stopped.is_none(), "{:?}", report.stopped);
        assert_eq!(report.done.len(), 2);
        assert_eq!(report.done[0].front_changed, Some(true));
        assert_eq!(report.done[1].front, Some(Front::App(WEB.into())));
        assert_eq!(taps(&phone), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_returns_before_the_answer_does_not_guess_the_new_app() {
    let phone = phone();
    at_the_top(&phone);
    at(&phone).after_touches = Some((1, |p| {
        p.front = Front::App(WEB.into());
        p.front_delay = Duration::from_secs(3);
    }));
    let began = Instant::now();
    let report = start(&phone).tap_read(reading(), first).await;
    assert_eq!((report.outcome, report.reason), (Outcome::Sent, None));
    assert_eq!((report.front, report.front_changed), (None, None));
    assert_eq!(taps(&phone), 1);
    assert!(began.elapsed() < Duration::from_secs(3));
}

mod unconfirmed_stop {
    use super::*;

    fn failures() -> [Then; 4] {
        [
            |p| p.tree.as_mut().unwrap().has_ended = false,
            |p| p.endless = 1,
            |p| p.tree = Err(Unread::CleanupUnconfirmed),
            // No screen was returned, but its stop failed too.
            |p| {
                p.tree = Err(Unread::ServiceMissing);
                p.endless = 1;
            },
        ]
    }

    fn reason() -> Reason {
        Reason::NoScreen(Fault::Failed(Unread::CleanupUnconfirmed.to_string()))
    }

    #[track_caller]
    fn stopped(phone: &Shared, reads: usize) {
        assert!(held_keys(phone).is_empty());
        let p = at(phone);
        assert_eq!(
            (p.tree_requests, p.trees_read, p.connected_at.len()),
            (reads, reads, 1)
        );
        assert!(!p.has_keys);
    }

    #[tokio::test(start_paused = true)]
    async fn a_timed_out_field_read_cannot_retry_or_send_a_key() {
        for number in [1, 2] {
            let (phone, control, _) = on_a_page(message(""), Layout::English).await;
            at(&phone).slow_read = Some(SlowRead {
                number,
                // Both selection and arming check the field's identifier.
                quick: false,
                elapsed: Limits::default().call + Duration::from_secs(1),
                no_data: false,
            });
            let text = || Type {
                field: Field::Focused,
                ..typing("7")
            };
            let report = control.type_text(text()).await;
            assert_not_sent(&report, &phone);
            assert_eq!(report.reason, Some(reason()));
            assert_eq!(at(&phone).tree_requests, number);
            assert!(!at(&phone).has_keys);
            let next = control.type_text(text()).await;
            assert_eq!(next.outcome, Outcome::Sent);
            assert_eq!(key_downs(&phone).len(), 1);
            assert_eq!(written(&phone), "7");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn neither_field_selection_nor_arming_can_allow_a_key() {
        for fail in failures() {
            for n in [2, 1] {
                let (phone, control, _) = on_a_page(message(""), Layout::Korean).await;
                at(&phone).during_later_tree = Some((n, fail));
                let report = control
                    .type_text(Type {
                        field: Field::Focused,
                        ..typing("가")
                    })
                    .await;
                assert_not_sent(&report, &phone);
                assert_eq!(report.reason, Some(reason()));
                stopped(&phone, n);
                assert!(!at(&phone).armed);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_tap_and_its_text_each_need_a_finished_reading() {
        for fail in failures() {
            for n in 1..=3 {
                let (phone, control, seen) = before_a_text(message(""), 0).await;
                at(&phone).during_later_tree = Some((n, fail));
                let mut batch = seen_steps(seen, [point(), enter("가", Field::Focused)]);
                batch.show = false;
                let report = control.batch(batch).await;
                let sent = usize::from(n > 1);
                assert_no_key(&phone, &report, sent, &reason());
                assert_eq!(taps(&phone), sent);
                if sent > 0 {
                    assert_eq!(report.done[0].outcome, Outcome::Sent);
                    assert_eq!(at(&phone).events.last(), Some(&Event::Up));
                }
                stopped(&phone, n);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sent_letters_stay_sent_but_cannot_authorize_another_step() {
        for fail in failures() {
            let (phone, control, seen) = before_a_text(message(""), 0).await;
            at(&phone).during_later_tree = Some((4, fail));
            let mut batch = seen_steps(
                seen,
                [point(), enter("가", Field::Focused), Step::Key(Key::Left)],
            );
            batch.show = false;
            let result = control.batch(batch).await;
            assert_eq!(result.done.len(), 1);
            let step = result.stopped.unwrap();
            assert_eq!((step.step, step.more_sent), (1, 0));
            assert_eq!(step.report.outcome, Outcome::Sent);
            assert_eq!(step.report.typed.unwrap().verdict, Verdict::NotCompared);
            assert_eq!((taps(&phone), key_downs(&phone).len()), (1, 2));
            stopped(&phone, 4);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_keyboard_check_cannot_allow_a_second_switch() {
        for fail in failures() {
            let (phone, control, seen) = before_a_text(message(""), 0).await;
            at(&phone).caps_switches = false;
            at(&phone).during_later_tree = Some((4, fail));
            let mut batch = seen_steps(seen, [point(), enter("가 a 나", Field::Focused)]);
            batch.show = false;
            let step = control.batch(batch).await.stopped.unwrap();
            assert_eq!(step.report.outcome, Outcome::Unknown);
            assert_eq!(step.report.reason, Some(reason()));
            assert_eq!((caps_presses(&phone), key_downs(&phone).len()), (1, 1));
            stopped(&phone, 4);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn return_needs_a_finished_field_check() {
        for fail in failures() {
            let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
            let report = control.type_text(vouched("가", Layout::Korean, seen)).await;
            assert_eq!(report.outcome, Outcome::Sent);
            let seen = Some(control.capture().await.unwrap().id);
            at(&phone).during_tree = Some(fail);
            let report = control
                .press_key(KeyPress {
                    seen,
                    ..key(Key::Return)
                })
                .await;
            assert_eq!(
                (report.outcome, report.reason),
                (Outcome::NotSent, Some(reason()))
            );
            assert!(!at(&phone).events.contains(&RETURN));
            stopped(&phone, 3);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_visible_result_cannot_authorize_submit_after_a_failed_stop() {
        for fail in failures() {
            let phone = phone();
            at(&phone).elements = field();
            at(&phone).page = Some(message(""));
            at(&phone).keyboard = Some(Layout::Korean);
            at(&phone).field_after_keys = Some("가".into());
            at(&phone).during_second_tree = Some(fail);
            let report = start(&phone)
                .type_text(Type {
                    submit: true,
                    ..typing("가")
                })
                .await;
            assert_eq!(
                (report.outcome, report.reason),
                (Outcome::Unknown, Some(Reason::ReturnHeldBack))
            );
            assert!(!report.typed.unwrap().returned);
            assert!(!at(&phone).events.contains(&RETURN));
            stopped(&phone, 2);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_password_field_search_does_not_repeat_the_reading() {
        for fail in failures() {
            let phone = phone();
            at(&phone).during_tree = Some(fail);
            assert_eq!(
                start(&phone).password_field(here().unwrap()).await,
                Err(reason())
            );
            assert!(at(&phone).events.is_empty());
            stopped(&phone, 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_partial_text_gets_no_more_keys_and_no_undo() {
        for fail in failures() {
            let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
            at(&phone).during_second_tree = Some(fail);
            let report = control
                .type_text(vouched("가 a 나", Layout::Korean, seen))
                .await;
            assert_eq!(report.outcome, Outcome::Unknown);
            assert_eq!(report.reason, Some(reason()));
            assert_eq!(written(&phone), "가 a");
            assert_eq!((caps_presses(&phone), backspaces(&phone)), (1, 0));
            stopped(&phone, 2);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_finished_text_keeps_its_outcome_and_releases_the_keyboard() {
        for fail in failures() {
            let (phone, control, _) = on_a_page(message(""), Layout::Korean).await;
            at(&phone).during_later_tree = Some((3, fail));
            let text = Type {
                field: Field::Focused,
                ..typing("가")
            };
            let report = control.type_text_and(text, Wait::Checked).await;
            assert_eq!(
                (report.outcome, report.reason),
                (Outcome::Sent, Some(reason()))
            );
            assert_eq!(report.typed.unwrap().verdict, Verdict::NotCompared);
            assert_eq!(key_downs(&phone).len(), 2);
            assert!(!at(&phone).armed);
            stopped(&phone, 3);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_final_read_cannot_replay_text_or_block_a_later_tap_or_text() {
        let (phone, control, _) = on_a_page(message(""), Layout::English).await;
        at(&phone).during_later_tree = Some((3, |p| tree_of(p).has_ended = false));
        let request = |text| Type {
            field: Field::Focused,
            ..typing(text)
        };
        let sent = control.type_text_and(request("7"), Wait::Checked).await;
        assert_eq!((sent.outcome, sent.reason), (Outcome::Sent, Some(reason())));
        assert_eq!(sent.typed.unwrap().verdict, Verdict::NotCompared);
        stopped(&phone, 3);
        // The next authorized request gets a new AX socket on the same tunnel.
        tree_of(&mut at(&phone)).has_ended = true;
        let tap = control.tap_read(reading(), first).await;
        assert_eq!((tap.outcome, tap.reason), (Outcome::Sent, None));
        let next = control.type_text_and(request("8"), Wait::Checked).await;
        assert_eq!(next.outcome, Outcome::Sent, "{:?}", next.reason);
        assert_eq!(next.typed.unwrap().verdict, Verdict::Exact);
        assert_eq!(written(&phone), "78");
        assert_eq!((taps(&phone), key_downs(&phone).len()), (1, 2));
        assert_eq!(at(&phone).connected_at.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_key_needs_its_own_completed_reading() {
        for fail in failures() {
            let (phone, control, seen) = before_a_text(message(""), 0).await;
            at(&phone).during_later_tree = Some((5, fail));
            let mut batch = seen_steps(
                seen,
                [point(), enter("가", Field::Focused), Step::Key(Key::Left)],
            );
            batch.show = false;
            let result = control.batch(batch).await;
            assert_eq!(result.done.len(), 2);
            assert_eq!(result.done[1].outcome, Outcome::Sent);
            let step = result.stopped.unwrap();
            assert_eq!((step.step, step.more_sent), (2, 0));
            assert_eq!(step.report.outcome, Outcome::NotSent);
            assert_eq!(step.report.reason, Some(reason()));
            assert!(!at(&phone).events.contains(&RETURN));
            assert_eq!((taps(&phone), key_downs(&phone).len()), (1, 2));
            stopped(&phone, 5);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn even_an_empty_reading_needs_to_stop_before_another_one() {
        let (phone, control, seen) = on_a_page(message(""), Layout::Korean).await;
        at(&phone).during_tree = Some(|p| {
            p.page.as_mut().unwrap().unread = 1;
            p.tree.as_mut().unwrap().has_ended = false;
        });
        let report = control.type_text(vouched("가", Layout::Korean, seen)).await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(reason()));
        stopped(&phone, 1);
    }
}

#[tokio::test(start_paused = true)]
async fn first_listener_during_the_field_read() {
    let first: Then = |p| {
        let tx = Publisher::default();
        tell(&tx, here_front());
        p.heard = Some(tx);
    };
    let back: Then = |p| {
        let tx = Publisher::default();
        tell(&tx, Front::Home);
        tell(&tx, here_front());
        p.heard = Some(tx);
    };
    for (existing, change, n) in [(false, first, 40), (false, back, 0), (true, first, 0)] {
        let phone = phone();
        if existing {
            at(&phone).heard = Some(Publisher::default());
        }
        at(&phone).elements = field();
        at(&phone).during_read = Some(change);
        let report = start(&phone).type_text(typing(&"!".repeat(20))).await;
        assert_eq!(
            report.outcome,
            if n == 0 {
                Outcome::NotSent
            } else {
                Outcome::Sent
            }
        );
        assert_eq!(key_downs(&phone).len(), n);
        assert!(held_keys(&phone).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_text_starts_with_its_first_field_check() {
    for batch in [false, true] {
        for (existing, away) in [(false, false), (true, false), (true, true), (false, true)] {
            let (phone, control, mut typed) = before_a_text_by_reading(true).await;
            let text = "가나".repeat(12);
            typed.text = text.clone();
            if existing {
                let tx = Publisher::default();
                tell(&tx, here_front());
                at(&phone).heard = Some(tx);
            }
            let same: Then = |p| {
                let tx = p.heard.get_or_insert_with(Publisher::default);
                tell(tx, here_front());
            };
            let back: Then = |p| {
                let tx = p.heard.get_or_insert_with(Publisher::default);
                tell(tx, Front::Home);
                tell(tx, here_front());
            };
            at(&phone).during_tree = Some(if away { back } else { same });
            if batch {
                let result = control.batch(steps([enter(&text, Field::Focused)])).await;
                if away {
                    assert_eq!(result.stopped.unwrap().report.outcome, Outcome::NotSent);
                }
            } else {
                let result = control.type_read(typed).await;
                if away {
                    assert_eq!(result.outcome, Outcome::NotSent);
                }
            }
            assert_eq!(key_downs(&phone).len(), if away { 0 } else { 48 });
            assert!(held_keys(&phone).is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn losing_the_whole_record_stops_an_ongoing_text() {
    let phone = phone();
    telling(&phone);
    let (job, _) = typing_told(&phone).await;
    at(&phone).heard = None;
    let report = job.await.unwrap();
    assert_eq!(report.outcome, Outcome::Unknown);
    assert_eq!(key_downs(&phone).len(), 20);
    assert!(held_keys(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_short_entry_needs_the_same_listener_even_if_the_app_name_matches() {
    for replace in [false, true] {
        let phone = phone();
        let tx = Publisher::default();
        tell(&tx, here_front());
        at(&phone).heard = Some(tx);
        at(&phone).elements = field();
        at(&phone).during_read = Some(if replace {
            |p| {
                let new = Publisher::default();
                tell(&new, here_front());
                p.heard = Some(new);
            }
        } else {
            |p| tell(p.heard.as_ref().unwrap(), here_front())
        });
        let report = start(&phone).type_text(typing("!")).await;
        assert_eq!(
            report.outcome,
            if replace {
                Outcome::NotSent
            } else {
                Outcome::Sent
            }
        );
        assert_eq!(key_downs(&phone).len(), if replace { 0 } else { 2 });
        assert!(held_keys(&phone).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_return_keeps_the_verdict_without_the_field() {
    let phone = phone();
    at(&phone).elements = field();
    at(&phone).field_after_keys = Some("가나".into());
    let seen = phone.clone();
    let control = start(&phone).asking_first(move || {
        if key_downs(&seen).len() < 4 {
            Ok(())
        } else {
            Err("permission ended".into())
        }
    });
    let mut text = typing("가나");
    text.submit = true;
    let report = control.type_text(text).await;
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(matches!(report.reason, Some(Reason::Refused(_))));
    assert!(report.front.is_none() && report.front_changed.is_none());
    assert!(report.screen.is_none() && report.capture.is_none() && report.checked.is_none());
    let typed = report.typed.unwrap();
    assert_eq!((typed.verdict, typed.returned), (Verdict::Exact, false));
    assert!(typed.before.is_none() && typed.after.is_none());
    assert_eq!(key_downs(&phone).len(), 4);
    assert!(!at(&phone).events.contains(&RETURN));
    assert!(held_keys(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_first_publication_and_a_new_channel_are_different_at_return() {
    for case in ["same", "empty", "gone", "replacement", "late", "back"] {
        let phone = phone();
        at(&phone).elements = field();
        at(&phone).field_after_keys = Some("가나".into());
        if case != "late" {
            at(&phone).heard = Some(Publisher::default());
        }
        let control = start(&phone);
        let mut request = typing("가나");
        request.submit = true;
        let job = tokio::spawn(async move { control.type_text(request).await });
        while key_downs(&phone).len() < 4 && !job.is_finished() {
            sleep(Duration::from_millis(1)).await;
        }
        {
            let mut p = at(&phone);
            if matches!(case, "replacement" | "late") {
                p.heard = Some(Publisher::default());
            }
            if case == "gone" {
                p.heard = None;
            } else if case != "empty" {
                let tx = p.heard.as_ref().unwrap();
                if case == "back" {
                    tell(tx, Front::Home);
                }
                tell(tx, here_front());
            }
        }
        let report = job.await.unwrap();
        let typed = report.typed.unwrap();
        assert_eq!(
            (typed.verdict, typed.returned),
            (Verdict::Exact, case == "same"),
            "{case}"
        );
        if !typed.returned {
            assert!(report.front.is_none() && report.front_changed.is_none());
            assert!(report.screen.is_none() && report.checked.is_none());
        }
        sleep(Duration::from_secs(2)).await;
        assert_eq!(key_downs(&phone).len(), 4 + usize::from(typed.returned));
        assert!(held_keys(&phone).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_receiver_cannot_cover_the_start_of_the_text() {
    for front in [Front::Home, here_front()] {
        let phone = phone();
        at(&phone).elements = field();
        let control = start(&phone);
        let job = tokio::spawn(async move { control.type_text(typing(&"가나".repeat(12))).await });
        while key_downs(&phone).len() < 20 && !job.is_finished() {
            sleep(Duration::from_millis(1)).await;
        }
        let heard = Publisher {
            latest_only: true,
            ..Publisher::default()
        };
        tell(&heard, front);
        at(&phone).heard = Some(heard);
        let report = job.await.unwrap();
        assert_eq!(report.outcome, Outcome::Unknown);
        sleep(Duration::from_secs(6)).await;
        assert_eq!(key_downs(&phone).len(), 20);
        assert!(held_keys(&phone).is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_latest_only_receiver_cannot_authorize_the_first_input() {
    fn open(p: &mut Phone) {
        let tx = Publisher {
            latest_only: true,
            ..Publisher::default()
        };
        tell(&tx, here_front());
        p.heard = Some(tx);
    }
    for stage in ["read", "arm", "permit"] {
        for mode in ["plain", "clear", "paste", "submit", "replace"] {
            let p = phone();
            at(&p).elements = field();
            let mut req = typing("!");
            req.submit = mode == "submit";
            req.clear = mode == "clear";
            if req.clear || mode == "replace" {
                at(&p).elements[0].value = Some("old".into());
            }
            if mode == "paste" {
                req.method = Method::Paste;
            }
            if stage == "read" {
                at(&p).during_read = Some(open);
            }
            if stage == "arm" {
                at(&p).at_arm.push_back(open);
            }
            let copy = p.clone();
            let control = start(&p).asking_first(move || {
                if stage == "permit" {
                    open(&mut at(&copy));
                }
                Ok(())
            });
            let report = control.type_text(req).await;
            sleep(Duration::from_secs(8)).await;
            assert_eq!(
                report.outcome,
                Outcome::NotSent,
                "{stage} {mode} {:?}",
                report.reason
            );
            assert!(at(&p).events.is_empty(), "{stage} {mode}");
            assert!(held_keys(&p).is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_empty_receiver_can_interrupt_an_entry_on_its_first_update() {
    use std::sync::atomic::AtomicUsize;

    fn publish(p: &mut Phone) {
        tell(p.heard.as_ref().unwrap(), here_front());
    }

    for (when, action) in [
        ("read", "paste"),
        ("arm", "paste"),
        ("first", "paste"),
        ("first", "clear"),
        ("first", "submit"),
        ("first", "type"),
        ("second", "paste"),
        ("second", "clear"),
    ] {
        let phone = phone();
        let mut request = typing("1");
        request.submit = action == "submit";
        request.clear = action == "clear";
        if action == "paste" {
            request.method = Method::Paste;
        }
        {
            let mut p = at(&phone);
            p.elements = field();
            if request.clear {
                p.elements[0].value = Some("old".into());
            }
            p.heard = Some(Publisher {
                latest_only: true,
                ..Publisher::default()
            });
            match when {
                "read" => p.during_read = Some(publish),
                "arm" => p.at_arm.push_back(publish),
                _ => {}
            }
        }
        let calls = AtomicUsize::new(0);
        let copy = phone.clone();
        let control = start(&phone).asking_first(move || {
            if matches!(
                (when, calls.fetch_add(1, Ordering::Relaxed)),
                ("first", 0) | ("second", 1)
            ) {
                publish(&mut at(&copy));
            }
            Ok(())
        });
        let report = control.type_text(request).await;
        let started = when == "second";
        assert_eq!(
            report.outcome,
            if started {
                Outcome::Unknown
            } else {
                Outcome::NotSent
            },
            "{when} {action}"
        );
        assert_eq!(report.reason, Some(Reason::Interrupted));
        sleep(Duration::from_secs(8)).await;
        assert!(held_keys(&phone).is_empty());
        let p = at(&phone);
        assert!(p.heard.as_ref().unwrap().borrow().is_some());
        match (when, action) {
            ("second", "paste") => assert_eq!(p.events, [Event::Paste]),
            ("second", "clear") => assert_eq!(
                p.events,
                [
                    Event::Key(keys::LEFT_COMMAND, true),
                    Event::Key(keys::LEFT_COMMAND, false)
                ]
            ),
            _ => assert!(p.events.is_empty()),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_verified_receiver_or_continuous_history_supports_repeated_entries() {
    for latest_only in [true, false] {
        let phone = phone();
        let receiver = Publisher {
            latest_only,
            ..Publisher::default()
        };
        tell(&receiver, here_front());
        at(&phone).heard = Some(receiver);
        let control = start(&phone);
        for _ in 0..3 {
            {
                let mut p = at(&phone);
                p.elements = field();
                p.field_after_keys = Some("!".into());
                p.at_arm
                    .push_back(|p| tell(p.heard.as_ref().unwrap(), here_front()));
            }
            let before = key_downs(&phone).len();
            let report = control.type_text(typing("!")).await;
            assert_eq!(report.outcome, Outcome::Sent);
            assert_eq!(report.typed.unwrap().verdict, Verdict::Exact);
            assert!(at(&phone).at_arm.is_empty());
            sleep(Duration::from_secs(8)).await;
            assert_eq!(key_downs(&phone).len(), before + 2);
            assert!(held_keys(&phone).is_empty());
        }
    }
}

// Move the paused runtime inside a synchronous permission or device callback.
fn advance_during_call(by: Duration) {
    use futures_util::FutureExt;
    let start = Instant::now();
    let _ = tokio::time::advance(by).now_or_never();
    assert_eq!(start.elapsed(), by);
}

// The worker must return to the scheduler before the first touch is polled.
fn spend_budget() {
    use futures_util::FutureExt;
    for _ in 0..1024 {
        if tokio::task::consume_budget().now_or_never().is_none() {
            return;
        }
    }
    panic!("no cooperative budget in this test");
}

async fn last_revision_at_deadline(second: bool, nanos: u64, schedule: bool) {
    use std::sync::atomic::AtomicUsize;
    let phone = phone();
    let channel = Publisher::default();
    tell(&channel, here_front());
    at(&phone).heard = Some(channel);
    let control = start(&phone);
    assert_eq!(control.front().await.unwrap(), here_front());

    // With a ready worker on a paused runtime the request starts at this tick.
    let limits = Limits::default();
    let deadline = Instant::now() + if second { limits.batch } else { limits.action };
    let permit_end = deadline - Duration::from_nanos(2);
    let delay = Duration::from_nanos(if schedule { 1 } else { nanos });
    let resumed = Arc::new(AtomicBool::new(false));
    let ran = resumed.clone();
    let index = usize::from(second);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let device = phone.clone();
    let guarded = control.asking_first(move || {
        if count.fetch_add(1, Ordering::SeqCst) == index {
            assert_eq!(taps(&device), index);
            advance_during_call(permit_end - Instant::now());
            assert_eq!(Instant::now(), permit_end);
            at(&device).revision_delay = Some(delay);
            if schedule {
                spend_budget();
                let probe = device.clone();
                let ran = ran.clone();
                tokio::spawn(async move {
                    assert_eq!(Instant::now(), permit_end + delay);
                    assert!(at(&probe).revision_delay.is_none());
                    assert_eq!(taps(&probe), index);
                    advance_during_call(Duration::from_nanos(nanos - 1));
                    assert_eq!(Instant::now(), permit_end + Duration::from_nanos(nanos));
                    ran.store(true, Ordering::SeqCst);
                });
            }
        }
        Ok(())
    });

    let report = if second {
        let batch = guarded
            .batch(Batch {
                show: false,
                ..steps([point(), point(), point()])
            })
            .await;
        let stop = batch.stopped.unwrap();
        assert_eq!((stop.step, stop.more_sent), (1, 0));
        stop.report
    } else {
        guarded
            .tap(Tap {
                wait: Wait::Sent,
                ..middle()
            })
            .await
    };
    let pairs = taps(&phone);
    assert!(control.close().await);
    assert_eq!(resumed.load(Ordering::SeqCst), schedule);
    let p = at(&phone);
    assert!(p.revision_delay.is_none());
    let downs: Vec<_> = p
        .events
        .iter()
        .zip(&p.times)
        .filter_map(|(event, time)| (*event == Event::Down).then_some(*time))
        .collect();
    let expected = index + usize::from(nanos == 1);
    println!(
        "second={second} permit_ns=-2 schedule={schedule} dispatch_ns={} calls={} down_ns={:?} pairs={pairs} outcome={:?} reason={:?}",
        nanos as i64 - 2,
        calls.load(Ordering::SeqCst),
        downs
            .iter()
            .map(|t| if *t >= deadline {
                (*t - deadline).as_nanos() as i128
            } else {
                -((deadline - *t).as_nanos() as i128)
            })
            .collect::<Vec<_>>(),
        report.outcome,
        report.reason
    );
    println!("events={:?}", p.events);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        index + 1 + usize::from(schedule && nanos == 1)
    );
    assert_eq!(pairs, expected);
    assert_eq!(p.events, [Event::Down, Event::Up].repeat(expected));
    assert!(downs.iter().all(|t| *t < deadline));
    assert_eq!(report.reason, Some(Reason::OutOfTime));
    if nanos == 1 {
        assert_eq!(downs[index], permit_end + delay);
        assert_eq!(report.outcome, Outcome::Unknown);
    } else {
        assert_eq!(report.outcome, Outcome::NotSent);
    }
}

#[tokio::test(start_paused = true)]
async fn last_revision_single_before_deadline() {
    last_revision_at_deadline(false, 1, false).await;
}

#[tokio::test(start_paused = true)]
async fn last_revision_single_at_deadline() {
    last_revision_at_deadline(false, 2, false).await;
}

#[tokio::test(start_paused = true)]
async fn last_revision_single_after_deadline() {
    last_revision_at_deadline(false, 3, false).await;
}

#[tokio::test(start_paused = true)]
async fn last_revision_second_before_deadline() {
    last_revision_at_deadline(true, 1, false).await;
}

#[tokio::test(start_paused = true)]
async fn last_revision_second_at_deadline() {
    last_revision_at_deadline(true, 2, false).await;
}

#[tokio::test(start_paused = true)]
async fn last_revision_second_after_deadline() {
    last_revision_at_deadline(true, 3, false).await;
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_single_before_deadline() {
    last_revision_at_deadline(false, 1, true).await;
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_single_at_deadline() {
    last_revision_at_deadline(false, 2, true).await;
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_single_after_deadline() {
    last_revision_at_deadline(false, 3, true).await;
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_second_before_deadline() {
    last_revision_at_deadline(true, 1, true).await;
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_second_at_deadline() {
    last_revision_at_deadline(true, 2, true).await;
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_second_after_deadline() {
    last_revision_at_deadline(true, 3, true).await;
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_checks_each_displaced_permit() {
    use futures_util::FutureExt;
    use std::sync::atomic::AtomicUsize;
    for case in [
        "replace",
        "return",
        "stop",
        "revoke",
        "renewed_return",
        "renewed_expiry",
        "steady",
        "partial",
        "held",
    ] {
        let phone = phone();
        let channel = Publisher::default();
        tell(&channel, here_front());
        at(&phone).heard = Some(channel);
        at(&phone).down_yields = 4;
        let control = start(&phone);
        assert_eq!(control.front().await.unwrap(), here_front());
        let index = usize::from(case == "partial");
        let calls = Arc::new(AtomicUsize::new(0));
        let permits = calls.clone();
        let device = phone.clone();
        let cancel = control.clone();
        let changed = Arc::new(AtomicBool::new(false));
        let ran = changed.clone();
        let guarded = control.asking_first(move || {
            let call = permits.fetch_add(1, Ordering::SeqCst);
            if call == index {
                spend_budget();
                let probe = device.clone();
                let cancel = cancel.clone();
                let ran = ran.clone();
                tokio::spawn(async move {
                    assert_eq!(taps(&probe), index);
                    match case {
                        "replace" => at(&probe).heard = Some(Publisher::default()),
                        "return" => {
                            let p = at(&probe);
                            let tx = p.heard.as_ref().unwrap();
                            tell(tx, Front::App(WEB.into()));
                            tell(tx, here_front());
                        }
                        "stop" => {
                            let _ = cancel.stop().now_or_never();
                        }
                        _ => {}
                    }
                    ran.store(true, Ordering::SeqCst);
                });
            } else if call > index {
                assert!(ran.load(Ordering::SeqCst));
                assert_eq!(call, index + 1);
                match case {
                    "partial" | "revoke" => return Err("revoked".into()),
                    "renewed_return" => {
                        let p = at(&device);
                        let tx = p.heard.as_ref().unwrap();
                        tell(tx, Front::App(WEB.into()));
                        tell(tx, here_front());
                    }
                    "renewed_expiry" => advance_during_call(Limits::default().action),
                    "held" => {
                        let cancel = cancel.clone();
                        let probe = device.clone();
                        tokio::spawn(async move {
                            assert_eq!((downs(&probe), lifts(&probe)), (1, 0));
                            let _ = cancel.stop().now_or_never();
                        });
                    }
                    _ => {}
                }
            }
            Ok(())
        });
        let report = guarded
            .tap(Tap {
                wait: Wait::Sent,
                press: if case == "partial" {
                    Press::Twice
                } else {
                    Press::Once
                },
                ..middle()
            })
            .await;
        let expected = match case {
            "steady" => Outcome::Sent,
            "held" | "partial" => Outcome::Unknown,
            _ => Outcome::NotSent,
        };
        sleep(Duration::from_secs(2)).await;
        assert!(control.close().await);
        println!(
            "{case}: calls={} events={:?} outcome={:?} reason={:?}",
            calls.load(Ordering::SeqCst),
            at(&phone).events,
            report.outcome,
            report.reason
        );
        assert!(changed.load(Ordering::SeqCst), "{case}");
        assert_eq!(report.outcome, expected, "{case}");
        assert_eq!(
            at(&phone).events,
            [Event::Down, Event::Up].repeat(usize::from(expected != Outcome::NotSent)),
            "{case}"
        );
        let renewals = usize::from(case != "stop");
        assert_eq!(calls.load(Ordering::SeqCst), index + 1 + renewals, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn yielded_revision_repeated_dispatch_never_replays_a_down() {
    use std::sync::atomic::AtomicUsize;
    let phone = phone();
    let control = start(&phone);
    at(&phone).down_yields = 4;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let device = phone.clone();
    let guarded = control.asking_first(move || {
        let call = count.fetch_add(1, Ordering::SeqCst);
        assert_eq!(taps(&device), call / 2);
        if call.is_multiple_of(2) {
            spend_budget();
        }
        Ok(())
    });
    let batch = guarded
        .batch(Batch {
            show: false,
            ..steps([point(), point(), point()])
        })
        .await;
    assert!(control.close().await);
    assert!(batch.stopped.is_none());
    assert_eq!(batch.done.len(), 3);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up].repeat(3));
    assert_eq!(calls.load(Ordering::SeqCst), 6);
}

// Together with the six last_revision tests, cover both entry points for
// the twelve original permission and foreground cases without private hooks.
#[tokio::test(start_paused = true)]
async fn tap_permission_history_and_stop_matrix() {
    use futures_util::FutureExt;
    use std::sync::atomic::AtomicUsize;

    for case in [
        "return",
        "eof",
        "replace_same",
        "remove",
        "doubt_recover",
        "same",
        "revoke",
        "cancel",
        "inside",
    ] {
        for index in 0..=1 {
            let phone = phone();
            let channel = Publisher {
                latest_only: case == "eof",
                ..Default::default()
            };
            tell(&channel, here_front());
            at(&phone).heard = Some(channel);
            let control = start(&phone);
            assert_eq!(control.front().await.unwrap(), here_front());
            let span = if index == 0 {
                Limits::default().action
            } else {
                Limits::default().batch
            };
            let deadline = Instant::now() + span;
            let calls = Arc::new(AtomicUsize::new(0));
            let seq = calls.clone();
            let p = phone.clone();
            let stop = control.clone();
            let guarded = control.asking_first(move || {
                if seq.fetch_add(1, Ordering::SeqCst) == index {
                    assert_eq!(taps(&p), index);
                    match case {
                        "return" | "doubt_recover" | "same" => {
                            let state = at(&p);
                            let tx = state.heard.as_ref().unwrap();
                            if case == "return" {
                                tell(tx, Front::App(WEB.into()));
                            } else if case == "doubt_recover" {
                                tell(tx, Front::Unclear("switching".into()));
                            }
                            tell(tx, here_front());
                        }
                        "eof" => {
                            // Retain the same receiver after its sender disappears.
                            let mut state = at(&p);
                            let old = state.heard.take().unwrap().subscribe();
                            assert!(old.has_changed().is_err());
                            state.closed_fronts = Some(old);
                        }
                        "replace_same" => {
                            let replacement = Publisher::default();
                            tell(&replacement, here_front());
                            at(&p).heard = Some(replacement);
                        }
                        "remove" => at(&p).heard = None,
                        "revoke" => return Err("revoked".into()),
                        "cancel" => {
                            let _ = stop.stop().now_or_never();
                        }
                        "inside" => advance_during_call(deadline - Instant::now()),
                        _ => unreachable!(),
                    }
                }
                Ok(())
            });
            let outcome = if index == 0 {
                guarded
                    .tap(Tap {
                        wait: Wait::Sent,
                        ..middle()
                    })
                    .await
                    .outcome
            } else {
                let batch = guarded
                    .batch(Batch {
                        show: false,
                        ..steps([point(), point(), point()])
                    })
                    .await;
                if let Some(stopped) = batch.stopped {
                    assert_eq!((stopped.step, stopped.more_sent), (1, 0));
                    stopped.report.outcome
                } else {
                    assert_eq!(batch.done.len(), 3);
                    Outcome::Sent
                }
            };
            assert!(control.close().await);
            let allowed = case == "same";
            let expected = if allowed { 1 + 2 * index } else { index };
            let permits = calls.load(Ordering::SeqCst);
            println!(
                "case={case} index={index} permits={permits} pairs={} outcome={outcome:?}",
                taps(&phone)
            );
            assert_eq!(permits, if allowed { expected } else { index + 1 });
            assert_eq!(
                outcome,
                if allowed {
                    Outcome::Sent
                } else {
                    Outcome::NotSent
                }
            );
            assert_eq!(at(&phone).events, [Event::Down, Event::Up].repeat(expected));
        }
    }
}

fn sideways(phone: &mut Phone, way: Orientation) {
    let raw = tree_of(phone);
    raw.size = Some((800.0, 400.0));
    raw.orientation = Some(way);
    raw.elements[0].frame = Some([180.0, 80.0, 40.0, 40.0]);
}

#[tokio::test(start_paused = true)]
async fn landscape_taps_sliders_and_fingers_use_the_upright_digitizer() {
    use Orientation::{LandscapeLeft, LandscapeRight};
    let a = Point::new(0.25, 0.75).unwrap();
    let b = Point::new(0.75, 0.25).unwrap();
    for (way, down, up) in [(LandscapeLeft, a, b), (LandscapeRight, b, a)] {
        for slide in [false, true] {
            let phone = if slide { with_slider() } else { phone() };
            sideways(&mut at(&phone), way);
            let control = start(&phone);
            let report = if slide {
                tree_of(&mut at(&phone)).elements[0].frame = Some([100.0, 80.0, 200.0, 40.0]);
                control.slide_read(sliding(vec![]), first).await
            } else {
                control.tap_read(reading(), first).await
            };
            assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
            assert_eq!(at(&phone).finger, down);
        }
        let phone = phone();
        sideways(&mut at(&phone), way);
        let control = start(&phone);
        let first = Point::new(0.25, 0.25).unwrap();
        let last = Point::new(0.75, 0.75).unwrap();
        let paths = vec![(first, last), (last, first)];
        let report = control
            .gesture(Gesture {
                fingers: Moves::Paths(paths),
                ..two(0.2, 0.6, 0.0)
            })
            .await;
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        let p = at(&phone);
        assert_eq!(p.fingers[0].at(), [down, up]);
        assert_eq!(p.fingers.last().unwrap().at(), [up, down]);
    }
}

#[tokio::test(start_paused = true)]
async fn opposite_landscape_readings_with_identical_frames_are_different() {
    for swipe in [false, true] {
        let phone = phone();
        sideways(&mut at(&phone), Orientation::LandscapeLeft);
        let control = start(&phone);
        let seen = control.read_tree(Read::default()).await.unwrap().screen_id;
        sideways(&mut at(&phone), Orientation::LandscapeRight);
        let report = if swipe {
            swiped(&control, &seen).await
        } else {
            control
                .tap_read(
                    TapRead {
                        seen: Some(seen),
                        ..reading()
                    },
                    first,
                )
                .await
        };
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::Landscape));
        assert_eq!(
            report.tree.unwrap().screen.orientation,
            Some(Orientation::LandscapeRight)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_picture_turning_before_the_first_or_second_point_stops_the_batch() {
    for step in 0..=1 {
        let phone = phone();
        at(&phone).readable = false;
        sideways(&mut at(&phone), Orientation::LandscapeLeft);
        let control = start(&phone);
        let seen = control.capture().await.unwrap().id;
        let turn: Then = |p| sideways(p, Orientation::LandscapeRight);
        if step == 0 {
            at(&phone).at_arm.push_back(turn);
        } else {
            at(&phone).after_touches = Some((1, turn));
        }
        let report = control
            .batch(seen_steps(Some(seen), [point(), point()]))
            .await;
        assert_eq!(stop(&report), (step, Outcome::NotSent, Reason::Landscape));
        assert_eq!(at(&phone).events.len(), 2 * step);
        assert!(at(&phone).trees_read > 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_picture_taken_during_a_turn_or_without_a_direction_cannot_guide_a_drag() {
    let phone = phone();
    let control = start(&phone);
    at(&phone).before_picture = Some(|p| sideways(p, Orientation::LandscapeLeft));
    assert!(matches!(control.capture().await, Err(Reason::ScreenMoved)));
    tree_of(&mut at(&phone)).orientation = None;
    let seen = Some(control.capture().await.unwrap().id);
    let report = control
        .swipe(Swipe {
            seen,
            hold: Duration::from_millis(150),
            ..swipe((0.25, 0.25), (0.6, 0.6), 200)
        })
        .await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::OrientationUnknown));
}

#[tokio::test(start_paused = true)]
async fn a_zone_is_checked_in_the_display_before_the_touch_is_rotated() {
    for way in [Orientation::LandscapeLeft, Orientation::LandscapeRight] {
        let phone = phone();
        sideways(&mut at(&phone), way);
        let control = start(&phone);
        control.avoiding(|_, path| {
            if path.contains(&Point::new(0.25, 0.25).unwrap()) {
                return Err(Reason::OffLimits);
            }
            Ok(())
        });
        let report = control.tap_read(reading(), first).await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::OffLimits));
    }
}

#[tokio::test(start_paused = true)]
async fn a_turn_after_the_picture_stops_keys_before_the_first_letter() {
    let (phone, control, seen) = on_a_page(message(""), Layout::English).await;
    at(&phone)
        .at_arm
        .push_back(|p| sideways(p, Orientation::LandscapeRight));
    let report = control.type_text(vouched("z", Layout::English, seen)).await;
    assert_eq!(report.outcome, Outcome::NotSent, "{:?}", report.reason);
    assert_eq!(report.reason, Some(Reason::Landscape));
    assert!(key_downs(&phone).is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_second_down_observes_changes_during_the_direction_reply() {
    let phone = changing(150);
    at(&phone).front_delay = Duration::from_millis(20);
    at(&phone).orientation_delay = Duration::from_millis(100);
    let report = start(&phone).tap(twice()).await;
    assert_eq!(downs(&phone), 1);
    assert_eq!(report.reason, Some(Reason::SecondTapUnsafe));
}

#[tokio::test(start_paused = true)]
async fn a_drag_checks_the_app_after_the_last_direction_reply() {
    let phone = phone();
    let control = start(&phone);
    control.front().await.unwrap();
    at(&phone).during_orientation =
        Some(|p| p.during_orientation = Some(|p| p.front = other_app()));
    let report = control.swipe(drag(0, 300)).await;
    assert_not_sent(&report, &phone);
}
