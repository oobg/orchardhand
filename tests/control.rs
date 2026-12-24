//! Runs the control rules against a fake phone. Time is paused, so waits cost nothing.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use orchardhand::{
    control::{
        App, Asking, Basis, Change, Connect, Control, Device, Direction, Expect, Fault, Field,
        Front, HiddenApp, Input, Launch, Limits, Link, Look, Method, Outcome, Press, Reading,
        Reason, Report, Say, Scroll, ShotId, Tap, Target, Touch, Type,
        keys::{Layout, Verdict},
        screen::{Element, Frame, Kind, RawScreen, Selector},
    },
    phone::Point,
};
use tokio::time::{Instant, sleep};

const APP: &str = "com.example.notes";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n....IEND\xAE\x42\x60\x82";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    Down,
    Move,
    Up,
    Key(u8, bool),
    Paste,
}

#[derive(Clone, Copy, PartialEq)]
enum Break {
    Lose,
    Hang,
    Refuse,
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
    /// Front becomes this once a finger lifts.
    front_after_touch: Option<Front>,

    elements: Vec<Element>,
    readable: bool,
    covered: Option<bool>,
    read_delay: Duration,
    /// Rows move up by this much with each swipe.
    swipe_moves: f64,
    restless: bool,
    /// The focused field holds this once a key other than a modifier is let go.
    field_after_keys: Option<String>,

    events: Vec<Event>,
    /// When each event came.
    times: Vec<Instant>,
    armed: bool,
    times_armed: usize,
    /// What to do instead of taking the event with this number.
    broken: Option<(usize, Break)>,
    /// Touches and keys get no answer at all.
    deaf: bool,
    /// The next question about the app in front loses the connection.
    front_lost: bool,
    image: Vec<u8>,
    captures: usize,
    apps: Vec<App>,
    launched: Vec<String>,
    launch_works: bool,
}

type Shared = Arc<Mutex<Phone>>;

struct Fake(Shared);
struct Line(Shared);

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
        if p.refuse_all || p.refusals.pop_front().unwrap_or(false) {
            return Err(Fault::Failed("refused".into()));
        }
        Ok(Line(self.0.clone()))
    }
}

impl Line {
    async fn take(&self, event: Event) -> Result<(), Fault> {
        let action = {
            let mut p = self.0.lock().unwrap();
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
        }
    }
}

impl Phone {
    fn apply(&mut self, event: Event) {
        self.events.push(event);
        self.times.push(Instant::now());
        match event {
            Event::Up => {
                if self.events.iter().rev().nth(1) == Some(&Event::Move) {
                    for e in &mut self.elements {
                        e.frame.y -= self.swipe_moves;
                        e.visible = (0.0..1.0).contains(&e.frame.y);
                    }
                }
                if let Some(front) = self.front_after_touch.take() {
                    self.front = front;
                }
            }
            Event::Key(usage, false) if usage < 0xE0 => {
                if let Some(text) = &self.field_after_keys
                    && let Some(field) = self.elements.iter_mut().find(|e| e.focused)
                {
                    field.value = Some(text.clone());
                }
            }
            _ => {}
        }
    }
}

