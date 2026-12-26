//! The screen stream for people who watch, with a pretend iPhone.

use std::time::Duration;

use orchardhand::{
    control::{Control, Limits, Link},
    fake::Fake,
};
use tokio::time::{sleep, timeout};

async fn start() -> (Fake, Control) {
    let phone = Fake::default();
    let control = Control::start(phone.clone(), Limits::default());
    until("connected", || control.link() == Link::Up).await;
    (phone, control)
}

async fn until(what: &str, is_so: impl Fn() -> bool) {
    let wait = async {
        while !is_so() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    let result = timeout(Duration::from_secs(60), wait).await;
    assert!(result.is_ok(), "never {what}");
}

#[tokio::test(start_paused = true)]
async fn the_stream_is_open_for_as_long_as_somebody_watches() {
    let (phone, control) = start().await;
    sleep(Duration::from_secs(60)).await;
    assert_eq!(phone.shown(), 0, "nobody watches");

    let one = control.watch().unwrap();
    until("open", || phone.streams()).await;
    let other = control.watch().unwrap();
    sleep(Duration::from_secs(120)).await;
    assert!(phone.streams() && !phone.is_ready());

    // Loading the page again leaves it open.
    drop((one, other));
    sleep(Duration::from_secs(1)).await;
    let again = control.watch().unwrap();
    sleep(Duration::from_secs(10)).await;
    assert!(phone.streams());
    drop(again);
    until("closed", || !phone.streams()).await;
    let shown = phone.shown();
    sleep(Duration::from_secs(60)).await;
    assert_eq!(phone.shown(), shown);
}

#[tokio::test(start_paused = true)]
async fn after_an_input_only_the_stream_stays_open() {
    let (phone, control) = start().await;
    let _viewer = control.watch().unwrap();
    until("open", || phone.streams()).await;
    control.go(orchardhand::control::Go::Home, Vec::new()).await;
    assert!(phone.is_ready() && phone.streams());
    until("at rest", || !phone.is_ready()).await;
    assert!(phone.streams());
}

#[tokio::test(start_paused = true)]
async fn the_owner_gets_the_iphone_without_the_stream() {
    let (phone, control) = start().await;
    let _viewer = control.watch().unwrap();
    until("open", || phone.streams()).await;
    let hand_over = control.hand_over("taken_over").await;
    assert!(hand_over.at_rest && !phone.streams());
    let another = control.watch().unwrap();
    sleep(Duration::from_secs(120)).await;
    assert!(!phone.streams(), "the owner still has it");
    drop(another);
    control.hand_back();
    until("open again", || phone.streams()).await;
}
