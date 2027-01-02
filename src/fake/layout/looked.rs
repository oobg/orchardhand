//! A Clear after a whole screen that was read later than the result. That screen
//! leaves its keys behind, and the next quick reading can have them elsewhere.
use super::*;
use crate::control::{AfterResult, MapDiffers, MapStop, MapUnused, Moved, RepeatWhy};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

const BANK: &str = "com.example.bank";

/// A sum, its result and then a whole screen, all read by the one that clears it.
async fn looked(is_quick: bool) -> (Fake, Control, Calls, Read, Store) {
    let (phone, control, calls, how, store) = given(Given::WithoutKeys).await;
    {
        let mut state = phone.state();
        state.after_reading = None;
        let tree = state.tree.as_mut().unwrap();
        tree.has_ids = true;
        tree.elements.last_mut().unwrap().identifier = Some(SHOWN.into());
    }
    if is_quick {
        shows_number(&phone, Some(SHOWN));
        phone.state().tree.as_mut().unwrap().has_ids = false;
    }
    let look = Read {
        quick: is_quick,
        ..how.clone()
    };
    let tree = control.read_tree(look).await.expect("a screen");
    tree.told.set();
    // A quick reading has no identifier, and the iPhone tells it when asked.
    phone.state().tree.as_mut().unwrap().has_ids = false;
    shows_number(&phone, Some(SHOWN));
    sleep(700 * MS).await;
    calls.clear();
    phone.state().actions.clear();
    (phone, control, calls, how, store)
}

fn downs(phone: &Fake) -> Vec<String> {
    let all = phone.actions();
    all.into_iter().filter(|a| a.starts_with("down")).collect()
}

fn clear_key(tree: &mut RawTree) -> &mut RawElement {
    let mut all = tree.elements.iter_mut();
    all.find(|e| e.name.as_deref() == Some(CLEAR)).unwrap()
}

/// Like the clear key, the display and the menu in another kind of reading.
fn moves_others(tree: &mut RawTree) {
    clear_key(tree).frame = Some([104., 123., 76., 78.]);
    let display = tree.elements.last_mut().unwrap();
    display.frame.as_mut().unwrap()[3] -= 1.5;
}

