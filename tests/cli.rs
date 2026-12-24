//! The commands' own rules, against a pretend iPhone.

mod common;

use std::time::Duration;

use common::{APP, BANK, Fake, Folder, PNG, ohand, text};
use orchardhand::{
    cli::{
        answer::{
            Answer, Ending, Go, Key, Keyboard, Move, Noticed, Path, Press, Request, Wait, Way,
        },
        rules::Rules,
        session::Session,
    },
    control::{Button, Front, Limits, Touch},
};
use tokio::time::sleep;

fn start(phone: &Fake, folder: &Folder) -> Session {
    let rules = Rules::in_folder(folder.0.clone());
    Session::start(phone.clone(), Limits::default(), rules)
}

async fn ask(session: &mut Session, request: Request) -> Answer {
    session.handle(&request, &|_| {}).await
}

fn tap() -> Request {
    pressing(Press::Once)
}

fn pressing(press: Press) -> Request {
    Request::Tap {
        x: 0.5,
        y: 0.5,
        press,
        wait: Wait::Seen,
        capture: None,
        show: false,
    }
}

fn typing(text: &str) -> Request {
    Request::Type {
        text: text.into(),
        keyboard: Some(Keyboard::English),
        capture: None,
        show: false,
    }
}

fn open(app: &str) -> Request {
    Request::Open {
        app: app.into(),
        show: false,
    }
}

#[track_caller]
fn assert_refused(answer: &Answer, code: &str) {
    let got = answer.reason.as_ref().map(|w| w.code.as_str());
    assert_eq!((answer.outcome, got), (Ending::NotSent, Some(code)));
}

#[tokio::test(start_paused = true)]
async fn an_input_relies_on_the_last_picture() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    assert_refused(&ask(&mut session, tap()).await, "no_capture");

    let screen = ask(&mut session, Request::Screen).await;
    assert_eq!(screen.outcome, Ending::Ok);
    assert_eq!(screen.png.as_deref(), Some(PNG));
    assert_eq!(screen.app.as_deref(), Some(APP));
    // For more taps, `ohand` looks by itself if the screen is still the same.
    for n in 1..=3 {
        let answer = ask(&mut session, tap()).await;
        assert_eq!((answer.outcome, answer.png), (Ending::Sent, None));
        assert_eq!((phone.taps(), phone.at().captures), (n, n));
    }

    sleep(Duration::from_secs(61)).await;
    assert_refused(&ask(&mut session, tap()).await, "old_capture");
    ask(&mut session, Request::Screen).await;
    phone.at().front = Front::App("com.example.other".into());
    assert_refused(&ask(&mut session, tap()).await, "wrong_app");
    assert_eq!(phone.taps(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_second_tap_on_another_screen_is_refused() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    assert_eq!(ask(&mut session, tap()).await.outcome, Ending::Sent);
    phone.at().picture = [&PNG[..8], b"x", &PNG[8..]].concat();
    assert_refused(&ask(&mut session, tap()).await, "screen_changed");
    assert_eq!(phone.taps(), 1);
    // Once it was looked at, it is fine.
    ask(&mut session, Request::Screen).await;
    assert_eq!(ask(&mut session, tap()).await.outcome, Ending::Sent);
}

#[tokio::test(start_paused = true)]
async fn a_named_picture_has_to_be_the_last_one() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    let first = ask(&mut session, Request::Screen).await.capture;
    let second = ask(&mut session, Request::Screen).await.capture;
    assert_ne!(first, second);
    let with = |capture| Request::Swipe {
        path: Path::Way(Way::Up),
        capture,
        show: true,
    };
    assert_refused(&ask(&mut session, with(first)).await, "old_capture");
    let answer = ask(&mut session, with(second)).await;
    assert_eq!(answer.outcome, Ending::Sent);
    // The picture of the result counts for the next input.
    assert!(answer.png.is_some() && answer.capture.is_some());
    assert_eq!(ask(&mut session, tap()).await.outcome, Ending::Sent);
    // Moving a finger up shows what is further down.
    let touches = &phone.at().touches;
    let y = |t: &orchardhand::control::Touch| match t {
        orchardhand::control::Touch::Down(at)
        | orchardhand::control::Touch::Move(at)
        | orchardhand::control::Touch::Up(at) => at.y(),
    };
    assert!(y(&touches[0]) > y(&touches[5]));
}

