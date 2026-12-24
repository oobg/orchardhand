//! Aliases and presets, as real commands against a pretend iPhone.

mod common;

use std::time::Duration;

use common::{BANK, Fake, Folder, keep, run, text};
use orchardhand::control::{Front, Touch};

const LONG: Duration = Duration::from_secs(600);
const CALC: &str = "com.apple.calculator";
const COLUMNS: [f64; 4] = [0.146, 0.382, 0.617, 0.853];
const ROWS: [f64; 5] = [0.4526, 0.5602, 0.6677, 0.7748, 0.8824];

/// A keypad on which every button looks different, moved down by `shift` pixels.
/// `clear` changes the label of the button that clears.
fn keypad(width: usize, height: usize, shift: usize, clear: bool) -> Vec<u8> {
    draw(width, height, shift as f64 / height as f64, clear)
}

fn keypad_at(width: usize, height: usize, shift: f64) -> Vec<u8> {
    draw(width, height, shift, false)
}

fn draw(width: usize, height: usize, shift: f64, clear: bool) -> Vec<u8> {
    let mut data = vec![0; width * height * 3];
    let mut fill = |x: usize, y: usize, size: usize, value: u8| {
        for y in y..(y + size).min(height) {
            let line = y * width * 3;
            data[line + x.min(width) * 3..line + (x + size).min(width) * 3].fill(value);
        }
    };
    for (row, y) in ROWS.iter().enumerate() {
        for (column, x) in COLUMNS.iter().enumerate() {
            let (left, top) = (
                (x * width as f64) as usize - 50,
                ((y + shift) * height as f64) as usize - 50,
            );
            fill(left, top, 100, 60);
            // The bits of the number are its label.
            let mut label = row * 4 + column + 1;
            if clear && label == 2 {
                label = 31;
            }
            for bit in (0..5).filter(|bit| label >> bit & 1 == 1) {
                fill(left + 15 + bit % 3 * 25, top + 20 + bit / 3 * 35, 20, 250);
            }
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
    png
}

fn screen() -> Vec<u8> {
    keypad(600, 1300, 0, false)
}

async fn measure(folder: &Folder) {
    let marked = folder.0.join("marked.png");
    let args = [
        "preset",
        "measure",
        "calc",
        "--image",
        marked.to_str().unwrap(),
    ];
    let out = run(folder, &args).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_ne!(std::fs::read(marked).unwrap(), screen());
}

async fn accept(folder: &Folder) {
    let out = run(folder, &["preset", "measure", "calc", "--accept"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_calculator_is_measured_once_and_then_pressed() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().picture = screen();
    let sum = ["do", "calc", "12+3", "--json"];
    for prepare in [0, 1] {
        if prepare == 1 {
            // Nobody has looked at the marks yet.
            measure(&folder).await;
        }
        let out = run(&folder, &sum).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stderr).contains("not measured"));
    }
    assert_eq!(phone.taps(), 0, "measuring presses nothing");
    accept(&folder).await;
    let check = run(&folder, &["preset", "check", "calc"]).await;
    assert!(check.status.success(), "{}", text(&check.stdout));

    // The label of the clear button may change.
    phone.at().picture = keypad(600, 1300, 0, true);
    let out = run(&folder, &sum).await;
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (&answer["outcome"], &answer["done"]),
        (&"sent".into(), &7.into())
    );
    assert_eq!(answer["unchecked"][0], "text size");
    assert!(!text(&out.stdout).contains("12+3"));
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let pressed: Vec<(usize, usize)> = phone
        .at()
        .touches
        .iter()
        .filter_map(|touch| match touch {
            Touch::Down(at) => Some((
                ROWS.iter().position(|y| near(*y, at.y())).unwrap(),
                COLUMNS.iter().position(|x| near(*x, at.x())).unwrap(),
            )),
            _ => None,
        })
        .collect();
    // Clear twice, 1, 2, +, 3 and =.
    let wanted = [(0, 1), (0, 1), (3, 0), (3, 1), (3, 3), (3, 2), (4, 3)];
    assert_eq!(pressed, wanted);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_pressed_when_the_screen_differs_or_the_value_is_wrong() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().picture = screen();
    measure(&folder).await;
    accept(&folder).await;
    for (what, picture) in [
        ("moved", keypad(600, 1300, 30, false)),
        ("larger", keypad(700, 1500, 0, false)),
        ("turned", keypad(1300, 600, 0, false)),
    ] {
        phone.at().picture = picture;
        let out = run(&folder, &["do", "calc", "1+1"]).await;
        assert_eq!(out.status.code(), Some(3), "{what}");
        assert!(text(&out.stdout).contains("screen_differs"), "{what}");
        let out = run(&folder, &["preset", "check", "calc"]).await;
        assert_eq!(out.status.code(), Some(1), "{what}");
    }
    phone.at().picture = screen();
    let launched = phone.at().launched.len();
    for values in [&["secret"][..], &[], &["1", "2"], &["1+1+1+1+1+1+1+1+1+1"]] {
        let out = run(&folder, &[&["do", "calc"], values].concat()).await;
        assert_eq!(out.status.code(), Some(1), "{values:?}");
        assert!(!text(&out.stderr).contains("secret"));
    }
    assert_eq!(
        phone.at().launched.len(),
        launched,
        "found before the app was opened"
    );
    // Check does not open the app.
    phone.at().front = Front::Home;
    let out = run(&folder, &["preset", "check", "calc"]).await;
    assert!(text(&out.stdout).contains("another app"));
    folder.rules(true);
    let out = run(&folder, &["do", "calc", "1+1"]).await;
    assert_eq!(out.status.code(), Some(3));
    assert_eq!((phone.taps(), phone.at().launched.len()), (0, launched));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preset_is_made_from_steps_and_cannot_open_a_protected_app() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let steps = folder.0.join("steps.txt");
    let save = |name: &'static str, text: String| {
        std::fs::write(&steps, text).unwrap();
        let file = steps.to_str().unwrap().to_owned();
        let folder = &folder;
        async move { run(folder, &["preset", "save", name, &file]).await }
    };
    let good = format!("open {BANK}\ntap 0.5 0.5\nwait 0.1\ntap 0.5 0.5\n");
    let out = save("mine", good.clone()).await;
    assert!(
        text(&out.stdout).contains("press place1"),
        "{}",
        text(&out.stderr)
    );
    for (name, steps) in [
        ("mine", good.clone()),
        ("../x", good.clone()),
        ("other", "tap 0.5 0.5".into()),
        ("other", format!("open {BANK}\ntype hi --keyboard english")),
        ("other", format!("open {BANK}\nwait 1")),
        ("other", format!("open {BANK}\ntap 0.5 0.5\nswipe up")),
        ("other", format!("open {BANK}\ntap 0.5 0.5\nhome")),
        ("other", format!("open {BANK}\ntap 0.5 0.5\nopen {CALC}")),
        ("other", format!("open {BANK}\ntap 0.5 0.5 --hold 1")),
        ("other", r#"{"version":1,"shell":"ls"}"#.into()),
    ] {
        let out = save(name, steps).await;
        assert_eq!(out.status.code(), Some(1), "{name}");
    }
    let marked = folder.0.join("marked.png");
    let args = [
        "preset",
        "measure",
        "mine",
        "--image",
        marked.to_str().unwrap(),
    ];
    let out = run(&folder, &args).await;
    assert!(text(&out.stdout).contains("protected"));
    assert!(phone.at().launched.is_empty() && !marked.exists());

    let list = text(&run(&folder, &["preset", "list"]).await.stdout);
    assert!(list.contains("mine") && list.contains("calc"));
    assert!(
        run(&folder, &["preset", "remove", "mine"])
            .await
            .status
            .success()
    );
    assert!(
        !run(&folder, &["preset", "remove", "calc"])
            .await
            .status
            .success()
    );
}

/// Saving checks a preset, but its file can be changed afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_preset_file_with_any_other_step_is_refused_when_read() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().picture = screen();
    measure(&folder).await;
    accept(&folder).await;

    let calc: serde_json::Value =
        serde_json::from_str(include_str!("../src/cli/presets/calc.json")).unwrap();
    std::fs::create_dir_all(folder.0.join("presets")).unwrap();
    let write = |preset: &serde_json::Value| {
        std::fs::write(folder.0.join("presets/calc.json"), preset.to_string()).unwrap();
    };
    let before = (phone.taps(), phone.at().launched.len());
    let others = [
        "type hi",
        "type hi --keyboard english",
        "key return",
        "swipe up",
        "swipe 0.5 0.8 0.5 0.2",
        "tap 0.5 0.5",
        "tap 0.5 0.5 --hold 1",
        "press 1 --hold 1",
        "press 1 --double",
        "open com.apple.mobilephone",
        "home",
        "back",
        "recents",
        "screen",
        "run steps.txt",
        "do calc 1+1",
        "send",
        "pay",
        "Press 1",
        " press 1",
        "wait -1",
        "wait 61",
        "wait NaN",
        "",
    ];
    for other in others {
        // At the end, so that a preset checked step by step would press first.
        let mut changed = calc.clone();
        changed["steps"].as_array_mut().unwrap().push(other.into());
        write(&changed);
        for args in [
            &["do", "calc", "12+3"][..],
            &["preset", "check", "calc"],
            &["preset", "measure", "calc", "--accept"],
        ] {
            let out = run(&folder, args).await;
            assert_eq!(out.status.code(), Some(1), "{other:?} in {args:?}");
            let why = text(&out.stderr) + &text(&out.stdout);
            assert!(
                why.contains("not known") || why.contains("no place"),
                "{other:?} in {args:?}: {why}"
            );
        }
    }
    assert_eq!((phone.taps(), phone.at().launched.len()), before);

    // The same file without the extra step does run.
    write(&calc);
    let out = run(&folder, &["do", "calc", "12+3"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(phone.taps(), before.0 + 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn aliases_stand_for_apps_and_commands() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    assert!(run(&folder, &["open", "계산기"]).await.status.success());
    let add = ["alias", "add", "계산기", "com.example.notes"];
    assert!(run(&folder, &add).await.status.success());
    assert!(run(&folder, &["open", "계산기"]).await.status.success());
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

#[tokio::test(flavor = "multi_thread")]
async fn other_screen_sizes_are_measured_on_their_own() {
    // An old small screen, a common one and a large one. The keys are 5% higher
    // than on the iPhone that the preset comes from.
    for (width, height) in [(750, 1334), (1206, 2622), (1320, 2868)] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        let picture = keypad_at(width, height, -0.05);
        phone.at().picture = picture;
        let marked = folder.0.join("marked.png");
        let mut args: Vec<String> = ["preset", "measure", "calc", "--image"]
            .map(String::from)
            .to_vec();
        args.push(marked.to_str().unwrap().into());
        let names = [
            ["", "clear", "%", "/"],
            ["7", "8", "9", "*"],
            ["4", "5", "6", "-"],
            ["1", "2", "3", "+"],
            ["", "0", ".", "="],
        ];
        for (row, y) in names.iter().zip(ROWS) {
            for (name, x) in row.iter().zip(COLUMNS).filter(|(name, _)| !name.is_empty()) {
                args.extend(["--at".into(), format!("{name}={x},{}", y - 0.05)]);
            }
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = run(&folder, &args).await;
        assert!(out.status.success(), "{width}: {}", text(&out.stderr));
        accept(&folder).await;
        let out = run(&folder, &["do", "calc", "7"]).await;
        assert!(out.status.success(), "{width}: {}", text(&out.stdout));
        let touches = phone.at().touches.clone();
        let last = |back: usize| {
            let downs: Vec<_> = touches
                .iter()
                .filter_map(|t| match t {
                    Touch::Down(at) => Some((at.x(), at.y())),
                    _ => None,
                })
                .collect();
            downs[downs.len() - 1 - back]
        };
        for (at, wanted) in [
            (last(1), (COLUMNS[0], ROWS[1] - 0.05)),
            (last(0), (COLUMNS[3], ROWS[4] - 0.05)),
        ] {
            assert!((at.0 - wanted.0).abs() < 1e-9 && (at.1 - wanted.1).abs() < 1e-9);
        }
    }
}
