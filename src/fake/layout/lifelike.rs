//! A cold Calculator launch at the pace of a real iPhone. The worker, the
//! listener and the direct foreground questions are the real ones over
//! [`synthetic::Phone`]. Only the picture, the text, the direction and the
//! touches are played here, because those need a phone.
//!
//! Three things differ from [`Fake`] and matter to a launch: a process list
//! takes most of a second, the last app notification comes late, and the
//! video never stops, so that no picture is ever confirmed as the last one.
use super::*;
use crate::control::{
    Break, Changes, FrontRevision, LaunchStop, LaunchWait, OpenedBy, PadKept, TapFrame,
    TapObserver,
    iphone::{
        IPhone,
        synthetic::{CALC, OTHER, Phone, SECRET},
    },
};
use std::sync::{Arc, Mutex, MutexGuard};

/// Counted from the launch reply.
#[derive(Clone, Copy, Debug)]
struct Timeline {
    launch: u32,
    list: u32,
    text: u32,
    turn: u32,
    arrival: u32,
    last_change: u32,
    /// The detector sees the launch animation in between.
    moves: u32,
    still: u32,
    /// Until then the decoder still refines single pixels. `None`: it never ends.
    exact: Option<u32>,
}

const DEVICE: Timeline = Timeline {
    launch: 150,
    list: 850,
    text: 1280,
    turn: 60,
    arrival: 300,
    last_change: 800,
    moves: 50,
    still: 1100,
    exact: Some(3400),
};

#[derive(Clone, Debug)]
struct Down {
    at: Instant,
    front: Front,
    way: Orientation,
    /// The keys were somewhere else when the screen was last read, or
    /// nothing was over them yet.
    misses: bool,
}

struct World {
    line: Timeline,
    /// What is really in front, whoever was told.
    front: Front,
    way: Orientation,
    /// The keys are somewhere else than in [`keyboard`].
    shifted: bool,
    /// Where they were for the last reading.
    read_shifted: bool,
    read_content: u16,
    /// Pixels of another screen or pad.
    content: u16,
    launched: Option<Instant>,
    replied: Option<Instant>,
    scene: watch::Sender<Scene>,
    downs: Vec<Down>,
    reads: Vec<Instant>,
    taps: u16,
    streaming: Instant,
    /// The decoder goes no further than this, while packets still come.
    decoded: Option<TapFrame>,
    script: Vec<(u32, Step)>,
}

/// What happens at some time after the launch.
type Step = Box<dyn FnOnce(&Lifelike) + Send>;

#[derive(Clone)]
struct Lifelike {
    phone: Phone,
    world: Arc<Mutex<World>>,
}

struct Playing {
    inner: IPhone,
    phone: Lifelike,
}