#[tokio::test(start_paused = true)]
async fn a_picture_from_before_a_change_that_nobody_saw_is_used_up() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    assert_eq!(ask(&mut session, typing("hi")).await.outcome, Ending::Sent);
    assert_eq!(phone.at().keys, 2);
    assert_refused(&ask(&mut session, tap()).await, "no_capture");
}

#[tokio::test(start_paused = true)]
async fn protected_apps_are_neither_shown_nor_opened() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    for app in [BANK, "Bank"] {
        assert_refused(&ask(&mut session, open(app)).await, "protected");
    }
    assert!(phone.at().launched.is_empty());
    assert_eq!(ask(&mut session, open("Notes")).await.outcome, Ending::Sent);

    phone.at().front = Front::App(BANK.into());
    let answer = ask(&mut session, Request::Screen).await;
    assert_eq!((answer.outcome, answer.png), (Ending::Failed, None));
    assert_eq!(phone.at().captures, 0);
    // Leaving it is fine.
    let answer = ask(&mut session, open(APP)).await;
    assert_eq!(
        (answer.outcome, answer.app.as_deref()),
        (Ending::Sent, Some(APP))
    );

    // It came to the front while the picture was taken.
    phone.at().front = Front::App(APP.into());
    phone.at().front_after_capture = Some(Front::App(BANK.into()));
    let answer = ask(&mut session, Request::Screen).await;
    assert_eq!((answer.png, answer.app), (None, None));
    assert!(!answer.reason.unwrap().message.contains(BANK));
    assert_refused(&ask(&mut session, tap()).await, "no_capture");
}

#[tokio::test(start_paused = true)]
async fn a_name_that_is_not_clear_gets_suggestions_and_opens_nothing() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    for (name, found) in [("note", true), ("mail", false), ("메일", false)] {
        let answer = ask(&mut session, open(name)).await;
        assert_refused(&answer, "app_not_found");
        let message = answer.reason.unwrap().message;
        assert_eq!(message.contains(APP), found, "{message}");
    }
    assert!(phone.at().launched.is_empty());

    for name in ["NOTES", "no tes", "노츠"] {
        let answer = ask(&mut session, open(name)).await;
        assert_eq!(answer.app.as_deref(), Some(APP), "{name}");
        let heard = (name == "노츠").then_some("Notes");
        assert_eq!(answer.found_by_sound.as_deref(), heard, "{name}");
    }
    let answer = ask(&mut session, batch(vec![open_step("notes")])).await;
    assert_eq!(answer.outcome, Ending::Sent);
    // The step after it would press something in an app that was only guessed.
    let answer = ask(&mut session, batch(vec![open_step("노츠")])).await;
    assert_refused(&answer, "app_not_found");
    assert!(answer.reason.unwrap().message.contains(APP));
    assert_eq!(phone.at().launched, [APP; 4]);

    // However it is written, a protected app stays closed.
    assert_refused(&ask(&mut session, open("뱅크")).await, "protected");
    let answer = ask(&mut session, batch(vec![open_step("bank")])).await;
    assert_refused(&answer, "protected");
    assert_eq!(phone.at().launched.len(), 4);
}

#[tokio::test(start_paused = true)]
async fn a_locked_iphone_gets_no_input() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    phone.at().front = Front::Locked;
    assert_refused(&ask(&mut session, tap()).await, "locked");
    ask(&mut session, Request::Screen).await;
    assert_refused(&ask(&mut session, tap()).await, "locked");
    assert_refused(&ask(&mut session, open(APP)).await, "locked");
    assert_eq!(phone.taps(), 0);
}

