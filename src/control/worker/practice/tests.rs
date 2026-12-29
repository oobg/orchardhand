use super::*;
use crate::{
    control::{
        Control, Link,
        tree::{Orientation, RawElement},
    },
    elements::{self, Named, Wanted},
    fake::{Fake, Pace, Trouble},
};
use std::sync::atomic::AtomicUsize;

const APP: &str = "com.example.orchard";
const MS: Duration = Duration::from_millis(1);

fn screen() -> RawTree {
    RawTree {
        size: Some((390.0, 844.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements: vec![RawElement {
            name: Some("Oranges".into()),
            frame: Some([20.0, 100.0, 350.0, 40.0]),
            traits: Some(1),
            ..RawElement::default()
        }],
        has_ended: true,
        ..RawTree::default()
    }
}

async fn start() -> (Fake, Control) {
    let phone = Fake::at_pace(Pace {
        front: 8 * MS,
        ready: MS,
        touch: MS,
        launch: MS,
        picture: MS,
        change: 140 * MS,
        settle: 80 * MS,
    });
    phone.shows(screen());
    phone.has_apps_of_version("1");
    let control = Control::start(phone.clone(), Limits::default()).learning(Some(1));
    while !matches!(control.link(), Link::Up) {
        tokio::task::yield_now().await;
    }
    (phone, control)
}

async fn tap(control: &Control, keep_out: Vec<String>) -> (Report, usize, Duration) {
    let how = Read {
        quick: true,
        keep_out,
        ..Read::default()
    };
    let tap = TapRead {
        how,
        seen: None,
        expect: Some(Expect::App(APP.into())),
        press: Press::Once,
        wait: Wait::Drawn,
    };
    let (key, lookup, _) = elements::with_hint(Wanted::Named(Named::only("Oranges".into(), None)));
    let hits = Arc::new(AtomicUsize::default());
    let in_pick = hits.clone();
    let began = Instant::now();
    let report = control
        .tap_with_hint(tap, key, None, move |tree, hint| {
            if hint.is_some() {
                in_pick.fetch_add(1, Ordering::Relaxed);
            }
            lookup.choose(tree, hint)
        })
        .await;
    (report, hits.load(Ordering::Relaxed), began.elapsed())
}

async fn sent(control: &Control, expected: usize) -> Duration {
    let (report, hits, took) = tap(control, vec![]).await;
    assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
    assert_eq!(hits, expected);
    took
}

async fn trained() -> (Fake, Control) {
    let (phone, control) = start().await;
    control.apps().await.unwrap();
    sent(&control, 0).await;
    sent(&control, 0).await;
    (phone, control)
}

#[tokio::test(start_paused = true)]
async fn repeated_taps_use_the_current_button_and_start_looking_sooner() {
    let (phone, control) = start().await;
    // A one-off command should not fetch the app list. The next tap
    // starts a version lookup without waiting for it.
    sent(&control, 0).await;
    assert_eq!(phone.listings(), 0);
    sent(&control, 0).await;
    assert_eq!(phone.listings(), 1);
    sent(&control, 0).await;
    let normal = sent(&control, 0).await;
    let learned = sent(&control, 1).await;
    println!("simulated named tap, through Wait::Drawn: {normal:?} -> {learned:?}");
    assert!(learned + 100 * MS < normal);
    assert_eq!(phone.actions().len(), 10);
    let mut moved = screen();
    moved.elements[0].frame = Some([20.0, 500.0, 350.0, 40.0]);
    phone.shows(moved);
    sent(&control, 0).await;
    assert_ne!(phone.actions()[0], phone.actions()[10]);
    phone.shows(screen());
    sent(&control, 0).await;
}

#[tokio::test(start_paused = true)]
async fn new_version_size_caller_or_an_unseen_tap_loses_the_hint() {
    let (phone, control) = trained().await;
    phone.has_apps_of_version("2");
    control.apps().await.unwrap();
    sent(&control, 0).await;
    sent(&control, 0).await;
    sent(&control, 1).await;
    let mut resized = screen();
    resized.size = Some((420.0, 912.0));
    phone.shows(resized);
    sent(&control, 0).await;
    sent(&control, 0).await;
    phone.trouble(Trouble::Frozen);
    let took = sent(&control, 1).await;
    assert!(took >= BEFORE_CAPTURE);
    phone.trouble(Trouble::None);
    sent(&control, 0).await;
    sent(&control, 0).await;
    sent(&control.clone().learning(Some(2)), 0).await;
    for _ in 0..4 {
        sent(&control.clone().learning(None), 0).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_hint_never_permits_a_covered_ambiguous_or_protected_tap() {
    let (phone, control) = trained().await;
    let mut overlay = screen();
    let mut other = overlay.elements[0].clone();
    other.name = Some("Notification".into());
    overlay.elements.push(other);
    phone.shows(overlay.clone());
    let (report, hits, _) = tap(&control, vec![]).await;
    assert_eq!((report.outcome, hits), (Outcome::NotSent, 0));
    assert!(matches!(report.reason, Some(Reason::Overlapped(_))));
    overlay.elements[1].name = Some("Oranges".into());
    phone.shows(overlay);
    assert_eq!(tap(&control, vec![]).await.0.outcome, Outcome::NotSent);
    phone.shows(screen());
    assert_eq!(
        tap(&control, vec![APP.into()]).await.0.outcome,
        Outcome::NotSent
    );
    assert_eq!(phone.actions().len(), 4);
    sent(&control, 0).await;
    sent(&control, 0).await;
    let refused = control.asking_first(|| Err("owner stopped it".into()));
    let (report, hits, _) = tap(&refused, vec![]).await;
    assert_eq!((report.outcome, hits), (Outcome::NotSent, 1));
    assert_eq!(phone.actions().len(), 8);
    sent(&control, 0).await;
}

#[tokio::test(start_paused = true)]
async fn expired_versions_are_refreshed_off_the_input_path() {
    let (phone, control) = trained().await;
    phone.has_apps_of_version("2");
    tokio::time::advance(APPS_AGAIN_MOST + MS).await;
    sent(&control, 0).await;
    assert_eq!(phone.listings(), 2);
    sent(&control, 0).await;
    sent(&control, 0).await;
    sent(&control, 1).await;
    phone.trouble(Trouble::Apps);
    tokio::time::advance(APPS_AGAIN_MOST + MS).await;
    for _ in 0..3 {
        assert!(sent(&control, 0).await < BEFORE_CAPTURE);
    }
    assert_eq!(phone.listings(), 3);
}

#[test]
fn launches_speed_up_only_after_success_and_a_miss_restores_the_default() {
    let mut practice = Practice::default();
    practice.begin(Some(1));
    let known = KnownApps::default();
    for poll in [POLL, POLL, 100 * MS] {
        let time = practice.opening(APP, &known).unwrap();
        assert_eq!(time.poll(), poll);
        practice.opened(time, 210 * MS);
    }
    let _miss = practice.opening(APP, &known).unwrap();
    assert_eq!(practice.opening(APP, &known).unwrap().poll(), POLL);
}

#[tokio::test(start_paused = true)]
async fn even_a_recent_matching_list_needs_two_fresh_readings_without_video() {
    for age in [MS, READ_BEFORE + MS] {
        let (phone, control) = trained().await;
        let how = Read {
            quick: true,
            ..Read::default()
        };
        let seen = control.read_tree(how.clone()).await.unwrap().screen_id;
        tokio::time::advance(age).await;
        // A hint may speed up lookup, never the post-arming check.
        phone.hide_changes();
        let tap = TapRead {
            how,
            seen: Some(seen),
            expect: Some(Expect::App(APP.into())),
            press: Press::Once,
            wait: Wait::Checked,
        };
        let (key, lookup, _) =
            elements::with_hint(Wanted::Named(Named::only("Oranges".into(), None)));
        let count = Arc::new(AtomicUsize::default());
        let picks = count.clone();
        let report = control
            .tap_with_hint(tap, key, None, move |tree, hint| {
                picks.fetch_add(1, Ordering::Relaxed);
                lookup.choose(tree, hint)
            })
            .await;
        assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
        assert_eq!(count.load(Ordering::Relaxed), 2, "{age:?}");
        assert_eq!(phone.actions().len(), 6);
    }
}

async fn blocked_without_video(cover: RawTree) {
    for learned in [false, true] {
        let (phone, control) = if learned {
            trained().await
        } else {
            start().await
        };
        let how = Read {
            quick: true,
            ..Read::default()
        };
        let seen = control.read_tree(how.clone()).await.unwrap().screen_id;
        phone.hide_changes();
        let actions = phone.actions();
        let covered = phone.clone();
        let cover = cover.clone();
        // The list and the first fresh reading both show the button.
        // Only a reading after arming can see what now covers it.
        phone.after_reading(move || covered.shows(cover));
        let tap = TapRead {
            how,
            seen: Some(seen),
            expect: Some(Expect::App(APP.into())),
            press: Press::Once,
            wait: Wait::Checked,
        };
        let (key, lookup, _) =
            elements::with_hint(Wanted::Named(Named::only("Oranges".into(), None)));
        let report = control
            .tap_with_hint(tap, key, None, move |tree, hint| lookup.choose(tree, hint))
            .await;
        assert_eq!(report.outcome, Outcome::NotSent, "learned={learned}");
        assert_eq!(phone.actions(), actions);
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_notification_cannot_cover_a_learned_tap_without_video() {
    let mut overlay = screen();
    let mut notification = overlay.elements[0].clone();
    notification.name = Some("Notification".into());
    overlay.elements.push(notification);
    blocked_without_video(overlay).await;
}

#[tokio::test(start_paused = true)]
async fn a_late_control_center_cannot_receive_a_learned_tap_without_video() {
    let mut system = screen();
    system.app_name = Some(" ".into());
    system.elements[0].name = Some("Control Center".into());
    blocked_without_video(system).await;
}

#[tokio::test(start_paused = true)]
async fn identical_places_are_learned_separately_for_each_direction() {
    use Orientation::{LandscapeLeft, LandscapeRight, Portrait};
    let (phone, control) = trained().await;
    for (way, hits) in [
        (LandscapeLeft, 0),
        (LandscapeLeft, 0),
        (LandscapeLeft, 1),
        (LandscapeRight, 0),
        (LandscapeLeft, 1),
        (Portrait, 1),
    ] {
        let mut raw = screen();
        if way != Portrait {
            raw.orientation = Some(way);
            raw.size = Some((844.0, 390.0));
        }
        phone.shows(raw);
        sent(&control, hits).await;
    }
}