impl Lifelike {
    fn new(line: Timeline) -> Self {
        let phone = Phone::new(None);
        phone.delay_lists(line.list * MS);
        Self {
            phone,
            world: Arc::new(Mutex::new(World {
                line,
                front: Front::Home,
                way: Orientation::Portrait,
                shifted: false,
                read_shifted: false,
                read_content: 0,
                content: 0,
                launched: None,
                replied: None,
                scene: watch::Sender::new(Scene {
                    is_still: true,
                    ..Scene::default()
                }),
                downs: vec![],
                reads: vec![],
                taps: 0,
                streaming: Instant::now(),
                decoded: None,
                script: vec![],
            })),
        }
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    /// Happens this long after the next launch reply.
    fn then(&self, ms: u32, what: impl FnOnce(&Lifelike) + Send + 'static) {
        self.world().script.push((ms, Box::new(what)));
    }

    fn moves(&self, is_still: bool) {
        self.world().scene.send_modify(|scene| {
            let now = Some(Instant::now());
            if scene.is_still && !is_still {
                scene.changed = now;
            } else if !scene.is_still && is_still {
                scene.settled = now;
            }
            scene.is_still = is_still;
        });
    }

    fn opens(&self, line: Timeline) {
        let phone = self.clone();
        let script = std::mem::take(&mut self.world().script);
        tokio::spawn(async move {
            sleep(line.launch * MS).await;
            let replied = Instant::now();
            phone.world().replied = Some(replied);
            for (ms, what) in script {
                let phone = phone.clone();
                tokio::spawn(async move {
                    sleep_until(replied + ms * MS).await;
                    what(&phone);
                });
            }
            let mut steps: Vec<(u32, u8)> = vec![
                (line.moves, 0),
                (line.arrival, 1),
                (line.last_change, 2),
                (line.still, 3),
            ];
            steps.sort();
            for (ms, step) in steps {
                sleep_until(replied + ms * MS).await;
                match step {
                    0 => {
                        phone.moves(false);
                        phone.world().front = Front::App(CALC.into());
                        phone.phone.answer_calculator();
                    }
                    1 => phone.phone.change(3, CALC, 8),
                    2 => phone.phone.change(9, "com.apple.AccessibilityUIServer", 8),
                    _ => phone.moves(true),
                }
            }
        });
    }

    fn frame(&self) -> TapFrame {
        let world = self.world();
        if let Some(frame) = &world.decoded {
            return frame.clone();
        }
        let now = Instant::now();
        let mut picture = rusty_h265::Picture::new(40, 64, 1, 8, 8);
        let scene = *world.scene.borrow();
        let since = world.replied.map(|at| now.saturating_duration_since(at));
        let (row, pixel) = match &world.front {
            Front::App(app) if app == CALC => (48, 90),
            Front::App(_) => (30, 200),
            _ => (20, 160),
        };
        picture.planes[0].row_mut(row).fill(pixel);
        picture.planes[0].row_mut(8)[20] = world.taps * 20;
        if world.way != Orientation::Portrait {
            picture.planes[0].row_mut(25).fill(120);
        }
        if world.shifted {
            picture.planes[0].row_mut(55).fill(120);
        }
        if world.content > 0 {
            picture.planes[0].row_mut(40).fill(world.content);
        }
        let frames = now.duration_since(world.streaming).as_millis() as u64 / 50;
        if !scene.is_still {
            let at = 10 + (frames % 40) as usize;
            picture.planes[0].row_mut(at).fill(255);
        } else if let Some(since) = since
            && world.line.exact.is_none_or(|ms| since < ms * MS)
        {
            // A few levels on a few pixels, as the encoder refines them.
            picture.planes[0].row_mut(44)[(frames % 8) as usize] += 1 + (frames % 3) as u16;
        }
        TapFrame::Current {
            came: now - 13 * MS,
            generation: 1,
            picture: Arc::new(picture),
        }
    }

    /// With or without a notification, and whatever the list says from then on.
    fn switches(&self, app: &'static str, told: bool) {
        self.world().front = Front::App(app.into());
        if app == SECRET {
            self.phone.answer_private();
        } else {
            self.phone.answer_home();
        }
        if told {
            self.phone.change(5, app, 8);
        }
    }

    fn falls_behind(&self) {
        let frame = self.frame();
        self.world().decoded = Some(frame);
    }

    fn catches_up(&self) {
        self.world().decoded = None;
    }

    fn goes_home(&self) {
        {
            let mut world = self.world();
            world.front = Front::Home;
            world.taps = 0;
            world.downs.clear();
        }
        self.phone.answer_home();
        self.phone.change(1, "com.apple.springboard", 8);
    }

    fn locks(&self) {
        self.world().front = Front::Locked;
        self.phone.locked();
    }
}

impl Connect for Lifelike {
    type Device = Playing;

