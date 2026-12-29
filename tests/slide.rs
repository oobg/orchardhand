//! `ohand slide` and `ohand focus`, as real commands against a pretend iPhone.

mod common;

use std::{process::Output, time::Duration};

use common::{BANK, Fake, Folder, Phone, keep, run, screen, text};
use orchardhand::control::{
    Front, Touch,
    tree::{Orientation, RawElement, RawTree},
};
use serde_json::Value;

const LONG: Duration = Duration::from_secs(600);
const BUTTON: u64 = 1;
const TEXT: u64 = 1 << 6;
const DISABLED: u64 = 1 << 8;
const SLIDER: u64 = 1 << 12;
const WIDTH: f64 = 390.0;
const HEIGHT: f64 = 800.0;
const LEFT: f64 = 45.0;
const ACROSS: f64 = 300.0;
/// Where the middle of the knob is at 0%.
const INSET: f64 = 15.0;

fn thing(name: &str, value: Option<&str>, traits: u64, frame: [f64; 4]) -> RawElement {
    RawElement {
        name: Some(name.into()),
        value: value.map(Into::into),
        traits: Some(traits),
        frame: Some(frame),
        ..RawElement::default()
    }
}

fn slider(name: &str, value: &str) -> RawElement {
    thing(name, Some(value), SLIDER, [LEFT, 385.0, ACROSS, 30.0])
}

fn label(name: &str, y: f64) -> RawElement {
    thing(name, None, TEXT, [LEFT, y, 200.0, 20.0])
}