/// What the next reading has, each time with the clear key somewhere else, too.
async fn clear_after_look(case: &'static str, is_quick: bool) {
    let none = MapDiffers::default();
    let (phone, control, calls, how, _store) = looked(is_quick).await;
    {
        let mut state = phone.state();
        let tree = state.tree.as_mut().unwrap();
        if case != "same" {
            moves_others(tree);
        }
        match case {
            "digit" => tree.elements[3].frame.as_mut().unwrap()[0] += 2.,
            "swapped" => {
                let name = tree.elements[3].name.take();
                tree.elements[3].name = std::mem::replace(&mut tree.elements[5].name, name);
            }
            "name" => tree.elements[3].name = Some("private-name".into()),
            "clear name" => clear_key(tree).name = Some("Send payment".into()),
            "kind" => clear_key(tree).traits = Some(1),
            "value" => clear_key(tree).value = Some("private-value".into()),
            "state" => tree.elements.last_mut().unwrap().traits = Some(1 << 8 | 1 << 33 | 1 << 42),
            "dialog" => tree.elements.push(RawElement {
                name: Some("Pay".into()),
                traits: Some(1),
                frame: Some([40., 100., 340., 300.]),
                ..RawElement::default()
            }),
            "traits" => clear_key(tree).traits = Some(1 << 5 | 1 << 9),
            "size" => tree.size = Some((428., 866.)),
            "root" => tree.app_name = Some("private-app".into()),
            "turned" => tree.orientation = Some(Orientation::UpsideDown),
            "other app" => {
                state.listener_front = Some(state.front.clone());
                state.front = Front::App(BANK.into());
            }
            _ => {}
        }
    }
    match case {
        // The same picture, and only the iPhone knows better.
        "number" => shows_number(&phone, Some("StandardInputView;value:7")),
        "unknown number" => shows_number(&phone, None),
        "redrawn" => phone.state().display_pixel = 222,
        _ => {}
    }
    let permits = Arc::new(AtomicUsize::new(0));
    let count = permits.clone();
    let control = control.asking_first(move || {
        count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    });
    let asked = phone.questions();
    let began = Instant::now();
    let done = clear_once(&control, how.clone()).await;
    let skips = *calls.skips();
    let trace = calls.since(began);
    let tag = format!("{case} {is_quick}: {done:?} {skips:?} {trace:?}");
    let map = skips.map.expect("the keys of the screen");
    let is_sent = matches!(case, "same" | "place" | "digit" | "unknown number");
    assert_eq!(done.outcome == Outcome::Sent, is_sent, "{tag}");
    assert_eq!(downs(&phone).len(), usize::from(is_sent), "{tag}");
    assert!(!serde_json::to_string(&skips).unwrap().contains("private"));
    if case == "redrawn" {
        // Something was drawn, so all of it has to be as it was.
        assert_eq!(map.unused, Some(MapUnused::NotCurrent), "{tag}");
        assert_eq!(map.stop, Some(MapStop::Differs), "{tag}");
        assert_ne!(skips.read_again, Some(true), "{tag}");
        return;
    }
    assert_eq!(map.unused, Some(MapUnused::Late), "{tag}");
    assert_eq!(skips.repeat_why, Some(RepeatWhy::Unproven), "{tag}");
    assert_eq!(skips.read_again, Some(true), "{tag}");
    assert!(calls.begun("read elements") <= 1, "{tag}");
    let only_place = MapDiffers {
        place: true,
        moved_clear: Some(Moved {
            count: 1,
            tenths: 40,
        }),
        moved_others: Some(Moved {
            count: 1,
            tenths: 15,
        }),
        ..none
    };
    let (stop, differs) = match case {
        "same" => (None, None),
        "place" | "unknown number" | "number" => (None, Some(only_place)),
        "digit" => {
            let moved_keys = Some(Moved {
                count: 1,
                tenths: 20,
            });
            let all = MapDiffers {
                moved_keys,
                ..only_place
            };
            (None, Some(all))
        }
        _ => (map.stop, map.differs),
    };
    assert_eq!((map.stop, map.differs), (stop, differs), "{tag}");
    let is = |what: fn(MapDiffers) -> bool| map.differs.is_some_and(what);
    match case {
        "swapped" => assert!(is(|d| d.name), "{tag}"),
        // Not a key of Calculator any more, so nothing of it is compared.
        "name" | "clear name" | "value" => {
            assert_eq!(map.stop, Some(MapStop::Withheld), "{tag}");
        }
        "kind" => assert!(is(|d| d.kind), "{tag}"),
        "state" => assert!(is(|d| d.state), "{tag}"),
        "dialog" => assert!(is(|d| d.count), "{tag}"),
        "traits" => assert!(is(|d| d.place && d.other), "{tag}"),
        "number" => assert_eq!(skips.after_result, Some(AfterResult::OtherNumber), "{tag}"),
        "other app" => assert_eq!(calls.begun("read elements"), 0, "{tag}"),
        _ => {}
    }
    if !is_sent {
        // Nobody was asked for a tap that could not be.
        assert_eq!(permits.load(Ordering::Relaxed), 0, "{tag}");
        return;
    }
    assert_eq!(permits.load(Ordering::Relaxed), 1, "{tag}");
    // By the new places, never the old ones.
    let point = match case {
        "same" => "down 0.327 0.173",
        _ => "down 0.332 0.175",
    };
    assert!(
        downs(&phone)[0].starts_with(point),
        "{tag} {:?}",
        downs(&phone)
    );
    // The app is asked for before the reading, and once more after permission.
    let at = |name: &str| {
        let all = trace.iter().filter(|c| c.call == name);
        all.map(|c| c.at_ms).collect::<Vec<_>>()
    };
    let (fronts, reads, touch) = (at("app in front"), at("read elements"), at("touch"));
    assert_eq!(reads.len(), 1, "{tag}");
    assert!(fronts[0] < reads[0], "{tag}");
    let last = *fronts.last().unwrap();
    assert!(reads[0] < last && last < touch[0], "{tag}");
    assert!(phone.questions() >= asked + 2, "{tag}");
}

#[test]
fn a_clear_after_a_look_goes_by_the_new_places_if_all_else_is_the_same() {
    for case in ["same", "place", "digit", "unknown number"] {
        paused(clear_after_look(case, false));
    }
    for case in ["same", "place", "digit"] {
        paused(clear_after_look(case, true));
    }
}

#[test]
fn a_clear_after_a_look_is_not_tapped_if_anything_else_differs() {
    for case in [
        "swapped",
        "name",
        "clear name",
        "kind",
        "value",
        "state",
        "dialog",
        "traits",
        "size",
        "root",
        "turned",
        "other app",
        "redrawn",
    ] {
        paused(clear_after_look(case, false));
        paused(clear_after_look(case, true));
    }
    // A quick reading has no number, and then only the picture tells.
    paused(clear_after_look("number", false));
}

