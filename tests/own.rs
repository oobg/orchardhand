//! Presets of the owner, which name buttons, against a pretend iPhone.

mod common;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{APP, BANK, Fake, Folder, keep, run, text};
use orchardhand::{
    cli::{
        answer::{Answer, Ending},
        own::{self, Agree, Own},
        saved::Address,
    },
    control::{
        Front, Touch,
        tree::{Orientation, RawElement, RawTree},
    },
};

const LONG: Duration = Duration::from_secs(600);
const BUTTON: u64 = 1;
const TEXT: u64 = 1 << 6;
const FIELD: u64 = 1 << 18;
const FOCUSED: u64 = 1 << 21;

/// One below the other.
fn page(things: &[(&str, u64)]) -> RawTree {
    let thing = |(i, (name, traits)): (usize, &(&str, u64))| RawElement {
        name: Some((*name).into()),
        frame: Some([20.0, 50.0 * i as f64, 300.0, 40.0]),
        traits: Some(*traits),
        ..RawElement::default()
    };
    RawTree {
        size: Some((390.0, 800.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Notes".into()),
        elements: things.iter().enumerate().map(thing).collect(),
        has_ended: true,
        ..RawTree::default()
    }
}

struct Setup {
    folder: Folder,
    phone: Fake,
    address: Address,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Setup {
    /// Every tap leads to the next page.
    async fn new(pages: &[RawTree]) -> Self {
        let (folder, phone) = (Folder::new(), Fake::new());
        phone.at().tree = Some(pages[0].clone());
        keep(&folder, &phone, LONG).await;
        let address = Address::load(&folder.0).unwrap().unwrap();
        let (turning, pages) = (phone.clone(), pages.to_vec());
        tokio::spawn(async move {
            let mut shown = 0;
            loop {
                let ups = {
                    let phone = turning.at();
                    let ups = phone.touches.iter();
                    ups.filter(|t| matches!(t, Touch::Up(_))).count()
                };
                if ups != shown && ups < pages.len() {
                    turning.at().tree = Some(pages[ups].clone());
                    shown = ups;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        Self {
            folder,
            phone,
            address,
            asked: Arc::default(),
        }
    }

    /// Somebody at the terminal who always says this.
    fn person(&self, says: bool) -> Box<Agree> {
        let asked = self.asked.clone();
        Box::new(move |question| {
            asked.lock().unwrap().push(question);
            Box::pin(async move { says })
        })
    }

    async fn run(&self, steps: &str, values: &[&str], person: Option<bool>) -> Answer {
        let own = Own::read(APP, steps).unwrap();
        let values: Vec<String> = values.iter().map(|v| (*v).into()).collect();
        let person = person.map(|says| self.person(says));
        let dir = &self.folder.0;
        own::run(dir, &self.address, &own, &values, false, person.as_deref())
            .await
            .unwrap()
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

fn code(answer: &Answer) -> &str {
    answer.reason.as_ref().map_or("", |why| &why.code)
}

fn message(answer: &Answer) -> &str {
    answer.reason.as_ref().map_or("", |why| &why.message)
}

#[tokio::test(flavor = "multi_thread")]
async fn every_step_is_done_on_the_page_that_it_names() {
    let on = Setup::new(&[
        page(&[("Notes", TEXT), ("New", BUTTON)]),
        page(&[("Body", FIELD), ("Save", BUTTON)]),
        page(&[("Body", FIELD | FOCUSED), ("Save", BUTTON)]),
        page(&[("Saved", TEXT)]),
    ])
    .await;
    let steps = "see --type text --name Notes\ntap --type button --name New\n\
                 tap --type text_field --name Body\ntype {text} --name Body --keyboard english\n\
                 tap --type button --name Save\nsee --type text --name Saved";
    let answer = on.run(steps, &["hello"], None).await;
    assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
    assert_eq!((answer.done, on.phone.taps()), (Some(6), 3));
    assert_eq!(on.phone.at().keys, 5);
    assert_eq!(on.phone.at().launched, [APP]);
}

/// Pairs that a picture could not tell apart.
#[tokio::test(flavor = "multi_thread")]
async fn a_button_with_another_name_is_never_pressed() {
    let pairs = [
        ("Save", "Delete"),
        ("Cancel", "Send money"),
        ("Pay $10", "Pay $90"),
        ("Turn On", "Turn Off"),
    ];
    let each = pairs.map(|(wanted, there)| async move {
        let on = Setup::new(&[page(&[(there, BUTTON), (wanted, TEXT)])]).await;
        let steps = format!("tap --type button --name '{wanted}'");
        let answer = on.run(&steps, &[], Some(true)).await;
        assert_eq!(answer.outcome, Ending::NotSent);
        assert_eq!(code(&answer), "screen_differs");
        let why = message(&answer);
        assert!(
            why.contains(&format!("step 1 (tap button \"{wanted}\")")),
            "{why}"
        );
        let there = format!("button \"{there}\"");
        assert!(answer.screen.unwrap().contains(&there));
        assert_eq!((on.phone.taps(), on.asked()), (0, 0));
    });
    let [a, b, c, d] = each;
    tokio::join!(a, b, c, d);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_at_the_step_where_the_screen_is_another_one() {
    let first = || page(&[("New", BUTTON)]);
    let steps = "tap --type button --name New\nsee --type text --name 'Save it?'\n\
                 tap --type button --name OK";
    let cases = [
        // The same button of another question.
        (page(&[("Delete it?", TEXT), ("OK", BUTTON)]), "step 2"),
        // Two of them.
        (
            page(&[("Save it?", TEXT), ("OK", BUTTON), ("OK", BUTTON)]),
            "step 3",
        ),
        (
            page(&[("Save it?", TEXT), ("OK", BUTTON | 1 << 8)]),
            "turned off",
        ),
    ];
    let each = cases.map(|(second, why)| async move {
        let on = Setup::new(&[first(), second]).await;
        let answer = on.run(steps, &[], None).await;
        assert_eq!(answer.outcome, Ending::Partial, "{why}");
        assert_eq!(code(&answer), "screen_differs");
        assert!(message(&answer).contains(why), "{:?}", answer.reason);
        assert_eq!((answer.done, on.phone.taps()), (Some(1), 1));
    });
    let [a, b, c] = each;
    tokio::join!(a, b, c);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_comes_a_little_later_is_waited_for() {
    let on = Setup::new(&[page(&[("Loading", TEXT)])]).await;
    let phone = on.phone.clone();
    let later = async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        phone.at().tree = Some(page(&[("New", BUTTON)]));
    };
    let (answer, ()) = tokio::join!(on.run("tap --type button --name New", &[], None), later);
    assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
    assert_eq!(on.phone.taps(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_undone_needs_a_person_each_time() {
    let steps = "tap --type button --name New\ntap --type button --name Send";
    let pages = [page(&[("New", BUTTON)]), page(&[("Send", BUTTON)])];
    let on = Setup::new(&pages).await;
    // Nobody is there, so not even the app is opened.
    let answer = on.run(steps, &[], None).await;
    assert_eq!(answer.outcome, Ending::NotSent);
    assert_eq!((code(&answer), answer.done), ("needs_person", Some(0)));
    assert!(message(&answer).contains("step 2"), "{:?}", answer.reason);
    assert!(on.phone.at().launched.is_empty());

    let answer = on.run(steps, &[], Some(false)).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Partial, "stopped")
    );
    assert_eq!((on.phone.taps(), on.asked()), (1, 1));

    let on = Setup::new(&pages).await;
    let answer = on.run(steps, &[], Some(true)).await;
    assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
    assert_eq!((on.phone.taps(), on.asked()), (2, 1));

    // Also when only the owner knows.
    let on = Setup::new(&[page(&[("Go", BUTTON)])]).await;
    let answer = on.run("tap --type button --name Go --ask", &[], None).await;
    assert_eq!(code(&answer), "needs_person");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_screen_that_changed_after_the_question_is_not_tapped() {
    let pay = |amount: &str| page(&[(amount, TEXT), ("Pay", BUTTON)]);
    let on = Setup::new(&[pay("$10")]).await;
    let phone = on.phone.clone();
    let agree: Box<Agree> = Box::new(move |_| {
        phone.at().tree = Some(page(&[("$90", TEXT), ("Pay", BUTTON)]));
        Box::pin(async { true })
    });
    let own = Own::read(APP, "tap --type button --name Pay").unwrap();
    let answer = own::run(&on.folder.0, &on.address, &own, &[], false, Some(&*agree))
        .await
        .unwrap();
    assert_eq!(answer.outcome, Ending::NotSent);
    assert_eq!((code(&answer), on.phone.taps()), ("screen_changed", 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn text_goes_only_into_the_field_that_has_the_keyboard() {
    let steps = "tap --type text_field --name Body\ntype {text} --name Body --keyboard english";
    let on = Setup::new(&[
        page(&[("Body", FIELD), ("Other", FIELD)]),
        page(&[("Body", FIELD), ("Other", FIELD | FOCUSED)]),
    ])
    .await;
    let answer = on.run(steps, &["private words"], None).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Partial, "screen_differs")
    );
    assert_eq!(on.phone.at().keys, 0);
    let all = format!("{answer:?}");
    assert!(!all.contains("private"), "{all}");
    // A value is missing, or one too many.
    let own = Own::read(APP, steps).unwrap();
    for values in [vec![], vec!["private".into(), "words".into()]] {
        let why = own::run(&on.folder.0, &on.address, &own, &values, false, None).await;
        let why = why.unwrap_err().to_string();
        assert!(why.contains("text") && !why.contains("private"), "{why}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rules_of_the_owner_count_in_the_middle_too() {
    let steps = "tap --type button --name New\ntap --type button --name Save";
    let pages = [
        page(&[("New", BUTTON)]),
        page(&[("Save", BUTTON), ("Secret", BUTTON)]),
    ];
    let each = ["taken_over", "protected", "screen_differs"].map(|wanted| {
        let pages = pages.clone();
        async move {
            let on = Setup::new(&pages).await;
            let change = async {
                while on.phone.taps() == 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                match wanted {
                    "taken_over" => on.folder.rules(true),
                    "protected" => on.phone.at().front = Front::App(BANK.into()),
                    _ => on.phone.at().front = Front::App("com.example.other".into()),
                }
            };
            let (answer, ()) = tokio::join!(on.run(steps, &[], None), change);
            assert_eq!(on.phone.taps(), 1, "{wanted}");
            assert!(
                matches!(
                    answer.outcome,
                    Ending::Partial | Ending::Unknown | Ending::NotSent
                ),
                "{answer:?}"
            );
            assert!(!format!("{answer:?}").contains("Secret"), "{answer:?}");
            if wanted == "screen_differs" {
                assert!(message(&answer).contains("another app"), "{answer:?}");
            }
        }
    });
    let [a, b, c] = each;
    tokio::join!(a, b, c);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_person_makes_and_removes_them_and_anybody_can_use_them() {
    let on = Setup::new(&[page(&[("New", BUTTON)])]).await;
    let dir = &on.folder.0;
    let steps = dir.join("steps.txt");
    std::fs::write(&steps, "tap --type button --name New\n").unwrap();
    let steps = steps.to_str().unwrap();
    // This test has no terminal, like an agent.
    let save = ["preset", "save", "note", steps, "--app", APP];
    let out = run(&on.folder, &save).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("only the owner"));
    assert!(!dir.join("presets").exists());

    let own = Own::read(APP, "tap --type button --name New").unwrap();
    assert!(
        own::save(dir, "calc", &own, Some(&*on.person(true)))
            .await
            .is_err()
    );
    assert!(
        own::save(dir, "Calc", &own, Some(&*on.person(true)))
            .await
            .is_err()
    );
    assert!(
        own::save(dir, "../x", &own, Some(&*on.person(true)))
            .await
            .is_err()
    );
    assert!(
        !own::save(dir, "note", &own, Some(&*on.person(false)))
            .await
            .unwrap()
    );
    assert!(own::list(dir).is_empty());
    assert!(
        own::save(dir, "note", &own, Some(&*on.person(true)))
            .await
            .unwrap()
    );

    let list = run(&on.folder, &["preset", "list"]).await;
    assert!(text(&list.stdout).contains("note  yours, 1 steps in com.example.notes"));
    let show = run(&on.folder, &["preset", "show", "note"]).await;
    assert!(text(&show.stdout).contains("1. tap button \"New\""));
    let help = run(&on.folder, &["help", "--json"]).await;
    assert!(text(&help.stdout).contains("yours, 1 steps"));
    let out = run(&on.folder, &["do", "note"]).await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert_eq!(on.phone.taps(), 1);
    let out = run(&on.folder, &["preset", "check", "note"]).await;
    assert!(text(&out.stderr).contains("only built-in presets"));

    // Whoever changes the file does not get around the question.
    let file = dir.join("presets").join("note.json");
    let changed = std::fs::read_to_string(&file)
        .unwrap()
        .replace("New", "Delete");
    std::fs::write(&file, changed).unwrap();
    let out = run(&on.folder, &["do", "note"]).await;
    assert_eq!(out.status.code(), Some(3));
    assert!(text(&out.stdout).contains("needs_person"));

    let out = run(&on.folder, &["preset", "remove", "note"]).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        own::remove(dir, "note", Some(&*on.person(true)))
            .await
            .unwrap()
    );
    let out = run(&on.folder, &["do", "note"]).await;
    assert!(text(&out.stderr).contains("no such preset"));
}