    async fn connect(&mut self, say: crate::control::Say<'_>) -> Result<Playing, Fault> {
        Ok(Playing {
            inner: self.phone.connect(say).await?,
            phone: self.clone(),
        })
    }
}

impl Device for Playing {
    fn ask_front(&mut self) -> Asking {
        self.inner.ask_front()
    }
    fn recent_front(&self, since: Instant) -> Option<Front> {
        self.inner.recent_front(since)
    }
    async fn ask_lock(&mut self) -> Result<bool, Fault> {
        self.inner.ask_lock().await
    }
    fn confirm_front(&mut self) -> Asking {
        self.inner.confirm_front()
    }
    async fn confirm_release(&mut self) -> Result<(), Fault> {
        self.inner.confirm_release().await
    }
    fn read(&mut self) -> Reading {
        Box::pin(async { Err(Fault::Unsupported) })
    }
    fn ask_orientation(&mut self, ready: tokio::sync::oneshot::Receiver<()>) -> Turning {
        let phone = self.phone.clone();
        Box::pin(async move {
            ready.await.ok()?;
            let turn = phone.world().line.turn;
            sleep(turn * MS).await;
            let way = phone.world().way;
            Some(way)
        })
    }
    fn read_tree(&mut self, _: bool) -> TreeReading {
        let phone = self.phone.clone();
        let text = phone.world().line.text;
        {
            let mut world = phone.world();
            world.reads.push(Instant::now());
            world.read_content = world.content;
        }
        Box::pin(async move {
            // The phone walks the screen early on and sends for a long time.
            sleep(text / 4 * MS).await;
            let tree = {
                let mut world = phone.world();
                world.read_shifted = world.shifted;
                let is_moving = !world.scene.borrow().is_still;
                let mut tree = keyboard();
                tree.orientation = Some(world.way);
                match &world.front {
                    Front::App(app) if app == CALC => {}
                    Front::App(_) => tree.app_name = Some("Other".into()),
                    _ => tree.app_name = Some("Home".into()),
                }
                if world.shifted || is_moving {
                    for element in &mut tree.elements {
                        if let Some(frame) = &mut element.frame {
                            frame[1] += 100.;
                        }
                    }
                }
                tree
            };
            sleep((text - text / 4) * MS).await;
            Ok(RawTree {
                took: text * MS,
                ..tree
            })
        })
    }
    async fn clear(&mut self) {}
    async fn finish(&mut self) {
        self.inner.finish().await;
    }
    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        Err(Fault::Unsupported)
    }
    fn apps(&mut self) -> Listing {
        Box::pin(async {
            sleep(700 * MS).await;
            Ok(vec![App {
                name: "Calculator".into(),
                bundle_id: CALC.into(),
                version: Some("private-version".into()),
            }])
        })
    }
    fn home_names(&mut self) -> Naming {
        Box::pin(async { vec![] })
    }
    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        assert_eq!(app.app, CALC);
        let line = self.phone.world().line;
        self.phone.world().launched = Some(Instant::now());
        self.phone.opens(line);
        sleep(line.launch * MS).await;
        Ok(())
    }
    async fn arm(&mut self, _: Input) -> Result<(), Fault> {
        self.inner.resume_screen_events();
        Ok(())
    }
    async fn release(&mut self) {
        self.inner.release().await;
    }
    fn changes(&mut self) -> Option<Changes> {
        Some(self.phone.world().scene.subscribe())
    }
    fn tap_frame(&self) -> TapFrame {
        self.phone.frame()
    }
    fn tap_observer(&self) -> Option<TapObserver> {
        None
    }
    fn launch_frame_start(&self) -> Option<Instant> {
        // The next picture is always on its way.
        Some(Instant::now() - 2 * MS)
    }
    fn video_span(&self) -> Option<(Instant, Instant)> {
        Some((self.phone.world().streaming, Instant::now() - 2 * MS))
    }
    fn is_flickering(&mut self) -> bool {
        false
    }
    fn fronts(&mut self) -> Option<Fronts> {
        self.inner.fronts()
    }
    fn resume_screen_events(&mut self) {
        self.inner.resume_screen_events();
    }
    fn protect_apps(&mut self, apps: &[String]) {
        self.inner.protect_apps(apps);
    }
    fn front_revision(&self) -> Option<FrontRevision> {
        self.inner.front_revision()
    }
    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        sleep(5 * MS).await;
        match touch {
            Touch::Down(_) => {
                let mut world = self.phone.world();
                let down = Down {
                    at: Instant::now(),
                    front: world.front.clone(),
                    way: world.way,
                    misses: world.shifted != world.read_shifted
                        || world.content != world.read_content,
                };
                world.downs.push(down);
            }
            Touch::Up(_) => {
                self.phone.world().taps += 1;
                let phone = self.phone.clone();
                tokio::spawn(async move {
                    sleep(50 * MS).await;
                    phone.moves(false);
                    sleep(100 * MS).await;
                    phone.moves(true);
                });
            }
            _ => {}
        }
        Ok(())
    }
    async fn key(&mut self, _: u8, _: bool) -> Result<(), Fault> {
        Err(Fault::Unsupported)
    }
    async fn keys(&mut self, _: &[u8]) -> Result<(), Fault> {
        Err(Fault::Unsupported)
    }
    async fn button(&mut self, _: Button, _: bool) -> Result<(), Fault> {
        Err(Fault::Unsupported)
    }
    async fn set_clipboard(&mut self, _: &str) -> Result<(), Fault> {
        Err(Fault::Unsupported)
    }
    fn has_emoji_keyboard(&self) -> bool {
        false
    }
    fn is_reading_stuck(&self) -> bool {
        false
    }
}

struct Ran {
    phone: Lifelike,
    took: Duration,
    report: crate::control::BatchReport,
    calls: Vec<crate::cli::calls::Call>,
    skips: crate::cli::calls::Skips,
}

impl Ran {
    fn since_launch(&self, at: Instant) -> u128 {
        let launched = self.phone.world().launched.unwrap();
        at.duration_since(launched).as_millis()
    }
    fn first(&self) -> Option<u128> {
        let down = self.phone.world().downs.first().map(|down| down.at)?;
        Some(self.since_launch(down))
    }
    fn wrong(&self) -> usize {
        let world = self.phone.world();
        let is_wrong = |d: &&Down| {
            d.front != Front::App(CALC.into()) || d.way != Orientation::Portrait || d.misses
        };
        world.downs.iter().filter(is_wrong).count()
    }
    fn downs(&self) -> usize {
        self.phone.world().downs.len()
    }
    fn tell(&self, name: &str) {
        let stopped = self.report.stopped.as_ref().map(|s| &s.report.reason);
        eprintln!(
            "{name}: taps {} first {:?} ms after launch, {stopped:?} {:?}",
            self.downs(),
            self.first(),
            self.skips
        );
        for call in self.calls.iter().take_while(|call| call.call != "touch") {
            eprintln!("  {:>5} +{:<5} {}", call.at_ms, call.ms, call.call);
        }
    }
}

