//! What the server learns about how long apps take. Agents and commands use the same
//! connection, so both count.

use super::{
    commands::{Both, both},
    *,
};
use crate::{
    cli::{
        answer::{Ending, Press, Request, Wait},
        times,
    },
    fake::Pace,
};

const PACE: Pace = Pace {
    front: Duration::from_millis(10),
    ready: Duration::from_millis(10),
    touch: Duration::from_millis(2),
    launch: Duration::from_millis(30),
    picture: Duration::from_millis(10),
    change: Duration::from_millis(120),
    settle: Duration::from_millis(80),
};
/// The screen goes on moving after the answer to a tap.
const MOVING: Pace = Pace {
    settle: Duration::from_millis(1000),
    ..PACE
};

/// A server for the saved iPhone, which shows its Home Screen.
async fn learning() -> Both {
    learning_at(PACE).await
}

async fn learning_at(pace: Pace) -> Both {
    let both = both(Fake::at_pace(pace)).await;
    both.address.save(&both.dir).unwrap();
    both.server.phone.show(Front::Home);
    both
}

fn counts(both: &Both) -> Value {
    let apps = serde_json::to_value(times::list(&both.dir).unwrap()).unwrap();
    let count = |app: &Value| {
        json!([
            app["app"],
            app["open"]["count"],
            app["change"]["count"],
            app["still"]["count"]
        ])
    };
    apps.as_array().unwrap().iter().map(count).collect()
}

/// They are written after the answer.
async fn until(both: &Both, wanted: Value) {
    let waiting = async {
        while counts(both) != wanted {
            sleep(Duration::from_millis(20)).await;
        }
    };
    let came = timeout(Duration::from_secs(5), waiting).await;
    assert!(came.is_ok(), "{} instead of {wanted}", counts(both));
}

async fn agent_opens(both: &Both) {
    let opened = both.server.outcome("iphone_open_app", open_app()).await;
    assert_eq!(opened, ("sent".into(), false));
}

async fn command_taps(both: &Both) {
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let tap = Request::Tap {
        x: 0.4321,
        y: 0.5,
        press: Press::Once,
        wait: Wait::Seen,
        capture: None,
        show: false,
    };
    assert_eq!(both.ask(tap).await.outcome, Ending::Sent);
}

/// Long enough for what is measured to be written.
async fn a_moment() {
    sleep(Duration::from_millis(500)).await;
}

#[tokio::test]
async fn the_server_learns_from_agents_and_from_commands() {
    let both = learning().await;
    agent_opens(&both).await;
    until(&both, json!([[APP, 1, null, null]])).await;
    command_taps(&both).await;
    until(&both, json!([[APP, 1, 1, 1]])).await;
    assert_eq!(both.server.tap().await, ("sent".into(), false));
    until(&both, json!([[APP, 1, 2, 2]])).await;
    let questions = both.server.phone.questions();
    a_moment().await;
    assert_eq!(both.server.phone.questions(), questions);
    let file = std::fs::read_to_string(both.dir.join("times.json")).unwrap();
    for secret in ["4321", "100.64", "Orchard", "Test", "commands"] {
        assert!(!file.contains(secret), "{secret}: {file}");
    }
}

#[tokio::test]
async fn the_server_stores_no_protected_app() {
    let both = learning_at(MOVING).await;
    let file = both.dir.join("times.json");
    agent_opens(&both).await;
    command_taps(&both).await;
    until(&both, json!([[APP, 1, 1, null]])).await;
    // The time until the screen is still is being measured.
    let protect = |s: &mut state::State| s.protected.insert(APP.into());
    both.server.store.update(protect).unwrap();
    std::fs::remove_file(&file).unwrap();
    sleep(MOVING.settle).await;
    assert!(!file.exists());
    both.server.outcome("iphone_open_app", open_app()).await;
    let vault = json!({ "app": VAULT });
    both.server.outcome("iphone_open_app", vault).await;
    a_moment().await;
    assert!(!file.exists());
}

#[tokio::test]
async fn the_server_forgets_and_stops_measuring_at_once() {
    let both = learning().await;
    let file = both.dir.join("times.json");
    agent_opens(&both).await;
    command_taps(&both).await;
    until(&both, json!([[APP, 1, 1, 1]])).await;
    // The server holds nothing back that could return.
    drop(times::forget(&both.dir).unwrap());
    a_moment().await;
    assert!(!file.exists());
    command_taps(&both).await;
    until(&both, json!([[APP, null, 1, 1]])).await;
    // Not even what was being measured.
    both.server.phone.set_pace(MOVING);
    command_taps(&both).await;
    until(&both, json!([[APP, null, 2, 1]])).await;
    drop(times::forget(&both.dir).unwrap());
    sleep(MOVING.settle).await;
    assert!(!file.exists());
    both.server.phone.set_pace(PACE);

    times::switch(&both.dir, false).unwrap();
    command_taps(&both).await;
    both.server.tap().await;
    a_moment().await;
    assert!(!file.exists());
    // Nor what ends only when it is on again.
    both.server.phone.set_pace(MOVING);
    command_taps(&both).await;
    times::switch(&both.dir, true).unwrap();
    sleep(MOVING.settle).await;
    a_moment().await;
    assert!(!file.exists());
    both.server.phone.set_pace(PACE);
    command_taps(&both).await;
    until(&both, json!([[APP, null, 1, 1]])).await;
}

#[tokio::test]
async fn the_server_measures_only_the_saved_iphone() {
    let both = learning().await;
    let mut other = both.address.clone();
    other.host = "100.64.0.1".parse().unwrap();
    other.save(&both.dir).unwrap();
    agent_opens(&both).await;
    command_taps(&both).await;
    a_moment().await;
    assert!(!both.dir.join("times.json").exists());
}