impl Device for Line {
    fn ask_front(&mut self) -> Asking {
        let (front, delay) = {
            let mut p = self.0.lock().unwrap();
            if std::mem::take(&mut p.front_lost) {
                return Box::pin(async { Err(Fault::Lost("cut".into())) });
            }
            (p.front.clone(), p.front_delay)
        };
        Box::pin(async move {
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
            // A phone hides its keyboard while a computer sends the keys.
            let armed = p.armed;
            if !p.readable {
                return Err(Fault::Unsupported);
            }
            if p.restless
                && let Some(e) = p.elements.first_mut()
            {
                e.value = Some(format!("{:?}", Instant::now()));
            }
            Ok(RawScreen {
                size: (400.0, 800.0),
                elements: p
                    .elements
                    .iter()
                    .filter(|e| !(armed && e.kind == Kind::Key))
                    .cloned()
                    .collect(),
                covered: p.covered,
            })
        })
    }

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        let mut p = self.0.lock().unwrap();
        p.captures += 1;
        Ok(p.image.clone())
    }

    async fn apps(&mut self) -> Result<Vec<App>, Fault> {
        Ok(self.0.lock().unwrap().apps.clone())
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        let mut p = self.0.lock().unwrap();
        p.launched.push(app.app.clone());
        if p.launch_works {
            p.front = Front::App(app.app.clone());
        }
        Ok(())
    }

    async fn arm(&mut self, _: Input) -> Result<(), Fault> {
        let mut p = self.0.lock().unwrap();
        p.armed = true;
        p.times_armed += 1;
        Ok(())
    }

    async fn release(&mut self) {
        self.0.lock().unwrap().armed = false;
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        self.take(match touch {
            Touch::Down(_) => Event::Down,
            Touch::Move(_) => Event::Move,
            Touch::Up(_) => Event::Up,
        })
        .await
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        self.take(Event::Key(usage, down)).await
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
        front_after_touch: None,
        elements: vec![
            element(Kind::Button, "확인", 0.2),
            element(Kind::Button, "열기", 0.4),
            element(Kind::Button, "열기", 0.6),
        ],
        readable: true,
        covered: Some(false),
        read_delay: Duration::from_millis(100),
        swipe_moves: 0.0,
        restless: false,
        field_after_keys: None,
        events: Vec::new(),
        times: Vec::new(),
        armed: false,
        times_armed: 0,
        broken: None,
        deaf: false,
        front_lost: false,
        image: PNG.to_vec(),
        captures: 0,
        apps: Vec::new(),
        launched: Vec::new(),
        launch_works: true,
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
        settle: true,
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
        while at(&watcher).events.is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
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
        settle: false,
        ..middle()
    };
    assert_not_sent(&control.tap(quick(old)).await, &phone);
    // A keypad takes several taps on one capture.
    for _ in 0..2 {
        assert_eq!(control.tap(quick(new)).await.outcome, Outcome::Sent);
    }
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

/// A phone that never says which app is in front, for an owner who allows that.
fn hidden(phone: &Shared) -> Control {
    at(phone).front = Front::Hidden;
    at(phone).readable = false;
    let trust = HiddenApp::TrustCapture;
    Control::start_with(Fake(phone.clone()), Limits::default(), trust, &|_| {})
}