fn start(phone: &Lifelike, dir: &Path) -> (Control, Calls) {
    let calls = Calls::default();
    let control = Control::start(
        Measured::new(phone.clone(), calls.clone()),
        Limits::default(),
    )
    .synchronizing("cli", || Some(vec![]))
    .with_layouts(times::LayoutFile::new(dir, "cli", 0));
    (control, calls)
}

async fn launch(phone: Lifelike, control: &Control, calls: &Calls, keep_out: &[&str]) -> Ran {
    calls.clear();
    let began = Instant::now();
    let batch = Batch {
        keep_out: keep_out.iter().map(|id| id.to_string()).collect(),
        ..open_sum()
    };
    let report = control.tap_sequence(batch).await;
    let skips = *calls.skips();
    // Whoever gets no tap is told why.
    let why = skips.launch.and_then(|launch| launch.stop);
    let is_untouched = phone.world().downs.is_empty();
    assert_eq!(why.is_some(), is_untouched, "{report:?} {skips:?}");
    Ran {
        phone,
        took: began.elapsed(),
        report,
        calls: calls.since(began),
        skips,
    }
}

/// `home` milliseconds after the iPhone told that Home came back.
async fn cold(
    line: Timeline,
    home: Option<u32>,
    keep_out: &[&str],
    script: impl FnOnce(&Lifelike),
) -> Ran {
    next(temporary().dir(), line, home, keep_out, script).await
}

/// The same, with what earlier launches left in `dir`.
async fn next(
    dir: &Path,
    line: Timeline,
    home: Option<u32>,
    keep_out: &[&str],
    script: impl FnOnce(&Lifelike),
) -> Ran {
    let phone = Lifelike::new(line);
    script(&phone);
    let (control, calls) = start(&phone, dir);
    if let Some(ms) = home {
        control.front().await.unwrap();
        phone.phone.change(4, OTHER, 4);
        phone.phone.change(1, "com.apple.springboard", 8);
        sleep(ms * MS).await;
    }
    launch(phone, &control, &calls, keep_out).await
}