/// Something happens at one look at what the iPhone told. Whether the finger went
/// down after it although the keys of the screen were still known, and `None` if it
/// was down before.
async fn news_after_look(event: &'static str, look: usize) -> Option<bool> {
    let (phone, control, calls, how, _store) = looked(false).await;
    moves_others(phone.state().tree.as_mut().unwrap());
    let came_first = Arc::new(Mutex::new(false));
    let (device, first) = (phone.clone(), came_first.clone());
    phone.at_look(look, move || {
        *first.lock().unwrap() = downs(&device).is_empty();
        tells(&device, event);
    });
    clear_once(&control, how).await;
    let came_first = *came_first.lock().unwrap();
    let was_known = calls.skips().map.is_some();
    came_first.then(|| was_known && !downs(&phone).is_empty())
}

#[test]
fn a_clear_after_a_look_counts_news_between_any_two_looks() {
    for event in ["touch", "app", "home", "lock", "protected", "layout"] {
        let mut looks = 0;
        let mut tapped = vec![];
        while let Some(is_down) = paused(news_after_look(event, looks + 1)) {
            looks += 1;
            if is_down {
                tapped.push(looks);
            }
        }
        assert!(tapped.is_empty(), "{event}: {tapped:?} of {looks}");
        assert!(looks > 20, "{event}: {looks}");
    }
}

/// Something else lies over the app, and the iPhone goes on naming the app.
#[test]
fn a_clear_after_a_look_is_not_tapped_if_something_covers_the_app() {
    for when in ["before", "while it is read", "at permission"] {
        paused(async {
            let (phone, control, calls, how, _store) = looked(false).await;
            let mut tree = phone.state().tree.clone().unwrap();
            moves_others(&mut tree);
            phone.state().tree = Some(tree.clone());
            tree.elements.push(RawElement {
                name: Some("Pay".into()),
                traits: Some(1),
                frame: Some([40., 100., 340., 300.]),
                ..RawElement::default()
            });
            let device = phone.clone();
            let covers = move || device.covers_app(tree.clone());
            let control = control.asking_first({
                let covers = covers.clone();
                move || {
                    if when == "at permission" {
                        covers();
                    }
                    Ok(())
                }
            });
            match when {
                "before" => covers(),
                "while it is read" => phone.after_reading(covers),
                _ => {}
            }
            let done = clear_once(&control, how).await;
            let tag = format!("{when}: {done:?} {:?}", *calls.skips());
            assert_eq!(done.outcome, Outcome::NotSent, "{tag}");
            assert!(downs(&phone).is_empty(), "{tag}");
        });
    }
}

/// The iPhone tells nothing of these. Each check that comes is one of its own.
#[test]
fn a_clear_after_a_look_checks_everything_before_the_reading_and_after_permission() {
    for event in ["switch", "lock", "turned", "drawn"] {
        for when in ["before the reading", "after permission"] {
            paused(silent_after_look(event, when));
        }
    }
}

async fn silent_after_look(event: &'static str, when: &'static str) {
    let (phone, control, calls, how, _store) = looked(false).await;
    moves_others(phone.state().tree.as_mut().unwrap());
    let device = phone.clone();
    let happens = move || {
        let mut state = device.state();
        match event {
            "drawn" => state.keypad = Some(222),
            "turned" => {
                state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
            }
            _ => {
                state.listener_front = Some(state.front.clone());
                state.front = match event {
                    "lock" => Front::Locked,
                    _ => Front::App(BANK.into()),
                };
            }
        }
    };
    let happens = Arc::new(happens);
    if when == "before the reading" {
        let (happens, calls) = (happens.clone(), calls.clone());
        tokio::spawn(async move {
            // The second try has begun.
            while calls.skips().read_again.is_none() {
                sleep(1 * MS).await;
            }
            happens();
        });
    }
    let control = control.asking_first(move || {
        if when == "after permission" {
            happens();
        }
        Ok(())
    });
    let done = clear_once(&control, how).await;
    let tag = format!("{event} {when}: {done:?} {:?}", *calls.skips());
    assert_eq!(calls.skips().read_again, Some(true), "{tag}");
    assert_eq!(done.outcome, Outcome::NotSent, "{tag}");
    assert!(downs(&phone).is_empty(), "{tag}");
}

/// Long after the look its keys are still compared, and then with their places.
#[test]
fn a_clear_long_after_a_look_still_needs_the_same_places() {
    for (wait, is_sent) in [(50, true), (61, false)] {
        paused(async {
            let (phone, control, calls, how, _store) = looked(false).await;
            moves_others(phone.state().tree.as_mut().unwrap());
            sleep(wait * 1000 * MS).await;
            let done = clear_once(&control, how).await;
            let tag = format!("{wait}: {done:?} {:?}", *calls.skips());
            assert_eq!(done.outcome == Outcome::Sent, is_sent, "{tag}");
            assert_eq!(downs(&phone).len(), usize::from(is_sent), "{tag}");
        });
    }
}
