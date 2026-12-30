//! Presets of the owner, which name buttons, against a pretend iPhone.

#[macro_use]
mod common;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{APP, BANK, Fake, Folder, keep, run, text};
use orchardhand::{
    cli::{
        answer::{Answer, Ending},
        own::{self, Own, Person},
        revealed,
        saved::Address,
        setup::words::Language,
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
    fn person(&self, says: bool) -> Box<Person> {
        self.says(if says { &["y"] } else { &["n"] })
    }

    /// Somebody who answers one question after the other, and the last ones the same.
    /// Leaves at an empty list.
    fn says(&self, lines: &[&str]) -> Box<Person> {
        let asked = self.asked.clone();
        let lines: Vec<String> = lines.iter().map(|line| (*line).into()).collect();
        let next = Mutex::new(0);
        Box::new(Person::new(Language::English, move |question| {
            asked.lock().unwrap().push(question);
            let mut next = next.lock().unwrap();
            let line = lines.get(*next).or(lines.last()).cloned();
            *next += 1;
            Box::pin(async move { line })
        }))
    }

    fn last_question(&self) -> String {
        self.asked.lock().unwrap().last().cloned().unwrap()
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

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_sees_which_preset_stopped_fitting() {
    let steps = "tap --type button --name New";
    let old = [page(&[("New", BUTTON), ("Mina Park", TEXT)])];
    let on = Setup::new(&old).await;
    let dir = &on.folder.0;
    Own::read(APP, steps).unwrap().save(dir, "note").unwrap();
    let file = dir.join("presets/note.json");
    let saved = std::fs::read(&file).unwrap();
    let does = async || {
        let own = Own::load(dir, "note").unwrap();
        own::run(dir, &on.address, &own, &[], false, None)
            .await
            .unwrap()
    };
    let listed = || own::list_with_uses(dir)[0].1.clone();
    let before = listed();
    assert!(
        !before.contains("worked") && !before.contains('!'),
        "{before}"
    );
    assert_eq!(does().await.outcome, Ending::Sent);
    assert!(listed().contains("worked once"), "{}", listed());

    // Neither an owner who has control nor another app says anything about the preset.
    on.folder.rules(true);
    assert_ne!(does().await.outcome, Ending::Sent);
    on.folder.rules(false);
    on.phone.at().front_after_tree = Some(Front::App("com.example.other".into()));
    let answer = does().await;
    assert_eq!(code(&answer), "screen_differs");
    assert!(message(&answer).contains("another app"), "{answer:?}");
    assert!(!listed().contains('!'), "{}", listed());
    assert!(listed().contains("worked once"), "{}", listed());

    on.phone.at().tree = Some(page(&[("Write", BUTTON), ("Mina Park", TEXT)]));
    assert_eq!(code(&does().await), "screen_differs");
    assert!(
        listed().contains("! step 1 did not fit the last time"),
        "{}",
        listed()
    );
    let shown = own::show(dir, "note").unwrap();
    assert!(shown.contains("The preset was not changed"), "{shown}");
    // A walk does the same steps, so it counts too.
    let own = Own::load(dir, "note").unwrap();
    let (answer, _) = own::walk::walk(dir, &on.address, &own, &[], None)
        .await
        .unwrap();
    assert_eq!(code(&answer), "screen_differs");
    assert!(listed().contains("the last 2 times"), "{}", listed());
    // Nothing of the screen is kept, and an older ohand can still read the preset.
    let kept = std::fs::read_to_string(dir.join("preset-uses/note.json")).unwrap();
    assert!(!kept.contains("Mina") && !kept.contains("Write"), "{kept}");
    assert_eq!(std::fs::read(&file).unwrap(), saved);

    let yes = on.person(true);
    assert!(own::remove(dir, "note", Some(&*yes)).await.unwrap());
    assert!(!dir.join("preset-uses/note.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preset_that_stopped_fitting_needs_a_person_until_it_works_again() {
    let (fits, differs) = (page(&[("New", BUTTON)]), page(&[("Write", BUTTON)]));
    let on = Setup::new(std::slice::from_ref(&fits)).await;
    let dir = &on.folder.0;
    let steps = "tap --type button --name New";
    Own::read(APP, steps).unwrap().save(dir, "note").unwrap();
    let yes = on.person(true);
    assert!(revealed::reveal(dir, "note", Some(&*yes)).await.unwrap());
    let does = async |tree: &RawTree, person: Option<&Person>| {
        on.phone.at().tree = Some(tree.clone());
        let own = Own::load(dir, "note").unwrap();
        own::run(dir, &on.address, &own, &[], false, person)
            .await
            .unwrap()
    };
    let is_refused = async || {
        let launched = on.phone.at().launched.len();
        let answer = does(&fits, None).await;
        assert_eq!(on.phone.at().launched.len(), launched, "nothing is sent");
        assert_eq!(code(&answer), "needs_person");
        message(&answer).to_owned()
    };
    on.phone.at().version = Some("1.0".into());
    assert_eq!(does(&fits, None).await.outcome, Ending::Sent);
    // It is known for a day.
    assert_eq!(does(&fits, None).await.outcome, Ending::Sent);
    assert_eq!(on.phone.at().lists, 1);

    for _ in 0..2 {
        assert_eq!(code(&does(&differs, None).await), "screen_differs");
        assert_eq!(revealed::list(dir).len(), 1);
    }
    assert_eq!(code(&does(&differs, None).await), "screen_differs");
    assert!(is_refused().await.contains("the last 3 times"));
    // Agents hear nothing of it, and what the owner chose stays.
    assert!(revealed::list(dir).is_empty());
    let listed = own::list_with_uses(dir)[0].1.clone();
    assert!(listed.contains("not trusted until it works"), "{listed}");
    assert_eq!(does(&fits, Some(&*yes)).await.outcome, Ending::Sent);
    assert_eq!(does(&fits, None).await.outcome, Ending::Sent);
    assert_eq!(revealed::list(dir).len(), 1);

    // After an update, once is enough. An update alone changes nothing.
    on.phone.at().version = Some("2.0".into());
    assert_eq!(does(&fits, None).await.outcome, Ending::Sent);
    assert_eq!(code(&does(&differs, None).await), "screen_differs");
    assert!(is_refused().await.contains("the app was updated"));
    assert!(revealed::list(dir).is_empty());
    let shown = own::show(dir, "note").unwrap();
    assert!(shown.contains("the app was updated"), "{shown}");
    assert_eq!(does(&fits, Some(&*yes)).await.outcome, Ending::Sent);
    assert_eq!(does(&fits, None).await.outcome, Ending::Sent);
    // It worked with this version, so once is not enough any more. Nobody asked for that.
    let lists = on.phone.at().lists;
    assert_eq!(does(&fits, None).await.outcome, Ending::Sent);
    assert_eq!(on.phone.at().lists, lists);
    assert_eq!(code(&does(&differs, None).await), "screen_differs");
    assert_eq!(revealed::list(dir).len(), 1);
    assert_eq!(does(&fits, None).await.outcome, Ending::Sent);

    // Only the times of what worked are kept, and they go with the preset.
    let stats = async || text(&run(&on.folder, &["stats"]).await.stdout);
    let shown = stats().await;
    let line = shown
        .lines()
        .find(|line| line.starts_with("note  preset: "));
    assert!(
        line.is_some_and(|line| line.ends_with(" at first, worked 9 times")),
        "{shown}"
    );
    assert!(own::remove(dir, "note", Some(&*yes)).await.unwrap());
    assert!(!stats().await.contains("note  preset"));
}

/// A question can be there for long, and meanwhile the owner can save other steps.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_old_steps_writes_nothing_about_the_new_ones() {
    let on = Setup::new(&[page(&[("New", BUTTON)])]).await;
    let dir = &on.folder.0;
    let save = |step: &str| Own::read(APP, step).unwrap().save(dir, "note").unwrap();
    let record = || std::fs::read_to_string(dir.join("preset-uses/note.json")).ok();
    for is_removed in [false, true] {
        save("tap --ask --type button --name New");
        let old = Own::load(dir, "note").unwrap();
        let (asked, mut asks) = tokio::sync::mpsc::unbounded_channel();
        let person = Person::new(Language::English, move |_| {
            let (answers, answer) = tokio::sync::oneshot::channel();
            asked.send(answers).unwrap();
            Box::pin(async move { answer.await.ok() })
        });
        let running = own::run(dir, &on.address, &old, &[], false, Some(&person));
        let (answer, before) = tokio::join!(running, async {
            let answers: tokio::sync::oneshot::Sender<String> = asks.recv().await.unwrap();
            save("tap --type button --name Gone");
            if is_removed {
                let yes = on.person(true);
                assert!(own::remove(dir, "note", Some(&*yes)).await.unwrap());
            } else {
                let new = Own::load(dir, "note").unwrap();
                let answer = own::run(dir, &on.address, &new, &[], false, None).await;
                assert_eq!(code(&answer.unwrap()), "screen_differs");
            }
            let before = record();
            // After another run it would not go on anyway.
            let says = if is_removed { "y" } else { "n" };
            answers.send(says.into()).unwrap();
            before
        });
        let has_worked = answer.unwrap().outcome == Ending::Sent;
        assert_eq!((has_worked, before.is_none()), (is_removed, is_removed));
        assert_eq!(record(), before);
        let stats = text(&run(&on.folder, &["stats"]).await.stdout);
        assert!(!stats.contains("note  preset"), "{stats}");
    }
}

/// What is there now, what the owner says, and what the preset holds after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_similar_name_is_only_saved_after_the_owner_agrees() {
    let does = async |old: &str, there: &[(&str, u64)], says: Option<&[&str]>| {
        let on = Setup::new(&[page(there)]).await;
        let dir = &on.folder.0;
        let steps = format!("tap --type button --name '{old}'\nsee --type text --name Done");
        Own::read(APP, &steps).unwrap().save(dir, "note").unwrap();
        let yes = on.person(true);
        assert!(revealed::reveal(dir, "note", Some(&*yes)).await.unwrap());
        let before = std::fs::read(dir.join("presets/note.json")).unwrap();
        let own = Own::load(dir, "note").unwrap();
        let person = says.map(|says| on.says(says));
        let answer = own::run(dir, &on.address, &own, &[], false, person.as_deref())
            .await
            .unwrap();
        assert_eq!(code(&answer), "screen_differs");
        assert_eq!((answer.done, on.phone.taps()), (Some(0), 0));
        let after = std::fs::read(dir.join("presets/note.json")).unwrap();
        (on, before == after)
    };
    let new = [("New note", BUTTON), ("Mina Park", TEXT)];
    let (agreed, refused, left, nobody, two) = tokio::join!(
        does("New", &new, Some(&["y"])),
        does("New", &new, Some(&[""])),
        does("New", &new, Some(&[])),
        does("New", &new, None),
        does(
            "New",
            &[("New note", BUTTON), ("New chat", BUTTON)],
            Some(&["y"])
        ),
    );
    let (on, is_same) = agreed;
    assert!(!is_same);
    let question = on.last_question();
    assert!(
        question.contains("saved: tap --type button --name 'New'\n"),
        "{question}"
    );
    assert!(
        question.contains("now:   tap --type button --name=\"New note\"\n"),
        "{question}"
    );
    let dir = &on.folder.0;
    let shown = own::show(dir, "note").unwrap();
    assert!(shown.contains("1. tap button \"New note\""), "{shown}");
    assert!(shown.contains("2. see text \"Done\""), "{shown}");
    assert!(shown.contains("Agents see its name"), "{shown}");
    assert!(!shown.contains("did not fit"), "{shown}");

    for (on, is_same) in [refused, left, nobody, two] {
        assert!(is_same);
        let kept = std::fs::read_to_string(on.folder.0.join("preset-uses/note.json")).unwrap();
        assert!(!kept.contains("New") && !kept.contains("Mina"), "{kept}");
    }

    let pairs = [
        ("Save", "Delete"),
        ("Send", "Send money"),
        ("Turn On", "Turn Off"),
    ];
    let does = &does;
    let each =
        pairs.map(|(old, there)| async move { does(old, &[(there, BUTTON)], Some(&["y"])).await });
    let [a, b, c] = each;
    let (a, b, c) = tokio::join!(a, b, c);
    for (on, is_same) in [a, b, c] {
        assert!(is_same);
        // Only the one before the run.
        assert_eq!(on.asked(), 1);
    }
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

/// A reading of one section would miss these.
#[tokio::test(flavor = "multi_thread")]
async fn it_looks_at_the_whole_screen_and_not_at_one_section() {
    const HEADING: u64 = 1 << 16;
    let near = [("Chats", HEADING), ("Next", BUTTON), ("More", HEADING)];
    let steps = "see --type heading --name Chats\ntap --type button --name Next";
    let with = async |other: (&str, u64)| {
        let on = Setup::new(&[page(&[&near[..], &[other]].concat())]).await;
        let answer = on.run(steps, &[], None).await;
        (answer.outcome, code(&answer).to_owned(), on.phone.taps())
    };
    let (fine, twice, risky) = tokio::join!(
        with(("Three new ones", TEXT)),
        with(("Next", BUTTON)),
        with(("All messages will be deleted", TEXT))
    );
    assert_eq!(fine, (Ending::Sent, String::new(), 1));
    assert_eq!(twice, (Ending::NotSent, "screen_differs".into(), 0));
    assert_eq!(risky, (Ending::NotSent, "needs_person".into(), 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_at_the_step_where_the_screen_is_another_one() {
    let first = || page(&[("New", BUTTON)]);
    let steps = "tap --type button --name New\nsee --type text --name 'Save it?'\n\
                 tap --type button --name Continue";
    let cases = [
        // The same button of another question.
        (
            page(&[("Delete it?", TEXT), ("Continue", BUTTON)]),
            "step 2",
        ),
        // Two of them.
        (
            page(&[
                ("Save it?", TEXT),
                ("Continue", BUTTON),
                ("Continue", BUTTON),
            ]),
            "step 3",
        ),
        (
            page(&[("Save it?", TEXT), ("Continue", BUTTON | 1 << 8)]),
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

/// The button of a question says only OK.
#[tokio::test(flavor = "multi_thread")]
async fn the_answer_to_a_question_needs_a_person() {
    let asking = page(&[("Delete this chat?", TEXT), ("OK", BUTTON)]);
    let steps = "see --type text --name 'Delete this chat?'\ntap --type button --name OK";
    let on = Setup::new(&[asking]).await;
    let answer = on.run(steps, &[], None).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "needs_person")
    );
    assert!(on.phone.at().launched.is_empty());
    let answer = on.run(steps, &[], Some(true)).await;
    assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
    let question = on.last_question();
    assert!(
        question.contains("The screen says \"Delete this chat?\""),
        "{question}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_like_cancel_needs_a_person_when_the_screen_asks_about_just_that() {
    let cases = [
        ("Cancel your subscription?", "Cancel", true),
        ("구독을 취소할까요?", "취소", true),
        ("Keep your subscription?", "No", true),
        ("Delete this chat?", "Cancel", false),
        ("Delete this chat?", "No", false),
        ("Notes", "Cancel", false),
        // Other buttons are left to who saves the preset.
        ("Cancel your subscription?", "Family", false),
    ];
    for (text, name, needs_person) in cases {
        let steps = format!("tap --type button --name {name}");
        let things = [page(&[(text, TEXT), (name, BUTTON)])];
        let on = Setup::new(&things).await;
        let answer = on.run(&steps, &[], None).await;
        let ending = match needs_person {
            true => Ending::NotSent,
            false => Ending::Sent,
        };
        let got = (answer.outcome, on.phone.taps());
        assert_eq!(got, (ending, usize::from(!needs_person)), "{text}");
        if needs_person {
            assert_eq!(code(&answer), "needs_person");
            let on = Setup::new(&things).await;
            let answer = on.run(&steps, &[], Some(true)).await;
            assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
            assert!(on.last_question().contains(text));
        }
    }
}

/// The steps do not say it, but the screen does.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_like_next_needs_a_person_when_the_screen_says_something_risky() {
    let steps = "tap --type button --name New\nsee --type heading --name Chats\n\
                 tap --type button --name Next";
    let heading = 1 << 16;
    let second = |text: &str| page(&[("Chats", heading), (text, TEXT), ("Next", BUTTON)]);
    let pages = |text: &str| [page(&[("New", BUTTON)]), second(text)];
    let risky = async {
        let on = Setup::new(&pages("All messages will be deleted")).await;
        let answer = on.run(steps, &[], None).await;
        assert_eq!(
            (answer.outcome, code(&answer), answer.done),
            (Ending::Partial, "needs_person", Some(1))
        );
        assert_eq!(on.phone.taps(), 1);
        let on = Setup::new(&pages("All messages will be deleted")).await;
        let answer = on.run(steps, &[], Some(true)).await;
        assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
        assert!(on.last_question().contains("will be deleted"));
    };
    let harmless = async {
        let on = Setup::new(&pages("Three new ones")).await;
        let answer = on.run(steps, &[], None).await;
        assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
        assert_eq!(on.phone.taps(), 2);
    };
    // Many apps always show the first ones.
    let social = [
        ("구독", BUTTON),
        ("댓글 12", BUTTON),
        ("공유", BUTTON),
        ("다음", BUTTON),
    ];
    let payment = [("결제 금액", TEXT), ("12,000원", TEXT), ("다음", BUTTON)];
    let next = async |see: &str, things: &[(&str, u64)]| {
        let on = Setup::new(&[page(things)]).await;
        let steps = format!("see {see}\ntap --type button --name 다음");
        let answer = on.run(&steps, &[], None).await;
        (answer.outcome, on.phone.taps())
    };
    // None of them is in a step.
    let around = [
        "Cancel your order?",
        "주문을 확정할까요?",
        "Your card will be charged",
        "削除しますか",
    ];
    for text in around {
        let things = [(text, TEXT), ("다음", BUTTON)];
        let there = next("--type button --name 다음", &things).await;
        assert_eq!(there, (Ending::NotSent, 0), "{text}");
    }
    let ((), (), social, payment) = tokio::join!(
        risky,
        harmless,
        next("--type button --name 구독", &social),
        next("--type text --name '결제 금액'", &payment)
    );
    assert_eq!(social, (Ending::Sent, 1));
    assert_eq!(payment, (Ending::NotSent, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_shows_what_is_tapped_without_a_question_and_can_change_it() {
    let on = Setup::new(&[page(&[("New", BUTTON)])]).await;
    let dir = &on.folder.0;
    let own = || {
        let steps = "tap --type button --name New\ntap --type button --name Enviar\n\
                     tap --type button --name Guardar";
        Own::read(APP, steps).unwrap()
    };
    // They leave, or do not agree in the end.
    for lines in [&[][..], &["", "n"], &["", ""], &["3", "", "no"]] {
        let person = on.says(lines);
        assert!(!own::save(dir, "note", own(), Some(&*person)).await.unwrap());
        assert!(own::list(dir).is_empty());
    }
    on.asked.lock().unwrap().clear();
    let person = on.says(&["2", "3", "", "y"]);
    assert!(own::save(dir, "note", own(), Some(&*person)).await.unwrap());
    let asked = on.asked.lock().unwrap().clone();
    let listed = |question: &str| {
        let list = question
            .split("without asking you:\n")
            .nth(1)
            .unwrap()
            .to_owned();
        ["1. tap", "2. tap", "3. tap"].map(|step| list.contains(step))
    };
    assert_eq!(asked.len(), 4);
    assert_eq!(listed(&asked[0]), [true, false, true]);
    assert!(
        asked[1].contains("2 is none of these steps"),
        "{}",
        asked[1]
    );
    assert_eq!(listed(&asked[2]), [true, false, false]);
    assert!(asked[3].contains("Save it as note?"));
    let answer = run(&on.folder, &["preset", "show", "note"]).await;
    let shown = text(&answer.stdout);
    assert!(
        shown.contains("3. tap button \"Guardar\"   ! asks a person"),
        "{shown}"
    );
}

/// Not in the history, and in no other file.
#[tokio::test(flavor = "multi_thread")]
async fn the_text_of_a_preset_is_stored_nowhere() {
    let on = Setup::new(&[page(&[("Body", FIELD)]), page(&[("Body", FIELD | FOCUSED)])]).await;
    let dir = &on.folder.0;
    let steps = "tap --type text_field --name Body\ntype {text} --name Body --keyboard english";
    let own = Own::read(APP, steps).unwrap();
    assert!(
        own::save(dir, "note", own, Some(&*on.says(&["", "y"])))
            .await
            .unwrap()
    );
    let sent = run(&on.folder, &["do", "note", "hunter2 words"]).await;
    assert_eq!(sent.status.code(), Some(0), "{}", text(&sent.stdout));
    assert!(on.phone.at().keys > 0);
    // The field has the keyboard already, and then the name of it is gone.
    on.phone.at().tree = Some(page(&[("Other", FIELD)]));
    let refused = run(&on.folder, &["do", "note", "hunter2 words"]).await;
    assert!(!refused.status.success());
    run(&on.folder, &["do", "note", "hunter2", "words"]).await;

    let history = run(&on.folder, &["history"]).await;
    let history = text(&history.stdout);
    assert_eq!(history.matches(" do ").count(), 3, "{history}");
    let mut folders = vec![dir.clone()];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                let data = match std::fs::read(entry.path()) {
                    // Windows lets nobody read a file that is locked.
                    Err(_)
                        if cfg!(windows) && entry.path().extension() == Some("lock".as_ref()) =>
                    {
                        continue;
                    }
                    data => data.unwrap(),
                };
                let data = String::from_utf8_lossy(&data);
                assert!(!data.contains("hunter2"), "{:?}", entry.path());
                files += 1;
            }
        }
    }
    assert!(files > 2);
}

/// They may listen to it, so every question is whole sentences that say what to press.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_who_speaks_korean_is_asked_in_korean() {
    let on = Setup::new(&[page(&[("Delete this chat?", TEXT), ("OK", BUTTON)])]).await;
    let dir = &on.folder.0;
    let heard = Arc::new(Mutex::new(Vec::new()));
    let person = |answers: &[&str]| {
        let answers: Vec<String> = answers.iter().rev().map(|a| (*a).into()).collect();
        let (answers, heard) = (Mutex::new(answers), heard.clone());
        Person::new(Language::Korean, move |question| {
            heard.lock().unwrap().push(question);
            let answer = answers.lock().unwrap().pop();
            Box::pin(async move { answer })
        })
    };
    let own = || {
        let steps = "see --type text --name \"Delete this chat?\"\ntap --type button --name OK";
        Own::read(APP, steps).unwrap()
    };
    let plain = Own::read(APP, "tap --type button --name New").unwrap();
    assert!(
        own::save(dir, "new", plain, Some(&person(&["7", "1", "y"])))
            .await
            .unwrap()
    );
    let (own, says_no) = (own(), person(&["n"]));
    let no = person(&["n"]);
    assert!(!revealed::reveal(dir, "new", Some(&no)).await.unwrap());
    let answer = own::run(dir, &on.address, &own, &[], false, Some(&says_no));
    assert_eq!(answer.await.unwrap().outcome, Ending::NotSent);
    assert_eq!(on.phone.taps(), 0);
    assert!(
        own::remove(dir, "new", Some(&person(&["y"])))
            .await
            .unwrap()
    );

    let heard = heard.lock().unwrap().clone();
    let expected: [&[&str]; 6] = [
        &[
            "1단계에서는 \"New\" 항목을 누릅니다.",
            "묻지 않고 누릅니다",
            "없으면 Return만",
        ],
        &["7: 이 단계들 가운데 없는 번호입니다."],
        &[
            "누르기 전에 매번 묻습니다.",
            "new 이름으로 저장할까요?",
            "y를 넣고 Return",
        ],
        &["받는 값이 없다는 것을", "에이전트에게 보여 줄까요?"],
        &[
            "화면에 \"Delete this chat?\"라고",
            "되돌리지 못할 수 있습니다",
            "누를까요?",
        ],
        &["프리셋 new, 지울까요?", "y를 넣고 Return"],
    ];
    assert_eq!(heard.len(), expected.len(), "{heard:#?}");
    for (question, parts) in heard.iter().zip(expected) {
        for part in parts {
            assert!(question.contains(part), "{part}: {question}");
        }
        for line in question.lines() {
            assert!(line.trim_end().ends_with(['.', '?']), "{line}");
        }
        assert!(!question.contains("[y/N]"), "{question}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_screen_that_changed_after_the_question_is_not_tapped() {
    let pay = |amount: &str| page(&[(amount, TEXT), ("Pay", BUTTON)]);
    let on = Setup::new(&[pay("$10")]).await;
    let phone = on.phone.clone();
    let agree: Box<Person> = Box::new(Person::new(Language::English, move |_| {
        phone.at().tree = Some(page(&[("$90", TEXT), ("Pay", BUTTON)]));
        Box::pin(async { Some("y".into()) })
    }));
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
                wait_while!(on.phone.taps() == 0);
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

    let own = || Own::read(APP, "tap --type button --name New").unwrap();
    assert!(
        own::save(dir, "calc", own(), Some(&*on.says(&["", "y"])))
            .await
            .is_err()
    );
    assert!(
        own::save(dir, "Calc", own(), Some(&*on.says(&["", "y"])))
            .await
            .is_err()
    );
    assert!(
        own::save(dir, "../x", own(), Some(&*on.says(&["", "y"])))
            .await
            .is_err()
    );
    assert!(
        !own::save(dir, "note", own(), Some(&*on.says(&["", "n"])))
            .await
            .unwrap()
    );
    assert!(own::list(dir).is_empty());
    assert!(
        own::save(dir, "note", own(), Some(&*on.says(&["", "y"])))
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

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_key_with_one_digit_is_left_to_a_person() {
    let on = Setup::new(&[page(&[("8", BUTTON)])]).await;
    let dir = &on.folder.0;
    let own = Own::read(APP, "tap --type button --name Row").unwrap();
    own.save(dir, "row").unwrap();
    let file = dir.join("presets").join("row.json");
    let changed = std::fs::read_to_string(&file).unwrap().replace("Row", "8");
    std::fs::write(&file, changed).unwrap();
    let out = run(&on.folder, &["do", "row"]).await;
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "{said}");
    assert!(
        said.contains("digit_key") && said.contains("Ask the person"),
        "{said}"
    );
    let said = said + &text(&out.stderr);
    assert!(said.contains("step 1: ") && !said.contains('8'), "{said}");
    assert!(on.phone.at().launched.is_empty());
    assert_eq!(on.phone.taps(), 0);
    // The owner can still look at it and remove it.
    let show = run(&on.folder, &["preset", "show", "row"]).await;
    assert!(text(&show.stdout).contains("a person has to tap this key"));
    let removed = own::remove(dir, "row", Some(&*on.person(true))).await;
    assert!(removed.unwrap());
}

/// Saves these steps as `mine` and compares them with the screen. Gives the exit code
/// and what it printed.
async fn check(on: &Setup, steps: &str) -> (Option<i32>, String) {
    let own = Own::read(APP, steps).unwrap();
    own.save(&on.folder.0, "mine").unwrap();
    let output = run(&on.folder, &["preset", "check", "mine"]).await;
    let said = text(&output.stdout) + &text(&output.stderr);
    (output.status.code(), said)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_compares_only_what_this_screen_can_tell() {
    let on = Setup::new(&[page(&[
        ("Notes", TEXT),
        ("New", BUTTON),
        // The page after the first tap could look different.
        ("Body", FIELD | FOCUSED),
    ])])
    .await;
    let steps = "see --type text --name Notes\ntap --type button --name New\n\
                 type {text} --name Body --keyboard english\ntap --type button --name Send\n\
                 see --type text --name Sent";
    let (code, said) = check(&on, steps).await;
    assert_eq!(code, Some(0), "{said}");
    let lines: Vec<_> = said.lines().collect();
    assert_eq!(lines[0], "1. see text \"Notes\": fits");
    assert_eq!(lines[1], "2. tap button \"New\": fits");
    for later in &lines[2..5] {
        assert!(
            later.contains(": cannot be told from this screen"),
            "{said}"
        );
    }
    assert!(lines[3].ends_with("! asks a person each time"), "{said}");
    assert_eq!(lines[5], "It fits up to step 2. The rest is not known.");
    assert_eq!((on.phone.taps(), on.phone.at().keys), (0, 0));
    assert!(on.phone.at().launched.is_empty());
    // Text is read twice when there are protected apps, but it does not wait for more.
    assert!(on.phone.at().trees <= 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_says_which_step_does_not_fit() {
    let steps = "see --type text --name Notes\ntap --type button --name New";
    let on = Setup::new(&[page(&[("New", BUTTON), ("New", BUTTON), ("Old", TEXT)])]).await;
    let (code, said) = check(&on, steps).await;
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("1. see text \"Notes\": does not fit, there is no"),
        "{said}"
    );
    assert!(
        said.contains("2. tap button \"New\": does not fit, 2 have the name"),
        "{said}"
    );
    assert!(
        said.contains("screen_differs") && said.contains("text \"Old\""),
        "{said}"
    );
    assert!(!said.contains("It fits"), "{said}");

    // Another app may show the same names, and what it shows is not told.
    on.phone.at().tree = Some(page(&[("Notes", TEXT), ("New", BUTTON), ("Secret", TEXT)]));
    on.phone.at().front = Front::App("com.example.other".into());
    let (code, said) = check(&on, steps).await;
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("another app is in front") && !said.contains("Secret"),
        "{said}"
    );
    assert_eq!(on.phone.taps(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_says_that_this_screen_would_make_it_ask() {
    let steps = "tap --type button --name Next\ntap --type button --name Next";
    let steps = steps.replace("tap", "see --type text --name Notes\ntap");
    let on = Setup::new(&[page(&[("Notes", TEXT), ("Next", BUTTON)])]).await;
    let (code, said) = check(&on, &steps).await;
    let lines: Vec<_> = said.lines().collect();
    assert_eq!((code, lines[1]), (Some(0), "2. tap button \"Next\": fits"));
    assert!(
        lines[3].ends_with("? asks if the screen has a word like delete"),
        "{said}"
    );
    let risky = page(&[("Notes", TEXT), ("Next", BUTTON), ("Pay $10", TEXT)]);
    on.phone.at().tree = Some(risky);
    let (_, said) = check(&on, &steps).await;
    assert!(
        said.contains("fits   ! asks a person on this screen"),
        "{said}"
    );

    // A name that ends something, when the screen asks about just that.
    let steps = "tap --type button --name Cancel\ntap --type button --name Cancel";
    let asks = page(&[("Cancel your subscription?", TEXT), ("Cancel", BUTTON)]);
    on.phone.at().tree = Some(asks);
    let (code, said) = check(&on, steps).await;
    let lines: Vec<_> = said.lines().collect();
    assert_eq!(code, Some(0), "{said}");
    assert!(
        lines[0].ends_with("fits   ! asks a person on this screen"),
        "{said}"
    );
    assert!(
        lines[1].ends_with("? asks if the screen asks about ending something"),
        "{said}"
    );
    on.phone.at().tree = Some(page(&[("Search", TEXT), ("Cancel", BUTTON)]));
    let (_, said) = check(&on, steps).await;
    assert!(said.contains("Cancel\": fits\n"), "{said}");
    assert_eq!((on.asked(), on.phone.taps()), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_follows_the_rules_of_a_reading() {
    let steps = "tap --type button --name New";
    let on = Setup::new(&[page(&[("New", BUTTON)])]).await;
    on.phone.at().front = Front::App(BANK.into());
    let (code, said) = check(&on, steps).await;
    assert!(
        code == Some(1) && said.contains("protected"),
        "{code:?} {said}"
    );
    assert!(!said.contains("1. tap"), "{said}");
    on.phone.at().front = Front::App(APP.into());
    on.folder.rules(true);
    let (code, said) = check(&on, steps).await;
    assert!(
        code == Some(1) && said.contains("taken_over"),
        "{code:?} {said}"
    );
    assert!(!said.contains("1. tap"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_walk_says_where_a_screen_reader_cannot_go_on() {
    use own::walk::{Reached, plain, walk};
    let on = Setup::new(&[
        page(&[("Notes", TEXT), ("New", BUTTON)]),
        page(&[("Body", FIELD), ("", BUTTON), ("Save", TEXT)]),
    ])
    .await;
    let steps = "tap --type button --name New\ntap --type button --name Save";
    let own = Own::read(APP, steps).unwrap();
    let (answer, walked) = walk(&on.folder.0, &on.address, &own, &[], None)
        .await
        .unwrap();
    // It ends like the same preset without this.
    assert_eq!((answer.outcome, answer.done), (Ending::Partial, Some(1)));
    assert_eq!((code(&answer), on.phone.taps()), ("screen_differs", 1));
    let reached: Vec<_> = walked.iter().map(|it| it.reached).collect();
    assert_eq!(reached, [Reached::Yes, Reached::No]);
    assert_eq!((walked[0].before, walked[0].changed), (Some(1), Some(true)));
    assert_eq!(walked[1].without_name, 1);
    let said = plain(&walked);
    assert!(said.contains("This name is there as text"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_walk_asks_and_refuses_like_the_preset() {
    use own::walk::{Reached, walk};
    let on = Setup::new(&[
        page(&[("Chat", TEXT), ("Send", BUTTON)]),
        page(&[("Chat", TEXT), ("Send", BUTTON)]),
    ])
    .await;
    let own = Own::read(APP, "tap --type button --name Send").unwrap();
    let go = async |person: Option<bool>| {
        let person = person.map(|says| on.person(says));
        walk(&on.folder.0, &on.address, &own, &[], person.as_deref())
            .await
            .unwrap()
    };
    let (answer, walked) = go(None).await;
    assert_eq!((code(&answer), on.phone.taps()), ("needs_person", 0));
    assert_eq!(walked[0].reached, Reached::NotKnown);
    let (answer, walked) = go(Some(false)).await;
    assert_eq!((answer.outcome, on.phone.taps()), (Ending::NotSent, 0));
    assert_eq!(walked[0].reached, Reached::NotKnown);
    let (answer, walked) = go(Some(true)).await;
    assert_eq!((answer.outcome, on.phone.taps()), (Ending::Sent, 1));
    // The screen says the same as before, which is worth a question.
    assert_eq!(walked[0].changed, Some(false));

    on.phone.at().front = Front::App(BANK.into());
    let taps = on.phone.taps();
    let bank = Own::read(BANK, "tap --type button --name New").unwrap();
    let (answer, walked) = walk(&on.folder.0, &on.address, &bank, &[], None)
        .await
        .unwrap();
    assert_eq!(answer.outcome, Ending::NotSent);
    assert_eq!(
        (walked[0].reached, on.phone.taps()),
        (Reached::NotKnown, taps)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preset_stops_when_the_same_button_reappears_the_other_way_up() {
    let mut left = page(&[("Notes", TEXT), ("New", BUTTON)]);
    left.orientation = Some(Orientation::LandscapeLeft);
    left.size = Some((800.0, 390.0));
    let mut right = left.clone();
    right.orientation = Some(Orientation::LandscapeRight);
    let on = Setup::new(&[left, right]).await;
    let steps = "tap --type button --name New\ntap --type button --name New";
    let answer = on.run(steps, &[], None).await;
    assert_eq!(answer.outcome, Ending::Partial, "{:?}", answer.reason);
    assert_eq!(code(&answer), "screen_turned");
    assert_eq!(on.phone.taps(), 1);
}