#[tokio::test(start_paused = true)]
async fn a_hidden_app_gets_no_input_unless_the_owner_allowed_it() {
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
async fn allowing_hidden_apps_says_what_that_means() {
    let said = Mutex::new(Vec::new());
    let say = |m: &str| said.lock().unwrap().push(m.to_owned());
    for choice in [HiddenApp::Refuse, HiddenApp::TrustCapture] {
        Control::start_with(Fake(phone()), Limits::default(), choice, &say);
    }
    assert_eq!(*said.lock().unwrap(), [HiddenApp::WARNING]);
}

#[tokio::test(start_paused = true)]
async fn a_hidden_app_needs_a_new_capture_for_every_input() {
    for input in 0..3 {
        let phone = phone();
        let control = hidden(&phone);
        let seen = Some(control.capture().await.unwrap().id);
        let send = async |seen| {
            let text = Type {
                seen,
                field: Field::Vouched(Layout::Korean),
                ..typing("가")
            };
            match input {
                0 => control.tap(Tap { seen, ..middle() }).await,
                1 => {
                    control
                        .scroll(Scroll {
                            seen,
                            ..scroll_to(None)
                        })
                        .await
                }
                _ => control.type_text(text).await,
            }
        };
        let report = send(seen).await;
        assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
        assert_eq!(report.front, Some(Front::Hidden));
        assert_eq!(report.front_changed, None);
        assert_eq!(report.basis, Some(Basis::Capture));
        if input < 2 {
            assert_eq!(report.reason, Some(Reason::AppNotChecked));
        }
        let sent = at(&phone).events.len();
        assert_eq!(send(seen).await.outcome, Outcome::NotSent);
        assert_eq!(at(&phone).events.len(), sent);
        // The capture that came with the result is a new one.
        let next = report.capture.map(|shot| shot.id);
        assert_eq!(send(next).await.outcome, Outcome::Sent);
    }
}

#[tokio::test(start_paused = true)]
async fn a_capture_of_a_hidden_app_is_used_up_without_a_newer_one() {
    let phone = phone();
    let control = hidden(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let quick = Tap {
        seen,
        settle: false,
        ..middle()
    };
    assert_eq!(control.tap(quick.clone()).await.outcome, Outcome::Sent);
    let again = control.tap(quick).await;
    assert_eq!(again.outcome, Outcome::NotSent);
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
}

#[tokio::test(start_paused = true)]
async fn a_capture_of_a_hidden_app_expires_soon() {
    let phone = phone();
    let control = hidden(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    sleep(Duration::from_secs(31)).await;
    let report = control.tap(Tap { seen, ..middle() }).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::NeedsNewCapture));
}

#[tokio::test(start_paused = true)]
async fn readable_elements_do_not_replace_the_capture_of_a_hidden_app() {
    let phone = phone();
    let control = hidden(&phone);
    at(&phone).readable = true;
    let report = control.tap(middle()).await;
    assert_not_sent(&report, &phone);
    assert_eq!(report.reason, Some(Reason::NeedsNewCapture));

    // Looking for something far away takes one swipe per capture.
    let seen = Some(control.capture().await.unwrap().id);
    let far = Scroll {
        seen,
        ..scroll_to(Some("없음"))
    };
    let report = control.scroll(far).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
    assert_eq!(swipes(&phone), 1);
}

#[tokio::test(start_paused = true)]
async fn a_long_text_for_a_hidden_app_needs_one_capture() {
    let phone = phone();
    let control = hidden(&phone);
    let seen = Some(control.capture().await.unwrap().id);
    let text = Type {
        seen,
        field: Field::Vouched(Layout::Korean),
        ..typing(&"가 a ".repeat(8))
    };
    let report = control.type_text(text).await;
    assert_eq!(report.outcome, Outcome::Sent, "{:?}", report.reason);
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
    at(&phone).front = Front::Locked;
    let seen = report.capture.map(|shot| shot.id);
    assert_not_sent(&control.tap(Tap { seen, ..middle() }).await, &phone);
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
        sleep(Duration::from_secs(4)).await;
        assert!(at(&phone).armed, "released between two inputs");
    }
    sleep(Duration::from_secs(2)).await;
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
        settle: false,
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
    while at(&phone).connected_at.len() < 2 {
        sleep(Duration::from_secs(1)).await;
    }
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
        settle: false,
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
    assert!(!at(&phone).armed, "the keyboard is still plugged in");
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

#[tokio::test(start_paused = true)]
async fn return_is_held_back_unless_the_field_confirms_the_text() {
    for (after, verdict) in [
        (Some("1 더하기2는?"), Verdict::MissingSpaces(vec![5])),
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
        while at(&watcher).events.len() < 10 {
            sleep(Duration::from_millis(5)).await;
        }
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
async fn the_choice_for_hidden_apps_changes_without_a_new_connection() {
    let phone = phone();
    at(&phone).front = Front::Hidden;
    at(&phone).readable = false;
    let control = start(&phone);
    let said = Mutex::new(Vec::new());
    let say = |m: &str| said.lock().unwrap().push(m.to_owned());
    let tap = async || {
        let seen = Some(control.capture().await.unwrap().id);
        control.tap(Tap { seen, ..middle() }).await
    };
    assert_eq!(tap().await.reason, Some(Reason::AppHidden));
    control.set_hidden(HiddenApp::TrustCapture, &say);
    assert_eq!(tap().await.outcome, Outcome::Sent);

    // Taking it back also ends a text that is being typed.
    let seen = Some(control.capture().await.unwrap().id);
    let text = Type {
        seen,
        field: Field::Vouched(Layout::Korean),
        ..typing(&"가나다".repeat(20))
    };
    let typing = tokio::spawn({
        let control = control.clone();
        async move { control.type_text(text).await }
    });
    sleep(Duration::from_secs(2)).await;
    control.set_hidden(HiddenApp::Refuse, &say);
    let report = typing.await.unwrap();
    assert_eq!(
        (report.outcome, report.reason),
        (Outcome::Unknown, Some(Reason::AppHidden))
    );
    assert_eq!(tap().await.reason, Some(Reason::AppHidden));
    assert_eq!(*said.lock().unwrap(), [HiddenApp::WARNING]);
    assert_eq!(at(&phone).connected_at.len(), 1);
}
