//! Places with a name, as real commands against a pretend iPhone.

mod common;

use std::{process::Output, time::Duration};

use common::{Fake, Folder, keep, run, text};
use orchardhand::control::{
    Front, Touch,
    tree::{Orientation, RawElement, RawTree},
};

const LONG: Duration = Duration::from_secs(600);
const CALC: &str = "com.apple.calculator";
const BUTTON: u64 = 1;
const TEXT: u64 = 1 << 6;

/// Each with its name, its type and how far down it is.
fn page(things: &[(&str, u64, f64)]) -> RawTree {
    let thing = |(name, traits, y): &(&str, u64, f64)| RawElement {
        name: Some((*name).into()),
        frame: Some([175.0, *y, 40.0, 40.0]),
        traits: Some(*traits),
        ..RawElement::default()
    };
    RawTree {
        size: Some((390.0, 800.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Notes".into()),
        elements: things.iter().map(thing).collect(),
        has_ended: true,
        ..RawTree::default()
    }
}

async fn setup(things: &[(&str, u64, f64)]) -> (Folder, Fake) {
    let (folder, phone) = (Folder::new(), Fake::new());
    phone.at().tree = Some(page(things));
    keep(&folder, &phone, LONG).await;
    (folder, phone)
}

/// How far down the last tap was, as a fraction.
fn tapped(phone: &Fake) -> Option<f64> {
    let last = phone.at().touches.last().copied();
    last.map(|touch| match touch {
        Touch::Up(at) => at.y(),
        other => panic!("{other:?}"),
    })
}

fn assert_ok(output: &Output) {
    assert!(output.status.success(), "{}", text(&output.stderr));
}

/// The code of the refusal, after which nothing was tapped.
async fn refused(folder: &Folder, phone: &Fake, place: &str) -> String {
    let before = phone.taps();
    let output = run(folder, &["tap", place, "--json"]).await;
    assert!(!output.status.success());
    assert_eq!(phone.taps(), before);
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["outcome"], "not_sent");
    answer["reason"]["code"].as_str().unwrap().into()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_place_is_found_by_its_name_before_every_tap() {
    let (folder, phone) = setup(&[("Save", BUTTON, 380.0), ("Save", TEXT, 100.0)]).await;
    let set = [
        "point",
        "set",
        "notes.save",
        "--name",
        "Save",
        "--type",
        "button",
    ];
    assert_ok(&run(&folder, &set).await);
    assert_eq!(phone.taps(), 0);
    assert_ok(&run(&folder, &["tap", "@notes.save"]).await);
    assert_eq!((phone.taps(), tapped(&phone)), (1, Some(0.5)));
    // It moved.
    phone.at().tree = Some(page(&[("Save", BUTTON, 580.0)]));
    assert_ok(&run(&folder, &["tap", "@notes.save"]).await);
    assert_eq!(tapped(&phone), Some(0.75));
    // Something else is there now, or it has become something else.
    phone.at().tree = Some(page(&[("Delete", BUTTON, 380.0), ("Save", TEXT, 580.0)]));
    assert_eq!(refused(&folder, &phone, "@notes.save").await, "not_found");
    phone.at().tree = Some(page(&[("Save", BUTTON, 380.0)]));
    phone.at().front = Front::App("com.example.other".into());
    assert_eq!(refused(&folder, &phone, "@notes.save").await, "wrong_app");
    // Also when that app was looked at.
    assert_ok(&run(&folder, &["screen"]).await);
    assert_eq!(refused(&folder, &phone, "@notes.save").await, "wrong_app");
}

#[tokio::test(flavor = "multi_thread")]
async fn where_it_was_decides_only_between_several_with_the_name() {
    let rows = [
        ("Add", BUTTON, 180.0),
        ("Add", BUTTON, 380.0),
        ("Add", BUTTON, 580.0),
    ];
    let (folder, phone) = setup(&rows).await;
    let without = run(&folder, &["point", "set", "a.b", "--name", "Add"]).await;
    assert!(text(&without.stdout).contains("ambiguous"), "{without:?}");
    let set = ["point", "set", "a.b", "--name", "Add", "--number", "2"];
    assert_ok(&run(&folder, &set).await);
    // Another one before it does not matter.
    phone.at().tree = Some(page(&[
        ("Add", BUTTON, 60.0),
        ("Add", BUTTON, 180.0),
        ("Add", BUTTON, 380.0),
    ]));
    assert_ok(&run(&folder, &["tap", "@a.b"]).await);
    assert_eq!(tapped(&phone), Some(0.5));
    phone.at().tree = Some(page(&[("Add", BUTTON, 180.0), ("Add", BUTTON, 580.0)]));
    assert_eq!(refused(&folder, &phone, "@a.b").await, "ambiguous");
    let mut other = page(&rows);
    other.size = Some((430.0, 800.0));
    phone.at().tree = Some(other);
    assert_eq!(refused(&folder, &phone, "@a.b").await, "ambiguous");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_digit_is_only_saved_in_calculator() {
    let (folder, phone) = setup(&[("7", BUTTON, 380.0)]).await;
    let set = ["point", "set", "calc.7", "--name", "7"];
    let output = run(&folder, &set).await;
    assert!(!output.status.success() && text(&output.stderr).contains("passcode"));
    assert!(text(&run(&folder, &["point", "list"]).await.stdout).is_empty());
    phone.at().front = Front::App(CALC.into());
    assert_ok(&run(&folder, &set).await);
    assert_ok(&run(&folder, &["tap", "@calc.7"]).await);
    let list = text(&run(&folder, &["point", "list"]).await.stdout);
    assert_eq!(list.trim(), format!("@calc.7  {CALC}"));
    assert_ok(&run(&folder, &["point", "remove", "@calc.7"]).await);
    let gone = run(&folder, &["tap", "@calc.7"]).await;
    assert!(text(&gone.stderr).contains("no place @calc.7"), "{gone:?}");
    assert_eq!(phone.taps(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_center_is_a_point_that_needs_a_picture() {
    let (folder, phone) = setup(&[]).await;
    assert_eq!(
        refused(&folder, &phone, "@screen.center").await,
        "no_capture"
    );
    let picture = folder.0.join("a.png");
    assert_ok(&run(&folder, &["screen", "--image", picture.to_str().unwrap()]).await);
    assert_ok(&run(&folder, &["tap", "@screen.center"]).await);
    assert_eq!(tapped(&phone), Some(0.5));
    for bad in [
        &["tap", "0.5"][..],
        &["tap", "@a.b", "0.5"],
        &["tap", "@calc"],
        &["tap"],
    ] {
        assert!(!run(&folder, bad).await.status.success(), "{bad:?}");
    }
    assert_eq!(phone.taps(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_point_beside_a_place_follows_it_and_needs_a_picture() {
    let (folder, phone) = setup(&[("Title", TEXT, 180.0)]).await;
    point(&folder, "notes.title", "Title").await;
    let beside = "@notes.title + (0.1, 0.25)";
    assert_eq!(refused(&folder, &phone, beside).await, "no_capture");
    let picture = folder.0.join("a.png");
    let screen = ["screen", "--image", picture.to_str().unwrap()];
    assert_ok(&run(&folder, &screen).await);
    assert_ok(&run(&folder, &["tap", beside]).await);
    let is_at = |x: f64, y: f64| {
        let last = phone.at().touches.last().copied();
        let Some(Touch::Up(at)) = last else {
            panic!("{last:?}");
        };
        assert!(
            (at.x() - x).abs() < 1e-6 && (at.y() - y).abs() < 1e-6,
            "{at:?}"
        );
    };
    is_at(0.6, 0.5);
    // The place moved, and the point with it.
    phone.at().tree = Some(page(&[("Title", TEXT, 380.0)]));
    assert_ok(&run(&folder, &screen).await);
    assert_ok(&run(&folder, &["tap", beside]).await);
    is_at(0.6, 0.75);

    assert_ok(&run(&folder, &screen).await);
    let outside = "@notes.title + (0, 0.6)";
    assert_eq!(refused(&folder, &phone, outside).await, "invalid");
    phone.at().tree = Some(page(&[("Other", TEXT, 380.0)]));
    assert_eq!(refused(&folder, &phone, beside).await, "not_found");
    phone.at().tree = Some(page(&[("Title", TEXT, 380.0)]));
    phone.at().front = Front::App("com.example.other".into());
    assert_eq!(refused(&folder, &phone, beside).await, "wrong_app");
    // Also with a picture of that app.
    assert_ok(&run(&folder, &screen).await);
    assert_eq!(refused(&folder, &phone, beside).await, "wrong_app");
    let (_, code) = steps(&folder, "tap \"@notes.title + (0, 0.1)\"").await;
    assert_ne!(code, Some(0));
    assert_eq!(phone.taps(), 2);
}

async fn point(folder: &Folder, place: &str, name: &str) {
    assert_ok(&run(folder, &["point", "set", place, "--name", name]).await);
}

/// Runs these steps. Gives the answer and the exit code.
async fn steps(folder: &Folder, lines: &str) -> (serde_json::Value, Option<i32>) {
    let file = folder.0.join("steps.txt");
    std::fs::write(&file, lines).unwrap();
    let output = run(folder, &["run", file.to_str().unwrap(), "--json"]).await;
    let answer = serde_json::from_slice(&output.stdout);
    (answer.unwrap_or_default(), output.status.code())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_taps_places_one_after_the_other() {
    let rows = [("7", BUTTON, 180.0), ("Add", BUTTON, 380.0)];
    let (folder, phone) = setup(&rows).await;
    phone.at().front = Front::App(CALC.into());
    point(&folder, "calc.7", "7").await;
    point(&folder, "calc.+", "Add").await;
    let (answer, code) = steps(&folder, "tap @calc.7\ntap @calc.+\ntap @calc.7 --hold 0.1").await;
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!((&answer["done"], phone.taps()), (&3.into(), 3));
    let downs: Vec<f64> = phone.at().touches.iter().filter_map(down).collect();
    assert_eq!(downs, [0.25, 0.5, 0.25]);
    // Where it is now, and not where it was.
    phone.at().tree = Some(page(&[("7", BUTTON, 580.0)]));
    let (answer, code) = steps(&folder, "tap @calc.7").await;
    assert_eq!((code, tapped(&phone)), (Some(0), Some(0.75)), "{answer}");
}

fn down(touch: &Touch) -> Option<f64> {
    match touch {
        Touch::Down(at) => Some(at.y()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_place_stops_a_run_like_its_name_would() {
    let names = ["Send", "보내기", "Delete", "삭제", "OK", "확인"];
    let (folder, phone) = setup(&[("New", BUTTON, 180.0)]).await;
    for (number, name) in names.into_iter().enumerate() {
        phone.at().tree = Some(page(&[("New", BUTTON, 180.0), (name, BUTTON, 380.0)]));
        let place = format!("a.p{number}");
        point(&folder, &place, name).await;
        point(&folder, "a.new", "New").await;
        let before = phone.taps();
        let (answer, code) = steps(&folder, &format!("tap @a.new\ntap @{place}")).await;
        assert_eq!(code, Some(5), "{name}: {answer}");
        assert_eq!(answer["reason"]["code"], "risky", "{name}");
        assert_eq!(phone.taps(), before + 1, "{name}");
        // The same as with the name.
        let (named, _) = steps(&folder, &format!("tap @a.new\ntap --name {name}")).await;
        assert_eq!(answer["reason"], named["reason"], "{name}");
    }
    // Harmless until the screen asks.
    let page_with = |text| page(&[("Next", BUTTON, 180.0), (text, TEXT, 380.0)]);
    phone.at().tree = Some(page_with("Welcome"));
    point(&folder, "a.next", "Next").await;
    let (answer, code) = steps(&folder, "tap @a.next").await;
    assert_eq!(code, Some(0), "{answer}");
    phone.at().tree = Some(page_with("Delete this chat?"));
    let (answer, code) = steps(&folder, "tap @a.next").await;
    assert_eq!(
        (&answer["reason"]["code"], code),
        (&"risky".into(), Some(3))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_place_of_another_app_is_refused_before_the_first_step() {
    let (folder, phone) = setup(&[("New", BUTTON, 180.0), ("Old", BUTTON, 380.0)]).await;
    point(&folder, "a.new", "New").await;
    let other = "com.example.other";
    let (answer, code) = steps(&folder, &format!("open {other}\ntap @a.new")).await;
    assert_eq!(
        (&answer["reason"]["code"], code),
        (&"wrong_app".into(), Some(3))
    );
    phone.at().front = Front::App(other.into());
    assert_ok(&run(&folder, &["screen"]).await);
    let (answer, _) = steps(&folder, "tap --name Old\ntap @a.new").await;
    assert_eq!(answer["reason"]["code"], "wrong_app", "{answer}");
    assert!(phone.at().launched.is_empty());
    // One that nobody saved.
    let (answer, code) = steps(&folder, "tap --name Old\ntap @a.old").await;
    assert_eq!((answer, code), (serde_json::Value::Null, Some(1)));
    assert_eq!(phone.taps(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_place_is_not_tapped_in_another_app_that_a_step_led_to() {
    let (folder, phone) = setup(&[("New", BUTTON, 180.0)]).await;
    for app in ["com.example.other", "com.example.mine"] {
        assert_ok(&run(&folder, &["open", app]).await);
    }
    point(&folder, "a.new", "New").await;
    // The other one has something with the same name.
    let (answer, _) = steps(&folder, "back\ntap @a.new").await;
    assert_eq!(answer["reason"]["code"], "wrong_app", "{answer}");
    assert_eq!((&answer["done"], phone.taps()), (&1.into(), 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_stops_at_a_place_that_is_not_clear() {
    let rows = [("New", BUTTON, 180.0), ("Add", BUTTON, 380.0)];
    let (folder, phone) = setup(&rows).await;
    point(&folder, "a.new", "New").await;
    point(&folder, "a.add", "Add").await;
    for (now, code) in [
        (page(&[("New", BUTTON, 180.0)]), "not_found"),
        (
            page(&[("New", BUTTON, 180.0), ("Add", TEXT, 380.0)]),
            "not_found",
        ),
        (
            page(&[
                ("New", BUTTON, 180.0),
                ("Add", BUTTON, 80.0),
                ("Add", BUTTON, 580.0),
            ]),
            "ambiguous",
        ),
    ] {
        phone.at().tree = Some(now);
        let before = phone.taps();
        let (answer, exit) = steps(&folder, "tap @a.new\ntap @a.add").await;
        assert_eq!(
            (&answer["reason"]["code"], exit),
            (&code.into(), Some(5)),
            "{answer}"
        );
        assert_eq!((&answer["done"], phone.taps()), (&1.into(), before + 1));
    }
}

/// How long it takes, for whoever wants to know:
/// `cargo test --test points -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "only measures"]
async fn how_often_a_run_reads_the_screen() {
    let (folder, phone) = setup(&[("7", BUTTON, 180.0), ("Add", BUTTON, 380.0)]).await;
    phone.at().front = Front::App(CALC.into());
    point(&folder, "calc.7", "7").await;
    // Made up. A real one can take longer or less.
    phone.at().tree_time = Duration::from_millis(900);
    for protected in [&[common::BANK][..], &[]] {
        folder.protect(false, protected);
        for count in [1, 4, 8] {
            phone.at().trees = 0;
            let began = std::time::Instant::now();
            let (answer, code) = steps(&folder, &"tap @calc.7\n".repeat(count)).await;
            assert_eq!(code, Some(0), "{answer}");
            eprintln!(
                "{} protected, {count} taps: {} readings, {} ms",
                protected.len(),
                phone.at().trees,
                began.elapsed().as_millis()
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_direction_has_its_own_saved_place_under_the_same_name() {
    use Orientation::{LandscapeLeft, LandscapeRight, Portrait};
    let things = [("Save", BUTTON, 180.0)];
    let (folder, phone) = setup(&things).await;
    point(&folder, "notes.save", "Save").await;
    for (way, new) in [
        (LandscapeLeft, true),
        (LandscapeRight, true),
        (LandscapeLeft, false),
        (Portrait, false),
    ] {
        let mut tree = page(&things);
        if way != Portrait {
            tree.orientation = Some(way);
            tree.size = Some((800.0, 390.0));
        }
        phone.at().tree = Some(tree);
        if new {
            assert_eq!(
                refused(&folder, &phone, "@notes.save").await,
                "screen_turned"
            );
            point(&folder, "notes.save", "Save").await;
        }
        assert_ok(&run(&folder, &["tap", "@notes.save"]).await);
    }
}
