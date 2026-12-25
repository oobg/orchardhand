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
