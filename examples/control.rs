//! Try the control module on a real iPhone, one command per line.
//!
//! ```sh
//! OHAND_HOST=<Tailscale address> OHAND_PAIRING_FILE=<file> cargo run --example control
//! ```
//!
//! `probe`, `tree`, `tappable` and `capture` only read. Everything else touches the iPhone.

use std::{io::BufRead, net::IpAddr, time::Duration};

use orchardhand::{
    control::{
        Batch, Button, Connect, Control, Direction, Expect, Field, Go, Key, KeyPress, Launch,
        Limits, Method, Press, Reason, Scroll, Shot, ShotId, Step, Swipe, Tap, TapRead, Target,
        Type, Wait,
        iphone::Tailscale,
        keys::Layout,
        tree::{Element, Kind, Read, Tree},
    },
    phone::Point,
};
use tokio::{sync::mpsc, time::Instant};

const HELP: &str = "\
probe                        list process fields and what is in front
system NAME...               name the screens iOS always reports as in front
pace HOLD GAP SPACE SWITCH SWITCH-TO-SPACE
                             milliseconds for typing from the next `connect` on
connect                      open the connection that the rest uses
link | front | apps          show the connection, the app in front, the apps
tree [quick|json]            print the elements on screen; `quick` does not wait for
                             identifiers
tappable                     read the screen twice and count what `pick` would refuse,
                             without tapping and without printing any text of it
pick APP|home NAME           read the screen and tap the one element with this name
capture FILE                 save the screen as a PNG; look at it before the next input,
                             which counts as saying that nothing covers the app
                             and is good for one command
open APP                     bring an app to the front
tap APP|home X Y [sent|seen] tap a point, in fractions of the screen; with the last
                             word, come back once it went out or the screen changed
taps APP|home X,Y... [show]  tap points in one batch and tell if the screen changed;
                             with the last word, also capture it at the end
twice APP|home X Y           tap a point twice
hand-over                    let go of the iPhone, as when its owner takes it
go home|back|recents         leave the app in front, whichever it is
scroll APP|home up|down      scroll one step
swipe APP|home X,Y X,Y MS    drag a finger from one point to the other
key APP|home NAME            return, backspace, tab, up, down, left, right, volume-up,
                             volume-down, home or lock
type APP korean|english TEXT type into the focused field, never a password
wait SECONDS";

fn main() {
    // Without optimization, the default of 2 MB is too small to connect.
    tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
        .expect("cannot start")
        .block_on(commands());
}

async fn commands() {
    let (Ok(host), Ok(pairing)) = (
        std::env::var("OHAND_HOST"),
        std::env::var("OHAND_PAIRING_FILE"),
    ) else {
        eprintln!("Set OHAND_HOST and OHAND_PAIRING_FILE.\n\n{HELP}");
        return;
    };
    let Ok(host) = host.parse::<IpAddr>() else {
        eprintln!("OHAND_HOST is not an IP address");
        return;
    };
    let (tx, mut lines) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut system = Vec::new();
    let mut limits = Limits::default();
    let mut control: Option<Control> = None;
    let mut seen = None;
    while let Some(line) = lines.recv().await {
        let began = Instant::now();
        let words: Vec<&str> = line.split_whitespace().collect();
        let phone = || Tailscale::new(host, pairing.clone().into()).system_screens(system.clone());
        match (words.as_slice(), &control) {
            ([], _) => continue,
            (["probe"], _) => match phone().connect(&|message| println!("{message}")).await {
                Ok(mut p) => println!("{:?}", p.describe_processes().await),
                Err(e) => println!("{e}"),
            },
            (["system", names @ ..], _) => {
                system = names.iter().map(ToString::to_string).collect();
            }
            (["pace", times @ ..], _) => {
                let times = times.iter().map(|t| t.parse().map(Duration::from_millis));
                let times: Result<Vec<_>, _> = times.collect();
                let Ok([hold, gap, space, switch, switch_to_space]) = times.as_deref() else {
                    println!("{HELP}");
                    continue;
                };
                limits = Limits {
                    key_hold: *hold,
                    key_gap: *gap,
                    space_gap: *space,
                    switch_gap: *switch,
                    switch_to_space: *switch_to_space,
                    ..Limits::default()
                };
            }
            (["connect"], _) => {
                if let Some(old) = control.take() {
                    old.close().await;
                }
                control = Some(Control::start(phone(), limits.clone()));
                if let Some(mut events) = control.as_ref().map(Control::events) {
                    tokio::spawn(async move {
                        while let Some(event) = events.next().await {
                            if let Ok(line) = serde_json::to_string(&event) {
                                println!("{line}");
                            }
                        }
                    });
                }
            }
            (["wait", seconds], _) => {
                let seconds = seconds.parse().unwrap_or(1);
                tokio::time::sleep(Duration::from_secs(seconds)).await;
            }
            (words, Some(control)) => run(control, words, &line, &mut seen).await,
            _ => println!("{HELP}"),
        }
        println!("  {:.1}s", began.elapsed().as_secs_f64());
    }
}