#[tokio::test(start_paused = true)]
async fn pausing_refuses_new_requests_and_stops_a_running_one() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    let pause = async {
        while phone.taps() == 0 {
            sleep(Duration::from_millis(10)).await;
        }
        folder.rules(true);
    };
    let (answer, ()) = tokio::join!(ask(&mut session, pressing(Press::Seconds(5.0))), pause);
    assert_eq!(answer.outcome, Ending::Unknown);
    assert_eq!(answer.reason.unwrap().code, "paused");
    assert!(!phone.is_held());
    for request in [tap(), open(APP)] {
        assert_refused(&ask(&mut session, request).await, "paused");
    }
    let screen = ask(&mut session, Request::Screen).await;
    assert_eq!((screen.outcome, screen.png), (Ending::Failed, None));
    assert_eq!(phone.taps(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_unknown_result_needs_a_new_picture_and_is_never_repeated() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    phone.at().breaks = true;
    assert_eq!(ask(&mut session, tap()).await.outcome, Ending::Unknown);
    sleep(Duration::from_secs(120)).await;
    assert_eq!(phone.taps(), 0);
    assert_refused(&ask(&mut session, tap()).await, "no_capture");
    // Going elsewhere is safe, but it does not show what the tap did.
    assert_eq!(ask(&mut session, open(APP)).await.outcome, Ending::Sent);
    assert_refused(&ask(&mut session, tap()).await, "no_capture");
    ask(&mut session, Request::Screen).await;
    assert_eq!(ask(&mut session, tap()).await.outcome, Ending::Sent);
}

#[tokio::test(start_paused = true)]
async fn a_hidden_app_is_never_shown_or_used() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    phone.at().front = Front::Hidden;
    assert_refused(&ask(&mut session, tap()).await, "app_hidden");
    let screen = ask(&mut session, Request::Screen).await;
    assert_eq!((screen.outcome, screen.png), (Ending::Failed, None));
    assert_eq!(screen.reason.unwrap().code, "app_hidden");
    assert_eq!(phone.taps(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_failed_connection_is_reported_at_once() {
    let (phone, folder) = (Fake::new(), Folder::new());
    phone.at().reachable = false;
    let mut session = start(&phone, &folder);
    let answer = ask(&mut session, open(APP)).await;
    assert_refused(&answer, "not_connected");
    assert_eq!(answer.timing[0].step, "connect");
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_is_opened_again_for_the_next_request() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    phone.at().breaks = true;
    ask(&mut session, tap()).await;
    let screen = ask(&mut session, Request::Screen).await;
    assert_eq!(screen.outcome, Ending::Ok);
    assert_eq!(phone.at().connections, 2);

    phone.at().breaks = true;
    phone.at().reachable = false;
    ask(&mut session, tap()).await;
    let screen = ask(&mut session, Request::Screen).await;
    assert_eq!(screen.reason.unwrap().code, "not_connected");
}

fn key(key: Key) -> Request {
    Request::Key {
        key,
        capture: None,
        show: false,
    }
}

#[tokio::test(start_paused = true)]
async fn a_swipe_goes_from_one_point_to_the_other() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    let swipe = |to| Request::Swipe {
        path: Path::Points {
            from: (0.9, 0.5),
            to,
            seconds: 0.5,
        },
        capture: None,
        show: false,
    };
    assert_refused(&ask(&mut session, swipe((0.1, 0.5))).await, "no_capture");
    ask(&mut session, Request::Screen).await;
    assert_refused(&ask(&mut session, swipe((1.1, 0.5))).await, "invalid");
    assert_eq!(
        ask(&mut session, swipe((0.1, 0.5))).await.outcome,
        Ending::Sent
    );
    let x = |touch: Option<&Touch>| match touch {
        Some(Touch::Down(at) | Touch::Up(at)) => at.x(),
        other => panic!("{other:?}"),
    };
    let touches = phone.at().touches.clone();
    assert!((x(touches.first()) - 0.9).abs() < 1e-9);
    assert!((x(touches.last()) - 0.1).abs() < 1e-9);
    // Nobody has seen what is on the screen now.
    assert_refused(&ask(&mut session, tap()).await, "no_capture");
}

#[tokio::test(start_paused = true)]
async fn keys_need_a_picture_and_buttons_do_not() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    assert_refused(&ask(&mut session, key(Key::Return)).await, "no_capture");
    ask(&mut session, Request::Screen).await;
    assert_eq!(
        ask(&mut session, key(Key::Return)).await.outcome,
        Ending::Sent
    );
    assert_eq!(phone.at().keys, 1);

    for button in [Key::VolumeUp, Key::Home] {
        let answer = ask(&mut session, key(button)).await;
        assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
    }
    phone.at().front = Front::App(BANK.into());
    assert_refused(&ask(&mut session, key(Key::VolumeUp)).await, "protected");
    phone.at().front = Front::App(APP.into());
    let answer = ask(&mut session, key(Key::Lock)).await;
    assert_eq!(answer.app.as_deref(), Some("locked"));
    // It would wake the iPhone.
    assert_refused(&ask(&mut session, key(Key::Home)).await, "locked");
    let pressed = [Button::VolumeUp, Button::Home, Button::Lock];
    let both = pressed.map(|button| [(button, true), (button, false)]);
    assert_eq!(phone.at().buttons, both.concat());
}

#[tokio::test(start_paused = true)]
async fn home_works_from_a_protected_app_and_without_a_picture() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    phone.at().front = Front::App(BANK.into());
    let answer = ask(&mut session, key(Key::Home)).await;
    assert_eq!(
        (answer.outcome, answer.app.as_deref()),
        (Ending::Sent, Some("home"))
    );
    phone.at().front = Front::Locked;
    assert_refused(&ask(&mut session, key(Key::Home)).await, "locked");
    folder.rules(true);
    assert_refused(&ask(&mut session, key(Key::Home)).await, "paused");
    assert_eq!(phone.at().buttons.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_app_that_stays_behind_is_opened_once_more_from_the_home_screen() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    phone.at().front = Front::App(BANK.into());
    phone.at().stuck = true;
    let answer = ask(&mut session, open(APP)).await;
    assert_eq!(
        (answer.outcome, answer.app.as_deref()),
        (Ending::Sent, Some(APP))
    );
    assert_eq!(phone.at().launched, [APP, APP]);
    assert_eq!(phone.at().buttons.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_app_that_the_iphone_does_not_name_can_be_left() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    let unclear = || Front::Unclear("two at once".into());
    phone.at().front = unclear();
    phone.at().stuck = true;
    let answer = ask(&mut session, open(APP)).await;
    assert_eq!(answer.reason.unwrap().code, "app_unclear");
    assert_eq!(phone.at().launched.len(), 1, "a second try cannot help");
    let answer = ask(&mut session, Request::Screen).await;
    assert_eq!((answer.outcome, answer.png), (Ending::Failed, None));
    assert_eq!(
        ask(&mut session, key(Key::Home)).await.app.as_deref(),
        Some("home")
    );
    phone.at().front = unclear();
    assert_eq!(ask(&mut session, open(APP)).await.outcome, Ending::Sent);
}

#[tokio::test(start_paused = true)]
async fn an_answer_says_how_long_each_call_took_and_nothing_else() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    phone.at().touch_time = Duration::from_millis(40);
    let answer = ask(&mut session, tap()).await;
    let touch = answer.calls.iter().find(|c| c.call == "touch").unwrap();
    // Down, 50 ms and up.
    assert!((130..200).contains(&touch.ms), "{touch:?}");
    assert!(answer.calls.iter().any(|c| c.call == "app in front"));
    assert!(answer.calls.iter().any(|c| c.call == "get ready"));
    assert!(answer.calls.iter().all(|c| c.call != "capture"));
    let calls = serde_json::to_string(&answer.calls).unwrap();
    assert!(!calls.contains(APP), "{calls}");
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_nobody_can_judge_comes_back_as_sent() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    phone.at().moves();
    let began = tokio::time::Instant::now();
    let answer = ask(&mut session, tap()).await;
    assert_eq!((answer.outcome, answer.state), (Ending::Sent, None));
    assert!(began.elapsed() < Duration::from_secs(5));
}

fn batch(steps: Vec<Move>) -> Request {
    Request::Batch {
        steps,
        capture: None,
        show: false,
    }
}

#[tokio::test(start_paused = true)]
async fn one_request_goes_from_app_to_app() {
    const OTHER: &str = "com.example.other";
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    let go = |to| Request::Go { to, show: false };
    let answer = ask(&mut session, go(Go::Back)).await;
    assert_refused(&answer, "no_earlier_app");
    ask(&mut session, Request::Screen).await;
    let steps = vec![
        open_step(OTHER),
        tap_step(),
        Move::Go { to: Go::Home },
        open_step(APP),
        tap_step(),
    ];
    let answer = ask(&mut session, batch(steps)).await;
    assert_eq!((answer.outcome, answer.done), (Ending::Sent, Some(5)));
    assert_eq!((answer.app.as_deref(), phone.taps()), (Some(APP), 2));
    let answer = ask(&mut session, go(Go::Back)).await;
    assert_eq!(answer.app.as_deref(), Some(OTHER), "{:?}", answer.reason);

    // A protected app is not the way back.
    phone.at().front = Front::App(BANK.into());
    ask(&mut session, open(APP)).await;
    let launched = phone.at().launched.len();
    let answer = ask(&mut session, go(Go::Back)).await;
    assert_refused(&answer, "protected");
    assert_eq!(phone.at().launched.len(), launched);
}

fn tap_step() -> Move {
    Move::Tap {
        x: 0.5,
        y: 0.5,
        press: Press::Once,
    }
}

fn open_step(app: &str) -> Move {
    Move::Open { app: app.into() }
}

#[tokio::test(start_paused = true)]
async fn several_steps_go_out_in_one_request() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    let steps = || batch(vec![tap_step(), Move::Wait { seconds: 0.5 }, tap_step()]);
    assert_refused(&ask(&mut session, steps()).await, "no_capture");
    ask(&mut session, Request::Screen).await;
    let answer = ask(&mut session, steps()).await;
    assert_eq!((answer.outcome, answer.done), (Ending::Sent, Some(3)));
    assert_eq!(phone.taps(), 2);
    assert_eq!(answer.state, Some(Noticed::Seen));
    assert!(answer.input.is_some());
    assert_eq!(phone.at().captures, 1, "nobody asked for a new picture");
    // Nobody has seen what the steps did.
    assert_refused(&ask(&mut session, tap()).await, "no_capture");
}