fn page(elements: Vec<RawElement>) -> RawTree {
    RawTree {
        size: Some((WIDTH, HEIGHT)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Notes".into()),
        elements,
        has_ended: true,
        ..RawTree::default()
    }
}

async fn setup(elements: Vec<RawElement>) -> (Folder, Fake) {
    let (folder, phone) = (Folder::new(), Fake::new());
    phone.at().tree = Some(page(elements));
    keep(&folder, &phone, LONG).await;
    (folder, phone)
}

/// The first element is a slider that follows the finger, but only by `part` of the way.
fn follows(phone: &Fake, part: f64) {
    phone.at().on_lift = Some(Box::new(move |phone| {
        let (from, to) = last_way(phone);
        let slider = &mut phone.tree.as_mut().unwrap().elements[0];
        let now: f64 = slider
            .value
            .as_ref()
            .unwrap()
            .trim_end_matches('%')
            .parse()
            .unwrap();
        let way = ACROSS - 2.0 * INSET;
        let knob = LEFT + INSET + way * now / 100.0;
        // Only the knob can be grabbed.
        if (from * WIDTH - knob).abs() < 5.0 {
            let now = now + (to - from) * WIDTH / way * 100.0 * part;
            slider.value = Some(format!("{}%", now.round().clamp(0.0, 100.0)));
        }
    }));
}

/// Where the last finger began and ended, as fractions of the width.
fn last_way(phone: &Phone) -> (f64, f64) {
    let downs = phone.touches.iter().rev();
    let mut downs = downs.filter_map(|touch| match touch {
        Touch::Down(at) => Some(at.x()),
        _ => None,
    });
    let Some(Touch::Up(to)) = phone.touches.last() else {
        panic!("{:?}", phone.touches);
    };
    (downs.next().unwrap(), to.x())
}

fn answer(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

async fn slide(folder: &Folder, name: &str, to: &str) -> (Value, Option<i32>) {
    let output = run(folder, &["slide", "--name", name, "--to", to, "--json"]).await;
    (answer(&output), output.status.code())
}

/// The code of the refusal, after which nothing was touched.
async fn refused(folder: &Folder, phone: &Fake, name: &str) -> String {
    let before = phone.at().touches.len();
    let (answer, code) = slide(folder, name, "40").await;
    assert_eq!(phone.at().touches.len(), before, "{answer}");
    assert_eq!((&answer["outcome"], code), (&"not_sent".into(), Some(3)));
    assert_eq!(answer["value"], Value::Null);
    answer["reason"]["code"].as_str().unwrap().into()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slider_is_moved_and_its_value_is_read_again() {
    let (folder, phone) = setup(vec![slider("Size", "20%"), label("Size", 300.0)]).await;
    follows(&phone, 1.0);
    let (answer, code) = slide(&folder, "Size", "40").await;
    assert_eq!(
        (&answer["outcome"], code),
        (&"sent".into(), Some(0)),
        "{answer}"
    );
    assert_eq!(answer["value"], 40.0);
    assert_eq!((phone.taps(), phone.is_held()), (1, false));
    // All the way to both ends.
    for to in ["0", "100"] {
        let (answer, _) = slide(&folder, "Size", to).await;
        assert_eq!(answer["value"], to.parse::<f64>().unwrap(), "{answer}");
    }
    assert_eq!(phone.taps(), 3);
    let output = run(&folder, &["slide", "--name", "Size", "--to", "100"]).await;
    assert!(output.status.success());
    assert!(
        text(&output.stdout).starts_with("ok  value: 100%"),
        "{output:?}"
    );
    assert_eq!(phone.taps(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_after_the_first_drag_stops_corrections_even_at_the_same_frame() {
    let (folder, phone) = setup(Vec::new()).await;
    for value in ["20%", "40%"] {
        let mut tree = page(vec![thing(
            "Size",
            Some("20%"),
            SLIDER,
            [LEFT, 180.0, ACROSS, 30.0],
        )]);
        tree.size = Some((HEIGHT, WIDTH));
        tree.orientation = Some(Orientation::LandscapeLeft);
        phone.at().tree = Some(tree);
        phone.at().touches.clear();
        phone.at().on_lift = Some(Box::new(move |p| {
            let tree = p.tree.as_mut().unwrap();
            tree.orientation = Some(Orientation::LandscapeRight);
            tree.elements[0].value = Some(value.into());
        }));
        let (answer, code) = slide(&folder, "Size", "40").await;
        assert_eq!((phone.taps(), phone.is_held()), (1, false), "{answer}");
        assert_eq!(
            (&answer["outcome"], code),
            (&"unknown".into(), Some(4)),
            "{answer}"
        );
        assert_eq!(answer["reason"]["code"], "screen_turned", "{answer}");
        assert_eq!(answer["value"], Value::Null);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_value_is_corrected_twice_and_then_told() {
    let (folder, phone) = setup(vec![slider("Size", "20%")]).await;
    follows(&phone, 0.8);
    let (answer, code) = slide(&folder, "Size", "40").await;
    assert_eq!(
        (&answer["value"], code),
        (&40.0.into(), Some(0)),
        "{answer}"
    );
    assert!((2..=3).contains(&phone.taps()));

    phone.at().tree = Some(page(vec![slider("Size", "20%")]));
    phone.at().touches.clear();
    follows(&phone, 0.5);
    let (answer, code) = slide(&folder, "Size", "60").await;
    assert_eq!(
        (&answer["outcome"], code),
        (&"partial".into(), Some(5)),
        "{answer}"
    );
    assert_eq!(answer["reason"]["code"], "other_value");
    assert_eq!((&answer["value"], phone.taps()), (&55.0.into(), 3));
    let said = answer["reason"]["message"].as_str().unwrap();
    assert!(said.contains("55%") && said.contains("60%"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_flat_slider_with_a_percentage_is_moved() {
    let (folder, phone) = setup(Vec::new()).await;
    let flat = [LEFT, 385.0, ACROSS, 30.0];
    for (element, code) in [
        (thing("Size", Some("40%"), BUTTON, flat), "no_slider"),
        (thing("Size", Some("20%"), 0, flat), "no_slider"),
        (slider("Size", "3 of 5"), "no_slider"),
        (slider("Size", "20"), "no_slider"),
        (
            thing("Size", Some("20%"), SLIDER, [LEFT, 200.0, 30.0, ACROSS]),
            "no_slider",
        ),
        (
            thing("Size", Some("20%"), SLIDER | DISABLED, flat),
            "not_tappable",
        ),
        // Where iOS has its own swipes.
        (
            thing("Size", Some("20%"), SLIDER, [LEFT, 770.0, ACROSS, 30.0]),
            "invalid",
        ),
        (
            thing("Size", Some("0%"), SLIDER, [0.0, 385.0, ACROSS, 30.0]),
            "invalid",
        ),
        (slider("Other", "20%"), "not_found"),
    ] {
        let said = format!("{:?}", element.frame);
        phone.at().tree = Some(page(vec![element]));
        assert_eq!(refused(&folder, &phone, "Size").await, code, "{said}");
    }
    let on_the_way = thing("Hint", None, TEXT, [140.0, 395.0, 20.0, 10.0]);
    phone.at().tree = Some(page(vec![slider("Size", "20%"), on_the_way]));
    assert_eq!(refused(&folder, &phone, "Size").await, "overlapped");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_several_is_chosen_by_its_number() {
    let mut second = slider("Size", "20%");
    second.frame = Some([LEFT, 585.0, ACROSS, 30.0]);
    let (folder, phone) = setup(vec![slider("Size", "20%"), label("Size", 300.0), second]).await;
    assert_eq!(refused(&folder, &phone, "Size").await, "ambiguous");
    let args = ["slide", "--name", "Size", "--to", "40", "--number", "2"];
    run(&folder, &args).await;
    let Some(Touch::Down(at)) = phone.at().touches.first().copied() else {
        panic!("nothing was touched");
    };
    assert_eq!(at.y(), 0.75);
}

#[tokio::test(flavor = "multi_thread")]
async fn some_sliders_are_left_to_the_owner() {
    let (folder, phone) = setup(Vec::new()).await;
    for name in [
        "Slide to pay",
        "Slide to continue",
        "slide  to unlock",
        "Delete",
        "밀어서 전원 끄기",
        "밀어서 열기",
    ] {
        phone.at().tree = Some(page(vec![slider(name, "20%")]));
        assert_eq!(
            refused(&folder, &phone, name).await,
            "owners_slider",
            "{name}"
        );
    }
    for around in ["Delete this photo?", "사진을 삭제할까요?"] {
        phone.at().tree = Some(page(vec![slider("Size", "20%"), label(around, 200.0)]));
        assert_eq!(
            refused(&folder, &phone, "Size").await,
            "owners_slider",
            "{around}"
        );
    }
    phone.at().tree = Some(page(vec![slider("Size", "20%")]));
    phone.at().front = Front::App("com.apple.Preferences".into());
    assert_eq!(refused(&folder, &phone, "Size").await, "owners_slider");
    phone.at().front = Front::App(BANK.into());
    assert_eq!(refused(&folder, &phone, "Size").await, "protected");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_moved_under_a_screen_of_the_system() {
    let (folder, phone) = setup(Vec::new()).await;
    let mut covered = page(vec![slider("Size", "20%")]);
    covered.app_name = None;
    phone.at().tree = Some(covered);
    assert_eq!(refused(&folder, &phone, "Size").await, "covered");
    phone.at().tree = Some(page(vec![slider("Size", "20%")]));
    folder.rules(true);
    assert_eq!(refused(&folder, &phone, "Size").await, "taken_over");
}

/// What the app or the owner does after the first move, and the reason then.
type Then = (Box<dyn Fn(&mut Phone) + Send>, &'static str);

#[tokio::test(flavor = "multi_thread")]
async fn after_a_move_a_value_that_cannot_be_read_is_unknown() {
    let (folder, phone) = setup(Vec::new()).await;
    let shows = |elements: fn() -> Vec<RawElement>| -> Box<dyn Fn(&mut Phone) + Send> {
        Box::new(move |phone| phone.tree = Some(page(elements())))
    };
    let dir = folder.0.clone();
    let takes_over = move |_: &mut Phone| {
        let mut state = orchardhand::serve::state::State::default();
        state.take();
        common::write_state(&dir, &state);
    };
    let cases: Vec<Then> = vec![
        (shows(|| vec![label("Done", 300.0)]), "not_found"),
        (shows(|| vec![slider("Size", "a lot")]), "no_slider"),
        (
            shows(|| vec![slider("Size", "30%"), label("Delete this photo?", 200.0)]),
            "owners_slider",
        ),
        // Another one with the same name.
        (
            shows(|| {
                vec![thing(
                    "Size",
                    Some("40%"),
                    SLIDER,
                    [LEFT, 500.0, ACROSS, 30.0],
                )]
            }),
            "screen_changed",
        ),
        (
            Box::new(|phone| phone.front = Front::App("com.example.other".into())),
            "wrong_app",
        ),
        (Box::new(takes_over), "taken_over"),
    ];
    for (then, code) in cases {
        phone.at().tree = Some(page(vec![slider("Size", "20%")]));
        phone.at().on_lift = Some(Box::new(then));
        phone.at().touches.clear();
        let (answer, exit) = slide(&folder, "Size", "40").await;
        assert_eq!(
            (&answer["outcome"], exit),
            (&"unknown".into(), Some(4)),
            "{answer}"
        );
        assert_eq!(answer["reason"]["code"], code, "{answer}");
        assert_eq!(answer["value"], Value::Null);
        assert_eq!((phone.taps(), phone.is_held()), (1, false), "{code}");
        phone.at().front = Front::App(common::APP.into());
        folder.rules(false);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finger_that_may_still_be_down_is_unknown() {
    let (folder, phone) = setup(vec![slider("Size", "20%")]).await;
    phone.at().keeps_finger = true;
    let (answer, code) = slide(&folder, "Size", "40").await;
    assert_eq!(
        (&answer["outcome"], code),
        (&"unknown".into(), Some(4)),
        "{answer}"
    );
    // Nothing more was tried, so this is still about the first move.
    assert_eq!(answer["reason"]["code"], "iphone");
    assert_eq!(phone.taps(), 1);
    phone.at().keeps_finger = false;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_says_what_sliding_does_leaves_it_to_the_owner() {
    let (folder, phone) = setup(Vec::new()).await;
    for around in [
        "Slide to pay",
        "Slide to unlock",
        "Slide to confirm",
        "slide-to-call",
        "Slide right to answer",
        "Swipe right to confirm",
        "밀어서 잠금 해제",
        "밀어서 확인",
        "옆으로 밀어 결제",
    ] {
        for name in ["Slider", "밀기"] {
            phone.at().tree = Some(page(vec![slider(name, "20%"), label(around, 360.0)]));
            assert_eq!(
                refused(&folder, &phone, name).await,
                "owners_slider",
                "{around}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ordinary_sliders_are_moved_also_beside_prices() {
    let (folder, phone) = setup(Vec::new()).await;
    follows(&phone, 1.0);
    for (name, around) in [
        ("Brightness", "Brightness"),
        ("밝기", "화면 밝기"),
        ("Slider", "Volume"),
        ("Maximum", "$20.00"),
        ("Maximum", "Pay $20"),
        ("최대", "결제하기"),
    ] {
        phone.at().tree = Some(page(vec![slider(name, "20%"), label(around, 360.0)]));
        let (answer, code) = slide(&folder, name, "40").await;
        assert_eq!(
            (&answer["value"], code),
            (&40.0.into(), Some(0)),
            "{around}: {answer}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slider_is_not_moved_through_a_part_that_is_off_limits() {
    let (folder, phone) = setup(vec![slider("Size", "20%")]).await;
    follows(&phone, 1.0);
    phone.at().picture = screen(90);
    let picture = folder.0.join("now.png");
    let grid = ["grid", "screen", "--image", picture.to_str().unwrap()];
    for args in [
        &[&grid[..], &["--size", "10"]].concat()[..],
        // Half of the way along the slider.
        &["zone", "set", "middle", "E8:F13", "--off-limits"],
    ] {
        let output = run(&folder, args).await;
        assert!(output.status.success(), "{output:?}");
    }
    let before = phone.taps();
    let (answer, code) = slide(&folder, "Size", "90").await;
    assert_eq!(answer["reason"]["code"], "off_limits", "{answer}");
    assert_eq!((code, phone.taps()), (Some(3), before));
    // It does not get there.
    let (answer, _) = slide(&folder, "Size", "30").await;
    assert_eq!(answer["value"], 30.0, "{answer}");
    assert_eq!(phone.taps(), before + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_that_is_off_limits_is_not_shown_either() {
    let mut size = slider("Size", "20%");
    size.handle = Some(vec![7; 20]);
    let (folder, phone) = setup(vec![size]).await;
    phone.at().picture = screen(90);
    let picture = folder.0.join("now.png");
    let grid = ["grid", "screen", "--image", picture.to_str().unwrap()];
    for args in [
        &["labs", "on", "focus"][..],
        &["focus", "--name", "Size"],
        &[&grid[..], &["--size", "10"]].concat(),
        &["zone", "set", "middle", "E8:F13", "--off-limits"],
    ] {
        let output = run(&folder, args).await;
        assert!(output.status.success(), "{output:?}");
    }
    assert_eq!(phone.at().focused.len(), 1);
    let output = run(&folder, &["focus", "--name", "Size", "--json"]).await;
    assert_eq!(
        answer(&output)["reason"]["code"],
        "off_limits",
        "{output:?}"
    );
    assert_eq!(phone.at().focused.len(), 1);
    assert_eq!(phone.taps(), 0);
}