fn expect(app: &str) -> Option<Expect> {
    Some(if app == "home" {
        Expect::Home
    } else {
        Expect::App(app.into())
    })
}

/// Where the last capture went, so that newer ones replace it, and its name.
type Seen = Option<(String, ShotId)>;

fn save(shot: Shot, file: String, seen: &mut Seen) {
    let saved = std::fs::write(&file, &shot.png);
    println!("{shot:?} to {file}: {saved:?}");
    *seen = saved.is_ok().then_some((file, shot.id));
}

async fn run(control: &Control, words: &[&str], line: &str, last: &mut Seen) {
    let seen = last.as_ref().map(|(_, id)| *id);
    let report = match *words {
        ["link"] => return println!("{:?}", control.link()),
        ["front"] => return println!("{:?}", control.front().await),
        ["hand-over"] => {
            let handed = control.hand_over("taken_over").await;
            control.hand_back();
            return println!("{handed:?}");
        }
        ["apps"] => return println!("{:?}", control.apps().await),
        ["tree", ref how @ ..] => {
            let read = Read {
                quick: how == ["quick"],
                ..Read::default()
            };
            return match control.read_tree(read).await {
                Ok(tree) if how == ["json"] => println!("{}", tree.json()),
                Ok(tree) => println!("{}read in {} ms", tree.short(), tree.took_ms),
                Err(why) => println!("{why}"),
            };
        }
        ["tappable"] => {
            let read = Read {
                quick: true,
                ..Read::default()
            };
            let first = control.read_tree(read.clone()).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            return match (first, control.read_tree(read).await) {
                (Ok(first), Ok(second)) => print!("{}", tappable(&first, &second)),
                (first, second) => println!("{:?} {:?}", first.err(), second.err()),
            };
        }
        ["pick", app, name] => {
            let tap = TapRead {
                how: Read::default(),
                seen: None,
                expect: expect(app),
                press: Press::Once,
                wait: Wait::Seen,
            };
            let name = name.to_owned();
            let pick = move |tree: &Tree| {
                let mut same = tree.elements.iter();
                let mut same = same.by_ref().filter(|e| e.name.as_ref() == Some(&name));
                match (same.next(), same.next()) {
                    (Some(one), None) => Ok(one.id.clone()),
                    (None, _) => Err("nothing has that name".into()),
                    _ => Err("several have that name".into()),
                }
            };
            control.tap_read(tap, pick).await
        }
        ["capture", file] => {
            return match control.capture().await {
                Ok(shot) => save(shot, file.into(), last),
                Err(e) => println!("{e}"),
            };
        }
        ["open", app] => {
            let app = Launch {
                app: app.into(),
                ..Launch::default()
            };
            control.open(app).await
        }
        ["tap", app, x, y, ref wait @ ..] => {
            let wait = match wait {
                [] => Wait::Settled,
                ["sent"] => Wait::Sent,
                ["seen"] => Wait::Seen,
                _ => return println!("{HELP}"),
            };
            let point = match (x.parse(), y.parse()) {
                (Ok(x), Ok(y)) => Point::new(x, y),
                _ => return println!("{HELP}"),
            };
            let Ok(point) = point else {
                return println!("the point is off screen");
            };
            let tap = Tap {
                expect: expect(app),
                seen,
                target: Target::Point(point),
                press: Press::Once,
                wait,
            };
            control.tap(tap).await
        }
        ["taps", app, ref points @ ..] => {
            let (points, show) = match points {
                [points @ .., "show"] => (points, true),
                points => (points, false),
            };
            let point = |p: &str| {
                let (x, y) = p.split_once(',')?;
                Point::new(x.parse().ok()?, y.parse().ok()?).ok()
            };
            let Some(points) = points.iter().map(|p| point(p)).collect::<Option<Vec<_>>>() else {
                return println!("{HELP}");
            };
            let tap = |point| Step::Tap {
                target: Target::Point(point),
                press: Press::Once,
            };
            let batch = Batch {
                expect: expect(app),
                seen,
                show,
                steps: points.into_iter().map(tap).collect(),
                ..Batch::default()
            };
            let report = control.batch(batch).await;
            println!(
                "{} done, screen: {:?}, in front: {:?}",
                report.done.len(),
                report.change,
                report.front
            );
            if let Some(stopped) = report.stopped {
                let (outcome, reason) = (stopped.report.outcome, stopped.report.reason);
                println!("stopped at step {}: {outcome:?}, {reason:?}", stopped.step);
            }
            if let (Some(shot), Some((file, _))) = (report.capture, last.clone()) {
                save(shot, file, last);
            }
            return;
        }
        ["swipe", app, from, to, ms] => {
            let point = |p: &str| {
                let (x, y) = p.split_once(',')?;
                Point::new(x.parse().ok()?, y.parse().ok()?).ok()
            };
            let (Some(from), Some(to), Ok(ms)) = (point(from), point(to), ms.parse()) else {
                return println!("{HELP}");
            };
            let swipe = Swipe {
                expect: expect(app),
                seen,
                from,
                to,
                hold: Duration::ZERO,
                time: Duration::from_millis(ms),
            };
            control.swipe(swipe).await
        }
        ["key", app, name] => {
            let key = match name {
                "return" => Key::Return,
                "backspace" => Key::Backspace,
                "tab" => Key::Tab,
                "up" => Key::Up,
                "down" => Key::Down,
                "left" => Key::Left,
                "right" => Key::Right,
                "volume-up" => Key::Button(Button::VolumeUp),
                "volume-down" => Key::Button(Button::VolumeDown),
                "home" => Key::Button(Button::Home),
                "lock" => Key::Button(Button::Lock),
                _ => return println!("{HELP}"),
            };
            let press = KeyPress {
                key,
                expect: expect(app),
                seen,
            };
            control.press_key(press).await
        }
        ["twice", app, x, y] => {
            let point = x.parse().ok().zip(y.parse().ok());
            let Some(Ok(point)) = point.map(|(x, y)| Point::new(x, y)) else {
                return println!("{HELP}");
            };
            let tap = Tap {
                expect: expect(app),
                seen,
                target: Target::Point(point),
                press: Press::Twice,
                wait: Wait::Checked,
            };
            control.tap(tap).await
        }
        ["go", to @ ("home" | "back" | "recents")] => {
            let go = match to {
                "home" => Go::Home,
                "back" => Go::Back,
                _ => Go::Recents,
            };
            control.go(go, Vec::new()).await
        }
        ["scroll", app, way @ ("up" | "down")] => {
            let direction = if way == "up" {
                Direction::Up
            } else {
                Direction::Down
            };
            let scroll = Scroll {
                expect: expect(app),
                seen,
                direction,
                until: None,
                max_steps: 1,
            };
            control.scroll(scroll).await
        }
        ["type", app, layout @ ("korean" | "english"), _, ..] => {
            let layout = if layout == "korean" {
                Layout::Korean
            } else {
                Layout::English
            };
            // Everything after the third word, with its spaces.
            let text = line.trim_start().splitn(4, ' ').nth(3).unwrap_or_default();
            let text = Type {
                expect: expect(app),
                seen,
                text: text.into(),
                field: Field::Vouched(layout),
                method: Method::Keys,
                clear: false,
                submit: false,
            };
            control.type_text(text).await
        }
        _ => return println!("{HELP}"),
    };
    println!(
        "{:?}, in front: {:?} (changed: {:?}), screen: {:?}, known from {:?}, checked by {:?}",
        report.outcome,
        report.front,
        report.front_changed,
        report.change,
        report.basis,
        report.checked
    );
    if let (Some(shot), Some((file, _))) = (report.capture, last.clone()) {
        save(shot, file, last);
    }
    if let Some(reason) = report.reason {
        println!("{reason}");
    }
}