#[tokio::test(start_paused = true)]
async fn steps_with_a_protected_app_do_not_start() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    // Refused as a whole, also by name, because this is known before anything is
    // sent.
    for bank in [BANK, "Bank"] {
        let steps = vec![open_step(APP), open_step(bank)];
        let answer = ask(&mut session, batch(steps)).await;
        assert_eq!((answer.outcome, answer.done), (Ending::NotSent, Some(0)));
    }
    assert!(phone.at().launched.is_empty());
}

#[tokio::test(start_paused = true)]
async fn pausing_stops_the_remaining_steps() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    ask(&mut session, Request::Screen).await;
    let steps = vec![tap_step(), Move::Wait { seconds: 30.0 }, tap_step()];
    let pause = async {
        while phone.taps() == 0 {
            sleep(Duration::from_millis(10)).await;
        }
        sleep(Duration::from_secs(5)).await;
        folder.rules(true);
    };
    let (answer, ()) = tokio::join!(ask(&mut session, batch(steps)), pause);
    assert_eq!((answer.outcome, answer.done), (Ending::Partial, Some(1)));
    assert_eq!(answer.reason.unwrap().code, "paused");
    assert_eq!(phone.taps(), 1);
}

// --- The program itself ---

fn run(folder: &Folder, args: &[&str]) -> std::process::Output {
    common::ohand(folder).args(args).output().unwrap()
}