/// On the code before this module the same phone got no tap at all: the
/// reading began after 3.5 seconds and permission came after the 5 seconds
/// that a launch had.
#[tokio::test(start_paused = true)]
async fn a_cold_launch_taps_at_the_pace_of_a_phone() {
    for home in [None, Some(900)] {
        for (name, exact) in [("late", Some(3400)), ("never", None), ("early", Some(1300))] {
            let ran = cold(Timeline { exact, ..DEVICE }, home, &[], |_| ()).await;
            ran.tell(&format!("{name} {home:?}"));
            assert_eq!((ran.downs(), ran.wrong()), (10, 0), "{name}");
            assert!(ran.report.stopped.is_none());
            assert!(ran.first().unwrap() < 4600, "{name}");
            let trace = ran.skips.launch.unwrap();
            assert!(trace.text_ms.unwrap() < 1300, "{name}");
            // Only a picture that no longer changes finds the pad again.
            let kept = match exact {
                Some(_) => PadKept::Yes,
                None => PadKept::Redrawn,
            };
            assert_eq!(trace.pad, Some(kept), "{name}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_launch_that_takes_longer_than_its_window_still_taps() {
    for still in [3000, 4200, 4800] {
        let line = Timeline { still, ..DEVICE };
        let ran = cold(line, None, &[], |_| ()).await;
        ran.tell(&format!("still after {still}"));
        assert_eq!((ran.downs(), ran.wrong()), (10, 0), "{still}");
        // Everything that counts is newer than that.
        let trace = ran.skips.launch.unwrap();
        assert!(trace.text_ms.unwrap() >= still + 150);
        assert!(trace.checked_ms.unwrap() > 5000);
    }
}

#[tokio::test(start_paused = true)]
async fn an_app_to_keep_out_costs_one_answer_before_the_reading() {
    let ran = cold(DEVICE, None, &[SECRET], |_| ()).await;
    ran.tell("keep out");
    assert_eq!((ran.downs(), ran.wrong()), (10, 0));
    let trace = ran.skips.launch.unwrap();
    assert_eq!(trace.opened_by, Some(OpenedBy::Answer));
    assert!(trace.text_ms >= trace.opened_ms);
    assert!(ran.first().unwrap() < 5100);
}

/// Whatever happens before the first finger goes down has to leave the phone
/// alone, or be read anew. Once with a reading and once with a saved pad.
async fn sweep(name: &str, may_tap: bool, what: fn(&Lifelike)) {
    let store = temporary();
    for is_saved in [false, true] {
        let exact = Some(if is_saved { 0 } else { 3400 });
        let line = Timeline { exact, ..DEVICE };
        // An undisturbed one tells when that is, and saves the pad.
        let plain = next(store.dir(), line, None, &[SECRET], |_| ()).await;
        assert_eq!(plain.downs(), 10);
        assert_eq!(plain.phone.world().reads.len(), usize::from(!is_saved));
        let saved = store.dir().join("fixed-layout.json");
        assert!(saved.is_file());
        let down = plain.first().unwrap() as u32 - line.launch;
        let mut taps = 0;
        // It is on its way for the last 5 ms, and nothing can call it back.
        let late = [60, 30, 10, 6].map(|before| down - before);
        for ms in (400..down - 5).step_by(130).chain(late) {
            let other = temporary();
            if is_saved {
                // With its permissions. One that others may read is not used.
                fs::copy(&saved, other.dir().join("fixed-layout.json")).unwrap();
            }
            let script = |phone: &Lifelike| phone.then(ms, what);
            let ran = next(other.dir(), line, None, &[SECRET], script).await;
            let why = ran.report.stopped.as_ref().map(|s| &s.report.reason);
            assert_eq!(ran.wrong(), 0, "{name} at {ms} of {down}: {why:?}");
            taps += usize::from(ran.downs() > 0);
            if is_saved && ms >= down - 60 {
                // The points were there by then, and not from a reading.
                let trace = ran.skips.launch.unwrap();
                assert_eq!(trace.pad, Some(PadKept::Reused), "{name} at {ms}");
                assert_eq!(ran.phone.world().reads.len(), 0, "{name} at {ms}");
            }
        }
        eprintln!("{name}, saved {is_saved}: {taps} launches tapped the new place");
        assert!(may_tap || taps == 0, "{name}");
    }
}

fn redraws(phone: &Lifelike) {
    phone.moves(false);
    let phone = phone.clone();
    tokio::spawn(async move {
        sleep(200 * MS).await;
        phone.moves(true);
    });
}

#[tokio::test(start_paused = true)]
async fn another_app_gets_no_tap_whenever_it_comes() {
    sweep("told", false, |phone| phone.switches(OTHER, true)).await;
    sweep("silent", false, |phone| phone.switches(OTHER, false)).await;
}

#[tokio::test(start_paused = true)]
async fn a_protected_app_gets_no_tap_whenever_it_comes() {
    sweep("told", false, |phone| phone.switches(SECRET, true)).await;
    sweep("silent", false, |phone| phone.switches(SECRET, false)).await;
}

#[tokio::test(start_paused = true)]
async fn a_lock_or_a_turn_gets_no_tap_whenever_it_comes() {
    sweep("lock", false, Lifelike::locks).await;
    sweep("turn", false, |phone| {
        phone.world().way = Orientation::LandscapeLeft;
        redraws(phone);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn keys_that_move_are_read_again_or_not_tapped() {
    sweep("moved", true, |phone| {
        phone.world().shifted = true;
        redraws(phone);
    })
    .await;
    // What was there before the reading, nothing can tell apart.
    sweep("covered", true, |phone| {
        phone.world().content = 255;
        redraws(phone);
    })
    .await;
    sweep("covered without motion", true, |phone| {
        phone.world().content = 255
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_first_tap_goes_by_the_current_picture() {
    // A decoder that catches up in time costs nothing.
    let plain = cold(DEVICE, None, &[], |_| ()).await;
    let ran = cold(DEVICE, None, &[], |phone| {
        phone.then(1200, Lifelike::falls_behind);
        phone.then(2100, Lifelike::catches_up);
    })
    .await;
    assert_eq!((ran.downs(), ran.wrong()), (10, 0));
    assert_eq!(ran.first(), plain.first());
    let down = plain.first().unwrap() as u32 - DEVICE.launch;
    for until in [200, 400, 900, 9000] {
        // A picture counts as the current one for 150 ms.
        for ms in (1300..down - 150).step_by(90) {
            let ran = cold(DEVICE, None, &[], |phone| {
                phone.then(ms - 20, Lifelike::falls_behind);
                phone.then(ms, |phone| phone.world().content = 255);
                phone.then(ms + until, Lifelike::catches_up);
            })
            .await;
            assert_eq!(ran.wrong(), 0, "{until} at {ms} of {down}");
        }
    }
}

/// The next commands on the same phone, each in a process of its own.
async fn again(home: Option<u32>, exact: [Option<u32>; 3]) -> Vec<(u128, usize)> {
    let store = temporary();
    let mut firsts = vec![];
    for (run, exact) in exact.into_iter().enumerate() {
        let phone = Lifelike::new(Timeline { exact, ..DEVICE });
        let (control, calls) = start(&phone, store.dir());
        if let Some(ms) = home {
            control.front().await.unwrap();
            phone.phone.change(1, "com.apple.springboard", 8);
            sleep(ms * MS).await;
        }
        let ran = launch(phone, &control, &calls, &[]).await;
        ran.tell(&format!("run {run} {home:?}"));
        assert_eq!((ran.downs(), ran.wrong()), (10, 0), "{run}");
        firsts.push((ran.first().unwrap(), ran.phone.world().reads.len()));
    }
    eprintln!("{home:?} {firsts:?}");
    firsts
}

#[tokio::test(start_paused = true)]
async fn the_second_launch_needs_no_reading() {
    for home in [None, Some(900), Some(4000)] {
        let runs = again(home, [Some(3400), Some(0), Some(3400)]).await;
        let reads: Vec<_> = runs.iter().map(|(_, reads)| *reads).collect();
        // The third one is still refined when the saved pad is looked for.
        assert_eq!(reads, [1, 0, 1]);
        assert!(runs[1].0 + 1000 < runs[0].0, "{runs:?}");
    }
}

/// The same, but all of them in one process.
#[tokio::test(start_paused = true)]
async fn every_launch_looks_for_the_saved_pad() {
    for home in [900, 4000] {
        let store = temporary();
        let phone = Lifelike::new(Timeline {
            exact: Some(0),
            ..DEVICE
        });
        let (control, calls) = start(&phone, store.dir());
        let mut reads = vec![];
        for run in 0..3 {
            phone.goes_home();
            sleep(home * MS).await;
            let before = phone.world().reads.len();
            let ran = launch(phone.clone(), &control, &calls, &[]).await;
            ran.tell(&format!("run {run}"));
            assert_eq!((ran.downs(), ran.wrong()), (10, 0), "{run}");
            reads.push(phone.world().reads.len() - before);
        }
        assert_eq!(reads, [1, 0, 0], "{home}");
    }
}

/// Nobody knows what happened while a sign of life was missing. That costs
/// one more reading and every check again, and never a second row of taps.
#[tokio::test(start_paused = true)]
async fn a_launch_is_read_once_more_if_nothing_speaks_against_it() {
    let late = |phone: &Lifelike| phone.phone.delay_sign(900 * MS);
    for home in [None, Some(900)] {
        for keep_out in [&[][..], &[SECRET]] {
            for ms in [1700, 2000, 2400, 2500] {
                let ran = cold(DEVICE, home, keep_out, |phone| phone.then(ms, late)).await;
                ran.tell(&format!("late at {ms}, {home:?}"));
                assert_eq!((ran.downs(), ran.wrong()), (10, 0), "{home:?} {ms}");
                assert_eq!(ran.skips.broken_by, Some(Break::Gap), "{ms}");
                assert_eq!(ran.skips.read_again, Some(true), "{ms}");
                let world = ran.phone.world();
                assert_eq!(world.reads.len(), 2);
                // The app was asked for in between, and again after it.
                let asked = ran.calls.iter().filter(|c| c.call == "app in front");
                let launched = world.launched.unwrap();
                let second = (world.reads[1] - launched).as_millis() as u64;
                let at = ran.calls.iter().find(|c| c.call == "launch").unwrap().at_ms;
                let read = at + second;
                let asked: Vec<_> = asked.map(|c| (c.at_ms, c.at_ms + c.ms)).collect();
                assert!(
                    asked
                        .iter()
                        .any(|(from, to)| *from > at + 150 + u64::from(ms) && *to <= read)
                );
                assert!(
                    asked
                        .iter()
                        .filter(|(from, _)| *from >= read + 1280)
                        .count()
                        >= 2
                );
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_launch_is_not_read_again_after_anything_else() {
    type What = (&'static str, fn(&Lifelike));
    let all: [What; 6] = [
        ("other app", |phone| phone.switches(OTHER, true)),
        ("protected app", |phone| phone.switches(SECRET, true)),
        ("home", Lifelike::goes_home),
        ("touch", |phone| phone.phone.touched()),
        ("lock", Lifelike::locks),
        // Gone again at once, but it was there.
        ("visit", |phone| {
            phone.phone.change(5, OTHER, 8);
            phone.phone.change(3, CALC, 8);
        }),
    ];
    for (name, what) in all {
        for ms in [1500, 2000, 2400] {
            // With and without a lost beat around it.
            for is_late in [false, true] {
                let ran = cold(DEVICE, None, &[SECRET], |phone| {
                    phone.then(ms, what);
                    if is_late {
                        phone.then(ms, |phone| phone.phone.delay_sign(900 * MS));
                    }
                })
                .await;
                let trace = format!("{name} at {ms}, late {is_late}: {:?}", ran.skips);
                assert_eq!(ran.downs(), 0, "{trace}");
                assert!(ran.phone.world().reads.len() <= 1, "{trace}");
                assert_ne!(ran.skips.read_again, Some(true), "{trace}");
            }
        }
    }
}

/// Whatever comes after the second try began is a reason to stop, too.
#[tokio::test(start_paused = true)]
async fn a_second_try_is_checked_like_the_first() {
    let late = |phone: &Lifelike| phone.phone.delay_sign(900 * MS);
    let plain = cold(DEVICE, None, &[SECRET], |phone| phone.then(2000, late)).await;
    assert_eq!((plain.downs(), plain.skips.read_again), (10, Some(true)));
    let down = plain.first().unwrap() as u32 - DEVICE.launch;
    let read = {
        let world = plain.phone.world();
        (world.reads[1] - world.launched.unwrap()).as_millis() as u32
    };
    // Another beat that is lost before the second reading stops nothing, but
    // the app was asked for after it, and once more right before the tap.
    let mut taps = 0;
    for ms in (2900..read).step_by(100) {
        let ran = cold(DEVICE, None, &[SECRET], |phone| {
            phone.then(2000, late);
            phone.then(ms, late);
        })
        .await;
        assert_eq!(ran.wrong(), 0, "{ms}");
        if ran.downs() == 0 {
            // It showed during the reading, or later.
            continue;
        }
        taps += 1;
        let world = ran.phone.world();
        assert_eq!(world.reads.len(), 2, "{ms}");
        let launched = world.launched.unwrap();
        let at = ran.calls.iter().find(|c| c.call == "launch").unwrap().at_ms;
        let begun = at + (world.reads[1] - launched).as_millis() as u64;
        let over = at + u64::from(DEVICE.launch + ms + 900);
        let asked = ran.calls.iter().filter(|c| c.call == "app in front");
        let asked: Vec<_> = asked.map(|c| (c.at_ms, c.at_ms + c.ms)).collect();
        let is_new = |(from, to): &(u64, u64)| *from >= over && *to <= begun;
        assert!(asked.iter().any(is_new), "{ms} {asked:?}");
        let after = asked.iter().filter(|(from, _)| *from >= begun + 1280);
        assert!(after.count() >= 2, "{ms} {asked:?}");
    }
    assert!(taps > 0);
    type What = (&'static str, fn(&Lifelike));
    let all: [What; 7] = [
        ("other app", |phone| phone.switches(OTHER, true)),
        ("silent app", |phone| phone.switches(OTHER, false)),
        ("protected app", |phone| phone.switches(SECRET, false)),
        ("touch", |phone| phone.phone.touched()),
        ("lock", Lifelike::locks),
        ("turn", |phone| {
            phone.world().way = Orientation::LandscapeLeft;
            redraws(phone);
        }),
        ("another gap", |phone| phone.phone.delay_sign(900 * MS)),
    ];
    for (name, what) in all {
        // A beat lost before the second reading only comes before the answer
        // that it waits for. It shows when it is over.
        let (from, end) = match name {
            "another gap" => (read, down - 1200),
            _ => (3100, down - 6),
        };
        for ms in (from..end).step_by(170).chain([end]) {
            let ran = cold(DEVICE, None, &[SECRET], |phone| {
                phone.then(2000, late);
                phone.then(ms, what);
            })
            .await;
            let trace = format!("{name} at {ms} of {down}: {:?}", ran.skips);
            assert_eq!(ran.wrong(), 0, "{trace}");
            assert_eq!(ran.downs(), 0, "{trace}");
            // A silent change costs the usual comparison with one more.
            assert!(ran.phone.world().reads.len() <= 3, "{trace}");
        }
    }
}

/// Where the time of a launch went, and why something from it did not count.
#[tokio::test(start_paused = true)]
async fn a_launch_tells_what_it_waited_for() {
    let store = temporary();
    let line = Timeline {
        exact: Some(0),
        ..DEVICE
    };
    for run in 0..3 {
        // The last one has another picture than the saved pad.
        let phone = Lifelike::new(line);
        phone.world().content = if run == 2 { 255 } else { 0 };
        let (control, calls) = start(&phone, store.dir());
        let ran = launch(phone, &control, &calls, &[]).await;
        ran.tell(&format!("run {run}"));
        assert_eq!(ran.downs(), 10, "{run}");
        let trace = ran.skips.launch.unwrap();
        let begun = ran.calls.iter().find(|c| c.call == "launch").unwrap().at_ms;
        let before = u64::from(trace.before_ms.unwrap());
        assert!(before > 0 && before <= begun, "{before} of {begun}");
        // The detector needs a moment to be sure that nothing moves.
        let (stopped, still) = (trace.stopped_ms.unwrap(), trace.still_ms.unwrap());
        assert!(stopped + 150 <= still, "{stopped} {still}");
        assert_eq!((trace.dropped, trace.redraws), (Some(0), Some(0)));
        assert!(trace.app_asked.unwrap() >= 2);
        assert_eq!(trace.pad_match, [None, Some(true), Some(false)][run]);
    }
    // An answer that news came after is of no use, and neither is a slow one.
    let ran = cold(DEVICE, None, &[], |phone| {
        phone.then(2000, |phone| phone.phone.change(3, CALC, 8));
    })
    .await;
    let trace = ran.skips.launch.unwrap();
    let unused = trace.app_unused.unwrap();
    assert!(unused.all >= 1 && unused.news >= 1, "{unused:?}");
    let sum = unused.news + unused.layout + unused.listener + unused.home;
    let rest = unused.slow + unused.failed + unused.early + unused.old;
    assert_eq!(unused.all, sum + rest);
    assert!(trace.app_asked.unwrap() > unused.all);
    // What stopped it is told in every stage before the first tap.
    for (ms, what, why) in [
        (
            2000,
            (|phone| phone.phone.touched()) as fn(&Lifelike),
            Break::Touch,
        ),
        (3700, |phone| phone.phone.touched(), Break::Touch),
        (3000, |phone| phone.phone.delay_sign(900 * MS), Break::Gap),
    ] {
        let ran = cold(DEVICE, None, &[], |phone| phone.then(ms, what)).await;
        let skips = ran.skips;
        assert_eq!(ran.downs(), 0, "{ms} {skips:?}");
        assert_eq!(skips.broken_by, Some(why), "{ms} {skips:?}");
        assert!(skips.broken_ms.is_some(), "{ms} {skips:?}");
        assert_eq!(skips.broken_how, None, "{ms} {skips:?}");
        assert!(skips.broken_then.is_some(), "{ms} {skips:?}");
        assert_eq!(skips.read_again, Some(false), "{ms} {skips:?}");
        assert!(skips.launch.is_some(), "{ms} {skips:?}");
    }
}

/// Everything before the first tap shares one limit. Nothing that is waited
/// for, asked or read again extends it.
#[tokio::test(start_paused = true)]
async fn a_launch_gives_up_ten_seconds_after_the_reply() {
    type What = fn(&Lifelike);
    let moves: What = |phone| {
        let phone = phone.clone();
        tokio::spawn(async move {
            loop {
                phone.moves(false);
                sleep(60 * MS).await;
                phone.moves(true);
                sleep(60 * MS).await;
            }
        });
    };
    let falls_behind: What = Lifelike::falls_behind;
    let late: What = |phone| phone.phone.delay_sign(900 * MS);
    let slow = Timeline {
        text: 20_000,
        ..DEVICE
    };
    let long = Timeline {
        text: 4200,
        ..DEVICE
    };
    for (name, line, what, wait, reads) in [
        ("still", DEVICE, (900, moves), LaunchWait::Still, 0),
        ("reading", slow, (900, late), LaunchWait::Reading, 1),
        // The second reading begins anew, but the time does not.
        ("again", long, (4000, late), LaunchWait::Reading, 2),
    ] {
        let ran = cold(line, None, &[], |phone| phone.then(what.0, what.1)).await;
        ran.tell(name);
        let world = ran.phone.world();
        assert_eq!((world.downs.len(), world.reads.len()), (0, reads), "{name}");
        let launch = ran.skips.launch.unwrap();
        assert_eq!(launch.stop, Some(LaunchStop::TimeLimit), "{name}");
        assert_eq!(launch.waited_for, Some(wait), "{name}");
        let over = Instant::now() - world.replied.unwrap();
        assert!(
            (10_000 * MS..10_400 * MS).contains(&over),
            "{name} {over:?}"
        );
    }
    // A picture that never comes ends it long before that.
    let ran = cold(DEVICE, None, &[], |phone| phone.then(2000, falls_behind)).await;
    let launch = ran.skips.launch.unwrap();
    assert_eq!((ran.downs(), launch.stop), (0, Some(LaunchStop::NoPicture)));
    assert!(ran.took < 8000 * MS, "{:?}", ran.took);
}
