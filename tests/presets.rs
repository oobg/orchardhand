//! Aliases and presets, as real commands against a pretend iPhone.

mod common;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use common::{BANK, Fake, Folder, keep, run, save, text};
use orchardhand::{
    cli::wire,
    control::{
        Front, Touch,
        tree::{Orientation, RawElement, RawTree},
    },
    serve::state::State,
};
use serde_json::{Value, json};

const LONG: Duration = Duration::from_secs(600);
const CALC: &str = "com.apple.calculator";
const SIZE: (f64, f64) = (400.0, 800.0);
const BUTTON: u64 = 1;
const KEY: u64 = 1 << 5;
const TEXT: u64 = 1 << 6;
/// The names of the keys, row by row. The ones of the signs are not from an iPhone.
const ENGLISH: [[&str; 4]; 5] = [
    ["Delete", "All Clear", "Percent", "Divide"],
    ["7", "8", "9", "Multiply"],
    ["4", "5", "6", "Subtract"],
    ["1", "2", "3", "Add"],
    ["Calculator", "0", "Point", "Equals"],
];
const KOREAN: [[&str; 4]; 5] = [
    ["삭제", "모두 지우기", "퍼센트", "나누기"],
    ["7", "8", "9", "곱하기"],
    ["4", "5", "6", "빼기"],
    ["1", "2", "3", "더하기"],
    ["계산기", "0", "점", "등호"],
];

/// Buttons in the first row, and keys below it.
fn keypad(names: [[&str; 4]; 5]) -> RawTree {
    let key = |row: usize, column: usize| RawElement {
        name: Some(names[row][column].into()),
        frame: Some([
            100.0 * column as f64,
            300.0 + 100.0 * row as f64,
            80.0,
            80.0,
        ]),
        traits: Some(if row == 0 && column < 2 { BUTTON } else { KEY }),
        ..RawElement::default()
    };
    let keys = (0..5).flat_map(|row| (0..4).map(move |column| key(row, column)));
    RawTree {
        size: Some(SIZE),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Calculator".into()),
        elements: keys.collect(),
        has_ended: true,
        ..RawTree::default()
    }
}

/// Row and column of everything that was tapped.
fn tapped(phone: &Fake) -> Vec<(usize, usize)> {
    let touches = phone.at().touches.clone();
    let downs = touches.iter().filter_map(|touch| match touch {
        Touch::Down(at) => Some((
            ((at.y() * SIZE.1 - 300.0) / 100.0) as usize,
            (at.x() * SIZE.0 / 100.0) as usize,
        )),
        _ => None,
    });
    downs.collect()
}

async fn tap_clear(folder: &Folder) -> Value {
    let out = run(
        folder,
        &[
            "tap",
            "--name",
            "모두 지우기",
            "--type",
            "key",
            "--wait",
            "seen",
            "--timing",
            "--json",
        ],
    )
    .await;
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(out.status.success(), "{answer}");
    answer
}

fn calculator() -> Fake {
    let phone = Fake::new();
    let mut page = keypad(KOREAN);
    page.elements[1].traits = Some(KEY);
    phone.at().tree = Some(page);
    phone.at().front = Front::App(CALC.into());
    phone
}