#[test]
fn without_an_iphone_the_commands_say_what_to_do() {
    let folder = Folder::new();
    let out = run(&folder, &["tap", "0.5", "0.5"]);
    assert_eq!(out.status.code(), Some(1));
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("ohand use"), "{error}");
    let out = run(&folder, &["devices", "--json"]);
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "[]");
    let out = run(&folder, &["use", "100.64.0.0"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn an_address_from_the_environment_works_with_a_pairing_file_after_the_command() {
    let folder = Folder::new();
    let file = folder.0.join("pairing.plist");
    std::fs::write(&file, "x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let with_host = |args: &[&str]| {
        let mut command = common::ohand(&folder);
        command.env("OHAND_HOST", "100.64.0.1").args(args).output()
    };
    let out = with_host(&["tap", "0.5", "0.5"]).unwrap();
    assert_eq!(out.status.code(), Some(1));
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("--pairing-file"), "{error}");
    let file = file.to_str().unwrap();
    let out = with_host(&["use", "100.64.0.2", "--pairing-file", file]).unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn labs_are_empty_for_now() {
    let folder = Folder::new();
    let out = run(&folder, &["labs"]);
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout).unwrap().contains("nothing"));
    assert_eq!(run(&folder, &["labs", "on", "x"]).status.code(), Some(1));
}