/// Only kinds, places and counts, because the screen may show what others wrote.
fn tappable(first: &Tree, second: &Tree) -> String {
    let is_control = |e: &&Element| !matches!(e.kind, Kind::Text | Kind::Heading | Kind::Unknown);
    let controls: Vec<_> = first.elements.iter().filter(is_control).collect();
    let mut refused = String::new();
    let mut count = 0;
    for element in &controls {
        let Err(reason) = first.point_of(element) else {
            continue;
        };
        count += 1;
        refused += &format!("{} {}: {reason}\n", element.id, place(element));
        let Some(tap) = element.tap.filter(|_| reason == Reason::Covered) else {
            continue;
        };
        for other in first.elements.iter().filter(|e| e.id != element.id) {
            let is_there = other.frame.is_some_and(|f| {
                (f.x..=f.x + f.width).contains(&tap.x) && (f.y..=f.y + f.height).contains(&tap.y)
            });
            if is_there {
                refused += &format!("    {} {}\n", other.id, place(other));
            }
        }
    }
    format!(
        "{} elements, complete: {}\n{} buttons and the like, {count} refused\n{refused}\
         read again after a second, it says the same: {}\n",
        first.elements.len(),
        first.complete,
        controls.len(),
        first.says_the_same(second),
    )
}

fn place(element: &Element) -> String {
    let frame = element.frame.map_or("nowhere".into(), |f| {
        format!("{:.0},{:.0} {:.0}x{:.0}", f.x, f.y, f.width, f.height)
    });
    format!("{:?} at {frame}", element.kind)
}
