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

/// Gives the number of the picture.
async fn measure(folder: &Folder) -> String {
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
    number(&out)
}

fn number(measured: &std::process::Output) -> String {
    let said = text(&measured.stdout);
    let number = said.trim().rsplit(' ').next().unwrap();
    assert!(number.len() == 4 && number.parse::<u32>().is_ok(), "{said}");
    number.into()
}

async fn accept(folder: &Folder, number: &str) {
    let out = run(folder, &["preset", "measure", "calc", "--accept", number]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_calculator_is_measured_once_and_then_pressed() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().picture = screen();
    let sum = ["do", "calc", "12+3", "--json"];
    let mut numbers = Vec::new();
    for _ in 0..3 {
        let out = run(&folder, &sum).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stderr).contains("not measured"));
        // Nobody has looked at the marks yet.
        numbers.push(measure(&folder).await);
    }
    // Another program may have measured since somebody looked.
    assert_ne!(numbers[1], numbers[2]);
    let old = ["preset", "measure", "calc", "--accept", &numbers[1]];
    let out = run(&folder, &old).await;
    assert!(text(&out.stderr).contains("newest picture"));
    assert_eq!(run(&folder, &sum).await.status.code(), Some(1));
    assert_eq!(phone.taps(), 0, "measuring presses nothing");
    accept(&folder, &numbers[2]).await;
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
    let number = measure(&folder).await;
    accept(&folder, &number).await;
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

/// How places look tells large digits apart, but not Save and Delete.
#[tokio::test(flavor = "multi_thread")]
async fn only_built_in_presets_press_places() {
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
        &["preset", "measure", "mine", "--image", "x.png"],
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
        accept(&folder, &number(&out)).await;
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