#[test]
fn a_paused_runner_gets_nothing() {
    let folder = Folder::new();
    folder.rules(true);
    // Nothing listens on that port either, so another error would show up.
    let url = "http://127.0.0.1:1";
    let out = run(&folder, &["--runner", url, "tap", "0.5", "0.5"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("paused"), "{error}");
}

#[test]
fn the_help_is_the_same_everywhere_and_needs_no_iphone() {
    let folder = Folder::new();
    let run = |args: &[&str]| ohand(&folder).args(args).output().unwrap();
    let page = run(&[]);
    assert!(page.status.success());
    for same in [&["help"][..], &["--help"]] {
        assert_eq!(text(&run(same).stdout).trim(), text(&page.stdout).trim());
    }
    assert_eq!(
        text(&run(&["help", "alias", "add"]).stdout).trim(),
        text(&run(&["alias", "add", "--help"]).stdout).trim()
    );
    let guide = run(&["help", "agent"]);
    assert!(guide.status.success());
    // Whatever a command can answer is in the guide.
    for code in orchardhand::cli::reason::Code::ALL {
        assert!(
            text(&guide.stdout).contains(&format!("\n{}\n", code.as_str())),
            "{code:?}"
        );
    }
    let all: serde_json::Value = serde_json::from_slice(&run(&["help", "--json"]).stdout).unwrap();
    let tap = all["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "tap")
        .unwrap();
    assert_eq!(tap["arguments"][0]["type"], "number");
    assert_eq!(all["this_computer"]["iphone_saved"], false);

    let wrong = run(&["tpa", "0.5", "0.5"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert!(text(&wrong.stderr).contains("Did you mean `ohand tap`?"));
}

#[tokio::test(start_paused = true)]
async fn the_app_switcher_is_opened_but_never_shown() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    let recents = || Request::Go {
        to: Go::Recents,
        show: true,
    };
    let steps = vec![Move::Go { to: Go::Home }, Move::Go { to: Go::Recents }];
    for request in [recents(), batch(steps)] {
        let answer = ask(&mut session, request).await;
        assert_eq!(answer.outcome, Ending::Sent);
        assert!(answer.png.is_none());
        let screen = ask(&mut session, Request::Screen).await;
        assert!(screen.png.is_none());
        assert_eq!(screen.reason.unwrap().code, "app_switcher");
        assert_eq!(phone.at().captures, 0);
    }

    assert_eq!(ask(&mut session, open(APP)).await.outcome, Ending::Sent);
    assert!(ask(&mut session, Request::Screen).await.png.is_some());
    ask(&mut session, recents()).await;
    let home = Request::Go {
        to: Go::Home,
        show: true,
    };
    assert!(ask(&mut session, home).await.png.is_some());
}

#[tokio::test(start_paused = true)]
async fn the_app_switcher_stays_hidden_until_something_else_is_in_front() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let mut session = start(&phone, &folder);
    let recents = Request::Go {
        to: Go::Recents,
        show: false,
    };
    ask(&mut session, recents).await;
    phone.at().front = Front::App("com.example.other".into());
    (phone.at().stuck, phone.at().ignores_home) = (true, true);
    let answer = ask(&mut session, open(APP)).await;
    assert_eq!(answer.reason.unwrap().code, "not_in_front");
    let screen = ask(&mut session, Request::Screen).await;
    assert_eq!(screen.reason.unwrap().code, "app_switcher");
    assert_eq!(phone.at().captures, 0);
    phone.at().ignores_home = false;
    assert_eq!(ask(&mut session, open(APP)).await.outcome, Ending::Sent);
    assert!(ask(&mut session, Request::Screen).await.png.is_some());
}