#[tokio::test(flavor = "multi_thread")]
async fn a_single_named_clear_reads_and_checks_orientation_once() {
    let (phone, folder) = (calculator(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let answer = tap_clear(&folder).await;
    let calls = answer["calls"].as_array().unwrap();
    let count = |name: &str| calls.iter().filter(|c| c["call"] == name).count();
    assert_eq!((count("read elements"), count("ask orientation")), (1, 1));
    assert_eq!(tapped(&phone), [(0, 1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn three_korean_clear_taps_use_the_live_picture_even_with_a_slow_capture_service() {
    let (phone, folder) = (calculator(), Folder::new());
    folder.protect(false, &[]);
    let _keeping = keep(&folder, &phone, LONG).await;
    let later = phone.clone();
    {
        let mut p = phone.at();
        let tree = p.tree.as_mut().unwrap();
        tree.app_name = Some("계산기".into());
        tree.elements[18].name = Some("소수점".into());
        p.capture_time = Duration::from_millis(3156);
        p.reacts = false;
        p.video_picture = Some(Arc::new(rusty_h265::Picture::new(32, 64, 1, 8, 8)));
        p.on_lift = Some(Box::new(move |_| {
            let later = later.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(107)).await;
                {
                    let mut p = later.at();
                    p.plays();
                    Arc::make_mut(p.video_picture.as_mut().unwrap()).planes[0]
                        .row_mut(25)
                        .fill(255);
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
                let mut p = later.at();
                Arc::make_mut(p.video_picture.as_mut().unwrap()).planes[0]
                    .row_mut(25)
                    .fill(0);
                p.stops_moving();
            });
        }));
    }
    for _ in 0..3 {
        let answer = tap_clear(&folder).await;
        assert_eq!(answer["state"], "no_change", "{answer}");
        let calls = answer["calls"].as_array().unwrap();
        let count = |name: &str| calls.iter().filter(|c| c["call"] == name).count();
        assert_eq!(
            (
                count("read elements"),
                count("ask orientation"),
                count("capture")
            ),
            (1, 1, 0)
        );
    }
    phone.at().on_lift = None;
    assert_eq!(phone.at().captures, 0);
    assert_eq!(tapped(&phone), [(0, 1); 3]);
}

/// What the background process gets and gives, with one in between that passes it on.
async fn overheard(
    folder: PathBuf,
    own: PathBuf,
    address: Value,
    heard: Arc<std::sync::Mutex<Vec<(Value, Value)>>>,
) {
    let mut listener = wire::Listener::open(&folder).unwrap();
    loop {
        let mut client = listener.accept().await.unwrap();
        // The first one only looked whether anybody listens.
        let Ok((mut asked, _)) = wire::receive::<Value>(&mut client).await else {
            continue;
        };
        if asked.get("work").is_some() {
            asked["work"]["address"] = address.clone();
        }
        let mut keeper = wire::connect(&own).await.unwrap();
        wire::send(&mut keeper, &asked, &[]).await.unwrap();
        while let Ok((said, attachment)) = wire::receive::<Value>(&mut keeper).await {
            let answer = said.get("done");
            if let Some(answer) = answer {
                let work = asked["work"].clone();
                heard.lock().unwrap().push((work, answer.clone()));
            }
            let passed = wire::send(&mut client, &said, &attachment).await;
            if answer.is_some() || passed.is_err() {
                break;
            }
        }
    }
}

/// From the command line over the background process to the one that looks at the keys,
/// and back. It follows each command, not the one before.
#[tokio::test(flavor = "multi_thread")]
async fn keys_are_only_compared_for_a_command_that_asks_for_times() {
    let (phone, folder, own) = (calculator(), Folder::new(), Folder::new());
    let _keeping = keep(&own, &phone, LONG).await;
    save(&folder);
    let heard = Arc::default();
    let between = tokio::spawn(overheard(
        folder.0.clone(),
        own.0.clone(),
        json!(save(&own)),
        Arc::clone(&heard),
    ));
    // Not before it listens, or the command starts a process of its own.
    while wire::connect(&folder.0).await.is_err() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let tap = ["tap", "--name", "5", "--wait", "seen", "--json"];
    for is_timed in [false, true, false] {
        let more: &[&str] = if is_timed { &["--timing"] } else { &[] };
        let out = run(&folder, &[&tap, more].concat()).await;
        assert!(out.status.success(), "{out:?}");
        let (work, answer) = heard.lock().unwrap().pop().unwrap();
        assert_eq!(work["timing"], is_timed, "{work}");
        let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
        for answer in [&answer, &printed] {
            assert_eq!(answer["pad_clear"].is_object(), is_timed, "{answer}");
        }
    }
    between.abort();
    assert_eq!(tapped(&phone), [(2, 1); 3]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_named_clear_ignores_a_highlight_that_fades_but_sees_a_changed_display() {
    // One pixel for the status bar, one for the result, one for the key label.
    let frame = |status, digit, key| {
        let mut data = [0; 100];
        data[0] = status;
        data[25] = digit;
        data[41] = key;
        let mut png = Vec::new();
        let mut writer = png::Encoder::new(&mut png, 5, 20).write_header().unwrap();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        png
    };
    for (digit, key, state) in [(0, 0, "no_change"), (1, 0, "seen"), (0, 1, "seen")] {
        let (phone, folder) = (calculator(), Folder::new());
        // This fake has video but no foreground listener.
        folder.protect(false, &[]);
        let _keeping = keep(&folder, &phone, LONG).await;
        phone.at().reacts = false;
        phone.at().picture = frame(0, 0, 0);
        let later = phone.clone();
        phone.at().on_lift = Some(Box::new(move |_| {
            let later = later.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                later.at().plays();
                later.at().picture = frame(0, 0, 255);
                tokio::time::sleep(Duration::from_millis(150)).await;
                later.at().picture = frame(1, digit, key);
                later.at().stops_moving();
            });
        }));
        for _ in 0..if state == "no_change" { 2 } else { 1 } {
            let answer = tap_clear(&folder).await;
            assert_eq!(answer["state"], state, "{answer}");
            assert!(answer["capture"].is_null());
        }
        phone.at().on_lift = None;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn taps_opens_once_and_reads_the_result_without_a_picture() {
    for names in [ENGLISH, KOREAN] {
        let (phone, folder) = (Fake::new(), Folder::new());
        if names == ENGLISH {
            phone.at().front = Front::Home;
        }
        let _keeping = keep(&folder, &phone, LONG).await;
        let mut page = keypad(names);
        page.has_ids = true;
        page.elements.push(RawElement {
            // As with the display in common::elements, the identifier
            // carries the number and the element has no name.
            identifier: Some("StandardInputView;value:6912".into()),
            frame: Some([10., 160., 200., 50.]),
            traits: Some(1 << 33),
            ..RawElement::default()
        });
        phone.at().tree = Some(page);
        let out = run(
            &folder,
            &[
                "taps",
                "--open",
                "Calculator",
                "1",
                "2",
                "3",
                "4",
                "+",
                "5",
                "6",
                "7",
                "8",
                "=",
                "--read",
                "--timing",
                "--json",
            ],
        )
        .await;
        let answer: Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", text(&out.stderr)));
        assert!(out.status.success(), "{answer}");
        assert_eq!(answer["done"], 11, "{answer}");
        assert_eq!(answer["outcome"], "sent");
        let calls = answer["calls"].as_array().unwrap();
        assert_eq!(
            calls
                .iter()
                .filter(|c| c["call"] == "read elements")
                .count(),
            2
        );
        assert!(
            answer["screen"].as_str().unwrap().contains("6912"),
            "{answer}"
        );
        assert_eq!(phone.at().captures, 0);
        assert_eq!(phone.at().trees, 2, "one keypad and one result");
        assert_eq!(phone.at().launched, [CALC]);
        assert_eq!(phone.at().lists, 0);
        assert_eq!(
            tapped(&phone),
            [
                (3, 0),
                (3, 1),
                (3, 2),
                (2, 0),
                (3, 3),
                (2, 1),
                (2, 2),
                (1, 0),
                (1, 1),
                (4, 3)
            ]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn taps_never_prints_a_different_apps_result_under_calculators_name() {
    let (phone, folder) = (Fake::new(), Folder::new());
    folder.protect(false, &[BANK]);
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(keypad(ENGLISH));
    phone.at().edit_tree = Some(Box::new(|n, tree| {
        if n == 2 {
            tree.has_ids = true;
            tree.app_name = Some("Private Bank".into());
            tree.elements[0].name = Some("Private balance".into());
        }
    }));
    let out = run(
        &folder,
        &["taps", "--open", "Calculator", "7", "--read", "--json"],
    )
    .await;
    for stream in [&out.stdout, &out.stderr] {
        assert!(!text(stream).contains("Private"));
    }
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(answer["done"], 2);
    assert!(answer["screen"].is_null());
    assert_eq!(answer["reason"]["code"], "result_layout_changed");
    assert_eq!((phone.taps(), phone.at().trees), (1, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn taps_validates_the_whole_command_before_opening() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    for tail in [
        vec![],
        vec![" "],
        vec!["7"; 20],
        vec!["7", "--image", "-", "--read"],
    ] {
        let args = [&["taps", "--open", "Calculator"][..], &tail].concat();
        let out = run(&folder, &args).await;
        assert!(!out.status.success(), "{args:?}");
    }
    assert!(phone.at().launched.is_empty());
    assert_eq!(phone.taps(), 0);
}

async fn calc(folder: &Folder, values: &[&str]) -> (serde_json::Value, Option<i32>) {
    let out = run(folder, &[&["do", "calc"], values, &["--json"]].concat()).await;
    let sum = format!("\"{}\"", values.concat());
    assert!(!text(&out.stdout).contains(&sum), "{values:?}");
    let answer = serde_json::from_slice(&out.stdout);
    (answer.unwrap_or_default(), out.status.code())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_calculator_finds_its_keys_by_their_names() {
    for names in [ENGLISH, KOREAN] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        // Count the required reads independently of delayed redraws.
        phone.at().reacts = false;
        phone.at().tree = Some(keypad(names));
        let (answer, code) = calc(&folder, &["12+3"]).await;
        assert_eq!(code, Some(0), "{answer}");
        assert_eq!(
            (&answer["outcome"], &answer["done"]),
            (&"sent".into(), &6.into())
        );
        // No frame dates are available. Only the initial keypad and the
        // final layout check need a reading, even for different keys.
        assert_eq!(phone.at().trees, 2);
        assert_eq!(phone.at().orientation_requests, 1);
        // Clear, 1, 2, +, 3 and =.
        let wanted = [(0, 1), (3, 0), (3, 1), (3, 3), (3, 2), (4, 3)];
        assert_eq!(tapped(&phone), wanted);
        let check = run(&folder, &["preset", "check", "calc"]).await;
        let said = text(&check.stdout);
        assert!(check.status.success(), "{said}");
        let clear = format!("clear: button \"{}\"", names[0][1]);
        assert!(
            said.contains(&clear) && said.contains("7: key \"7\""),
            "{said}"
        );
        assert_eq!(phone.taps(), wanted.len(), "a check presses nothing");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_key_that_clears_may_change_its_name() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let mut names = ENGLISH;
    names[0][1] = "Clear";
    phone.at().tree = Some(keypad(names));
    let turning = phone.clone();
    tokio::spawn(async move {
        while turning.taps() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        turning.at().tree = Some(keypad(ENGLISH));
    });
    let (answer, code) = calc(&folder, &["7"]).await;
    assert_eq!(code, Some(0), "{answer}");
    assert_eq!(tapped(&phone), [(0, 1), (0, 1), (1, 0), (4, 3)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_pressed_unless_every_key_is_there_once() {
    let change = |change: &dyn Fn(&mut RawTree)| {
        let mut page = keypad(ENGLISH);
        change(&mut page);
        page
    };
    let more = |name: &str, traits: u64| RawElement {
        name: Some(name.into()),
        frame: Some([0.0, 100.0, 80.0, 80.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    let pages = [
        (
            "not there",
            change(&|page| page.elements.iter_mut().for_each(|key| key.name = None)),
        ),
        (
            "= is not there",
            change(&|page| page.elements[19].name = Some("Enter".into())),
        ),
        (
            "7 is not there",
            change(&|page| page.elements[4].traits = Some(TEXT)),
        ),
        (
            "+ is there 2 times",
            change(&|page| page.elements.push(more("Plus", KEY))),
        ),
        (
            "clear is there 2 times",
            change(&|page| page.elements.push(more("Clear", BUTTON))),
        ),
        ("did not arrive", change(&|page| page.has_gaps = true)),
    ];
    // Together, because each waits for the keys for a while.
    let looks = pages.map(|(why, page)| async move {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        phone.at().tree = Some(page);
        let (answer, code) = calc(&folder, &["1+1"]).await;
        assert_eq!(code, Some(3), "{why}: {answer}");
        assert_eq!(answer["outcome"], "not_sent", "{why}");
        assert_eq!(
            answer["reason"]["code"], "screen_differs",
            "{why}: {answer}"
        );
        let message = answer["reason"]["message"].as_str().unwrap();
        assert!(message.contains(why), "{why}: {message}");
        let out = run(&folder, &["preset", "check", "calc"]).await;
        assert_eq!(out.status.code(), Some(1), "{why}");
        assert!(text(&out.stdout).contains(why), "{why}");
        assert_eq!(phone.taps(), 0, "{why}");
    });
    futures_util::future::join_all(looks).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_goes_out_for_a_wrong_value_or_in_another_app() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(keypad(ENGLISH));
    for values in [&["secret"][..], &[], &["1", "2"], &["1+1+1+1+1+1+1+1+1+1"]] {
        let out = run(&folder, &[&["do", "calc"], values].concat()).await;
        assert_eq!(out.status.code(), Some(1), "{values:?}");
        assert!(!text(&out.stderr).contains("secret"));
    }
    assert!(phone.at().launched.is_empty(), "found before it was opened");
    // Another app with the same keys. Check does not open the Calculator.
    phone.at().front = Front::App("com.example.notes".into());
    let out = run(&folder, &["preset", "check", "calc"]).await;
    assert_eq!(out.status.code(), Some(1));
    let said = text(&out.stdout);
    assert!(
        said.contains("another app") && !said.contains("Equals"),
        "{said}"
    );
    folder.rules(true);
    let out = run(&folder, &["do", "calc", "1+1"]).await;
    assert_eq!(out.status.code(), Some(3));
    assert_eq!((phone.taps(), phone.at().launched.len()), (0, 0));
}

/// Changes the pretend iPhone as soon as it got this many taps.
fn after(phone: &Fake, taps: usize, change: impl FnOnce(&Fake) + Send + 'static) {
    let phone = phone.clone();
    tokio::spawn(async move {
        while phone.taps() < taps {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        change(&phone);
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_unknown_when_the_keys_are_not_in_their_places_afterwards() {
    let gone: fn(&mut RawTree) = |page| page.elements.truncate(4);
    let moved: fn(&mut RawTree) = |page| {
        let keys = page.elements.iter_mut();
        keys.for_each(|key| key.frame = key.frame.map(|[x, y, w, h]| [x, y - 100.0, w, h]));
    };
    let turned: fn(&mut RawTree) = |page| page.elements.swap(12, 13);
    for change in [gone, moved, turned] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        phone.at().tree = Some(keypad(ENGLISH));
        // A silent move is only visible in the final position check.
        after(&phone, 4, move |phone| {
            let mut page = keypad(ENGLISH);
            let frames: Vec<_> = page.elements.iter().map(|key| key.frame).collect();
            change(&mut page);
            // Two keys that changed places, and not only their order in the list.
            if page.elements.len() == frames.len() && page.elements[12].name != Some("1".into()) {
                page.elements[12].frame = frames[12];
                page.elements[13].frame = frames[13];
            }
            phone.at().tree = Some(page);
        });
        let (answer, code) = calc(&folder, &["12"]).await;
        assert_eq!(code, Some(4), "{answer}");
        assert_eq!(answer["outcome"], "unknown");
        assert_eq!(answer["reason"]["code"], "screen_differs", "{answer}");
        assert_eq!(phone.taps(), 4);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_when_another_app_comes() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(keypad(ENGLISH));
    after(&phone, 2, |phone| {
        phone.at().front = Front::App("com.example.notes".into());
    });
    let (answer, code) = calc(&folder, &["1+1+1+1+1+1"]).await;
    assert!(matches!(code, Some(4 | 5)), "{answer}");
    let most = 2 + orchardhand::control::Limits::default().quick_taps;
    assert!(phone.taps() <= most, "{} taps", phone.taps());
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_unknown_when_another_app_comes_after_the_last_key() {
    for other in ["com.example.notes", BANK] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        phone.at().tree = Some(keypad(ENGLISH));
        // The last question says Calculator, and then the other app has the same keys.
        after(&phone, 4, move |phone| {
            phone.at().front_after_tree = Some(Front::App(other.into()));
        });
        let (answer, code) = calc(&folder, &["12"]).await;
        assert_eq!(code, Some(4), "{answer}");
        assert_eq!(answer["outcome"], "unknown", "{answer}");
        assert_eq!(phone.taps(), 4);
        assert!(!answer.to_string().contains(other), "{answer}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_pressed_when_something_is_over_a_key() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let mut page = keypad(ENGLISH);
    page.elements.push(RawElement {
        name: Some("Something".into()),
        frame: Some([200.0, 600.0, 80.0, 80.0]),
        traits: Some(BUTTON),
        ..RawElement::default()
    });
    phone.at().tree = Some(page);
    let (answer, code) = calc(&folder, &["12+3"]).await;
    assert_eq!(code, Some(3), "{answer}");
    assert_eq!(answer["reason"]["code"], "overlapped", "{answer}");
    assert_eq!(phone.taps(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_does_not_become_a_built_in_preset() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let calc = include_str!("../src/cli/presets/calc.json");
    std::fs::create_dir(folder.0.join("presets")).unwrap();
    std::fs::write(folder.0.join("presets/mine.json"), calc).unwrap();
    let list = text(&run(&folder, &["preset", "list"]).await.stdout);
    assert!(list.contains("mine  damaged"), "{list}");
    for command in [
        &["do", "mine", "1"][..],
        &["preset", "show", "mine"],
        &["preset", "remove", "calc"],
    ] {
        let out = run(&folder, command).await;
        assert_eq!(out.status.code(), Some(1), "{command:?}");
    }
    assert!(phone.at().launched.is_empty());
    assert_eq!(phone.taps(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn damaged_names_stop_only_what_needs_them() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let file = folder.0.join("aliases.json");
    std::fs::write(&file, "{\"a\"").unwrap();
    let out = run(&folder, &["open", "calculator"]).await;
    let why = text(&out.stderr);
    assert!(
        why.contains(file.to_str().unwrap()) && why.contains("delete it"),
        "{why}"
    );
    assert!(run(&folder, &["open", CALC]).await.status.success());
    for command in [
        &["home"][..],
        &["key", "volume-up"],
        &["key", "lock"],
        &["lock"],
    ] {
        phone.at().front = Front::Home;
        let out = run(&folder, command).await;
        assert!(out.status.success(), "{command:?}: {}", text(&out.stderr));
    }
    let add = run(&folder, &["alias", "add", "b", BANK]).await;
    assert_eq!(add.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"a\"");
}

#[tokio::test(flavor = "multi_thread")]
async fn names_added_at_the_same_time_are_all_kept() {
    let folder = Folder::new();
    let adding: Vec<_> = (0..24)
        .map(|n| {
            let mut command = common::ohand(&folder);
            command.args(["alias", "add", &format!("name{n}"), BANK]);
            command.stdout(std::process::Stdio::null()).spawn().unwrap()
        })
        .collect();
    // Nobody reads half a file meanwhile.
    for _ in 0..5 {
        let list = run(&folder, &["alias", "list"]).await;
        assert!(list.status.success(), "{}", text(&list.stderr));
    }
    for mut one in adding {
        assert!(one.wait().unwrap().success());
    }
    let list = text(&run(&folder, &["alias", "list"]).await.stdout);
    assert_eq!(list.lines().filter(|line| line.contains(BANK)).count(), 24);
    let left = std::fs::read_dir(&folder.0).unwrap();
    let left = left.filter(|f| f.as_ref().unwrap().path().extension() == Some("new".as_ref()));
    assert_eq!(left.count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_suspended_process_holds_up_no_command() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let add = ["alias", "add", "memo", "com.example.notes"];
    assert!(run(&folder, &add).await.status.success());
    let file = folder.0.join("aliases.json");
    let before = std::fs::read(&file).unwrap();

    let lock = folder.0.join("aliases.json.lock");
    let lock = std::fs::File::options().write(true).open(lock).unwrap();
    lock.lock().unwrap();
    let mut times = Vec::new();
    for (command, code) in [
        (&["open", "memo"][..], 0),
        (&["nothing"], 2),
        (&["alias", "list"], 0),
    ] {
        let began = std::time::Instant::now();
        assert_eq!(run(&folder, command).await.status.code(), Some(code));
        times.push(began.elapsed());
    }

    let began = std::time::Instant::now();
    let add = run(&folder, &["alias", "add", "b", BANK]).await;
    // This one waits, and the others did not.
    let waited = began.elapsed();
    assert!(
        times.iter().all(|took| *took < waited),
        "{times:?} {waited:?}"
    );
    let why = text(&add.stderr);
    assert_eq!(add.status.code(), Some(1), "{why}");
    assert!(
        why.contains("nothing was changed") && why.contains("fg"),
        "{why}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_killed_process_left_is_removed_with_the_next_change() {
    let folder = Folder::new();
    let left = folder.0.join("aliases.0123abcd.new");
    let others = ["aliases.mine.new", "calc.0123abcd.new", "aliases.json.bak"];
    let others = others.map(|name| folder.0.join(name));
    for file in others.iter().chain([&left]) {
        std::fs::write(file, "{").unwrap();
    }
    run(&folder, &["alias", "list"]).await;
    assert!(left.exists());
    let add = run(&folder, &["alias", "add", "b", BANK]).await;
    assert!(add.status.success(), "{}", text(&add.stderr));
    assert!(text(&add.stdout).contains("Agents that may see the screen can see this name"));
    assert!(!left.exists());
    assert!(others.iter().all(|file| file.exists()));
}

#[tokio::test(flavor = "multi_thread")]
async fn aliases_stand_for_apps_and_commands() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    assert!(run(&folder, &["open", "계산기"]).await.status.success());
    // A built-in name always stands for the same app.
    let add = ["alias", "add", "계산기", "com.example.notes"];
    assert_eq!(run(&folder, &add).await.status.code(), Some(1));
    let add = ["alias", "add", "memo", "com.example.notes"];
    assert!(run(&folder, &add).await.status.success());
    assert!(run(&folder, &["open", "memo"]).await.status.success());
    assert_eq!(phone.at().launched, [CALC, "com.example.notes"]);

    let add = ["alias", "add", "notes", "open 계산기", "--command"];
    assert!(run(&folder, &add).await.status.success());
    let out = run(&folder, &["notes", "--json"]).await;
    assert!(out.status.success() && text(&out.stdout).starts_with('{'));
    assert_eq!(phone.at().launched.len(), 3);
    let out = run(&folder, &["nothing"]).await;
    assert_eq!(out.status.code(), Some(2));
    assert!(
        run(&folder, &["alias", "remove", "notes"])
            .await
            .status
            .success()
    );
    assert_eq!(run(&folder, &["notes"]).await.status.code(), Some(2));
    // An alias does not get around the owner's rules.
    let add = ["alias", "add", "b", BANK];
    assert!(run(&folder, &add).await.status.success());
    let out = run(&folder, &["open", "b"]).await;
    assert!(text(&out.stdout).contains("protected"));
}

/// Stands between the command and the process that has the iPhone. Right after so many
/// requests were answered, and before the command hears the answer, the owner takes control
/// and returns it. Gives how many requests came.
async fn owner_steps_in_after(
    requests: usize,
    (folder, own): (PathBuf, PathBuf),
    address: Value,
    came: Arc<AtomicUsize>,
) {
    let mut listener = wire::Listener::open(&folder).unwrap();
    loop {
        let mut client = listener.accept().await.unwrap();
        // The first one only looked whether anybody listens.
        let Ok((mut asked, _)) = wire::receive::<Value>(&mut client).await else {
            continue;
        };
        let is_work = asked.get("work").is_some();
        if is_work {
            asked["work"]["address"] = address.clone();
        }
        let mut keeper = wire::connect(&own).await.unwrap();
        wire::send(&mut keeper, &asked, &[]).await.unwrap();
        while let Ok((said, attachment)) = wire::receive::<Value>(&mut keeper).await {
            if is_work
                && said.get("done").is_some()
                && came.fetch_add(1, Ordering::SeqCst) + 1 == requests
            {
                let mut state = State::default();
                state.take();
                state.give();
                // First where the command looks.
                common::write_state(&folder, &state);
                common::write_state(&own, &state);
            }
            if wire::send(&mut client, &said, &attachment).await.is_err() {
                break;
            }
        }
    }
}

/// The page, the command, and after how many requests the owner had control. Gives the
/// answer, how many requests came, and the taps.
async fn with_the_owner(page: RawTree, command: &[&str], requests: usize) -> (Value, usize, usize) {
    let (phone, folder, own) = (Fake::new(), Folder::new(), Folder::new());
    let _keeping = keep(&own, &phone, LONG).await;
    save(&folder);
    phone.at().tree = Some(page);
    let steps = ["7", "8"].map(|key| format!("tap --type key --name {key}"));
    std::fs::create_dir(folder.0.join("presets")).unwrap();
    std::fs::write(
        folder.0.join("presets/two.json"),
        json!({ "version": 1, "app": CALC, "steps": steps }).to_string(),
    )
    .unwrap();
    let came = Arc::new(AtomicUsize::new(0));
    let between = tokio::spawn(owner_steps_in_after(
        requests,
        (folder.0.clone(), own.0.clone()),
        json!(save(&own)),
        came.clone(),
    ));
    // Not before it listens, or the command starts a process of its own.
    while wire::connect(&folder.0).await.is_err() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let out = run(&folder, &[command, &["--json"]].concat()).await;
    between.abort();
    let answer = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"));
    (answer, came.load(Ordering::SeqCst), phone.taps())
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_goes_on_after_the_owner_had_control_between_two_requests() {
    let mut full = ENGLISH;
    full[0][1] = "Clear";
    let calc = &["do", "calc", "12"][..];
    let two = &["do", "two"][..];
    // Together, because each has an iPhone of its own.
    let stopped = [
        // After it was opened.
        (keypad(ENGLISH), calc, 1, 0),
        // After looking for the keys, and after a press of the key that clears.
        (keypad(full), calc, 3, 0),
        (keypad(full), calc, 4, 1),
        // Opened, read and tapped.
        (keypad(ENGLISH), two, 1, 0),
        (keypad(ENGLISH), two, 2, 0),
        (keypad(ENGLISH), two, 3, 1),
    ]
    .map(|(page, command, requests, taps)| async move {
        let what = format!("{command:?} after {requests}");
        let (answer, came, tapped) = with_the_owner(page, command, requests).await;
        assert_eq!(answer["reason"]["code"], "taken_over", "{what}: {answer}");
        let why = answer["reason"]["message"].as_str().unwrap();
        assert!(why.contains("after this was asked for"), "{what}: {why}");
        let outcome = if taps > 0 { "partial" } else { "not_sent" };
        assert_eq!(answer["outcome"], outcome, "{what}: {answer}");
        // The one that was refused is the last one.
        assert_eq!((came, tapped), (requests + 1, taps), "{what}");
    });
    // The owner does not step in, so all of this works through the one in between.
    let done = [(calc, 4), (two, 2)].map(|(command, taps)| async move {
        let (answer, _, tapped) = with_the_owner(keypad(ENGLISH), command, 0).await;
        assert_eq!(
            (&answer["outcome"], tapped),
            (&"sent".into(), taps),
            "{answer}"
        );
    });
    tokio::join!(
        futures_util::future::join_all(stopped),
        futures_util::future::join_all(done),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_that_an_app_was_protected_while_a_key_is_pressed_and_after_the_last() {
    /// Long after the rules are read again, but not too long for the iPhone.
    const SLOW: Duration = Duration::from_millis(1500);
    // Another app than the one with the keys, and that one itself.
    for (taps, protected, expected) in [
        (2, "com.example.more", "protected another app meanwhile"),
        (4, "com.example.more", "protected another app meanwhile"),
        (2, CALC, "protected an app that this uses"),
        (4, CALC, "protected an app that this uses"),
    ] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        phone.at().tree = Some(keypad(ENGLISH));
        let dir = folder.0.clone();
        let mut lifts = 0;
        phone.at().on_lift = Some(Box::new(move |phone| {
            lifts += 1;
            if lifts == taps {
                // Lifting the finger takes long, or the look after the last key does.
                match taps {
                    2 => phone.touch_time = SLOW,
                    _ => phone.tree_time = SLOW,
                }
                let mut state = State::default();
                state.protected = [BANK, protected].map(String::from).into();
                common::write_state(&dir, &state);
            }
        }));
        let (answer, _) = calc(&folder, &["12"]).await;
        // Nobody asked any more what was in front after that tap.
        assert_eq!(answer["outcome"], "unknown", "{answer}");
        assert_eq!(answer["reason"]["code"], "protected", "{answer}");
        let why = answer["reason"]["message"].as_str().unwrap();
        assert!(why.contains(expected), "{why}");
        assert_eq!(phone.taps(), taps, "{answer}");
        assert!(taps == 4 || answer["done"] == 1, "{answer}");
        assert!(!phone.is_held());
    }
}

fn display(number: &str) -> RawTree {
    let mut page = keypad(ENGLISH);
    page.has_ids = true;
    page.elements.push(RawElement {
        name: Some(String::new()),
        identifier: Some(format!("StandardInputView;value:{number}")),
        frame: Some([10.0, 135.0, 380.0, 90.0]),
        traits: Some(1 << 33),
        ..RawElement::default()
    });
    page
}

#[tokio::test(flavor = "multi_thread")]
async fn status_checks_the_display_after_one_seven_and_never_clears() {
    use orchardhand::cli::{
        answer::{Ending, Request},
        rules::Rules,
        session::Session,
    };
    use orchardhand::control::{Limits, tree::Unread};

    for (case, expected, taps) in [
        ("empty", Ending::Sent, 1),
        ("already seven", Ending::NotSent, 0),
        ("in progress", Ending::NotSent, 0),
        ("expression", Ending::NotSent, 0),
        ("marked operator", Ending::NotSent, 0),
        ("two displays", Ending::NotSent, 0),
        ("over the key", Ending::NotSent, 0),
        ("no display", Ending::NotSent, 0),
        ("covered", Ending::NotSent, 0),
        ("protected", Ending::NotSent, 0),
        ("another app", Ending::NotSent, 0),
        ("unchanged", Ending::Unknown, 1),
        ("wrong result", Ending::Unknown, 1),
        ("incomplete", Ending::Unknown, 1),
        ("lost", Ending::Unknown, 1),
        ("left", Ending::Unknown, 1),
        ("covered after tap", Ending::Unknown, 1),
        ("second display after tap", Ending::Unknown, 1),
    ] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let mut page = display("0");
        phone.at().front = Front::App(CALC.into());
        match case {
            "already seven" => page = display("7"),
            "in progress" => page.elements[1].name = Some("Clear".into()),
            "expression" => page.elements.push(RawElement {
                name: Some("1 +".into()),
                traits: Some(TEXT),
                ..RawElement::default()
            }),
            "marked operator" => page.elements[7].traits = Some(KEY | 1 << 2),
            "two displays" => page.elements.push(page.elements.last().unwrap().clone()),
            "over the key" => page.elements[0].frame = page.elements[4].frame,
            "no display" => page.has_ids = false,
            "covered" => page.app_name = Some(" ".into()),
            "protected" => folder.protect(false, &[CALC]),
            "another app" => phone.at().front = Front::App(common::APP.into()),
            _ => {}
        }
        phone.at().tree = Some(page);
        phone.at().on_lift = Some(Box::new(move |p| {
            let mut next = display("7");
            next.elements[1].name = Some("Clear".into());
            match case {
                "unchanged" => return,
                "wrong result" => next = display("8"),
                "incomplete" => next.has_ids = false,
                "lost" => p.no_tree = Some(Unread::Disconnected("lost".into())),
                "left" => p.front = Front::App(common::APP.into()),
                "covered after tap" => next.app_name = Some(" ".into()),
                "second display after tap" => {
                    next.elements.push(next.elements.last().unwrap().clone())
                }
                _ => {}
            }
            p.tree = Some(next);
        }));
        let rules = Rules::in_folder(folder.0.clone());
        let mut session = Session::start(phone.clone(), Limits::default(), rules);
        let answer = session.handle(&Request::TrySeven, &|_| {}).await;
        assert_eq!(answer.outcome, expected, "{case} {:?}", answer.reason);
        assert_eq!(
            answer.calculator_changed == Some(true),
            case == "empty",
            "{case}"
        );
        assert_eq!(tapped(&phone), vec![(1, 0); taps], "{case}");
        if taps == 1 {
            assert!(phone.at().trees <= 2, "{case}");
        }
        assert!(answer.text.is_none() && answer.png.is_none());
        assert_eq!(phone.at().captures, 0, "{case}");
        assert_eq!(phone.at().keys, 0, "{case}");
        assert!(phone.at().buttons.is_empty());
        assert!(phone.at().launched.is_empty());
        session.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn timed_open_by_capitalized_name() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().others.push("Calculator".into());
    phone.at().list_time = Duration::from_secs(2);
    let out = run(&folder, &["open", "Calculator", "--json"]).await;
    assert!(out.status.success(), "{}", text(&out.stdout));
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    println!(
        "open Calculator: lists={}, timing={}",
        phone.at().lists,
        answer["timing"]
    );
    assert_eq!(phone.at().launched, [CALC]);
    assert_eq!(phone.at().lists, 0);
}
