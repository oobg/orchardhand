//! The owner's presets while the server runs, and others use the iPhone between two of
//! their requests.

use std::sync::atomic::AtomicUsize;

use super::{
    commands::{Both, both, folder},
    *,
};
use crate::cli::{
    answer::{Answer as Told, Ending, Key, Request},
    own::{self, Own},
    wire::{self, Listener},
};

const STEPS: &str = "tap --type button --name New\n\
                     type {text} --name Body --keyboard english\n\
                     tap --type button --name Compose";
/// The answers that it hears: opened, read, tapped, read, picture, read, typed.
const PICTURE: usize = 5;
const READ: usize = 6;
const TYPED: usize = 7;

pub(super) fn page(body: Option<&str>) -> RawTree {
    let button = 1;
    let field = 1 << 18 | 1 << 21;
    let things = [("New", button), ("Body", field), ("Compose", button)];
    let element = |(n, (name, traits)): (u8, (&str, u64))| RawElement {
        name: Some(name.into()),
        value: body.filter(|_| name == "Body").map(Into::into),
        frame: Some([20.0, 100.0 + 60.0 * f64::from(n), 300.0, 40.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    RawTree {
        size: Some((390.0, 844.0)),
        orientation: Some(crate::control::tree::Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements: (0..).zip(things).map(element).collect(),
        has_ended: true,
        ..RawTree::default()
    }
}

fn keys(phone: &Fake) -> usize {
    let actions = phone.actions();
    actions.iter().filter(|a| a.starts_with("key")).count()
}

/// Runs the preset with the text abc. `then` happens after each answer, with its number,
/// and before the preset hears it. Also gives how many requests there were.
async fn run(both: &Both, then: impl AsyncFn(usize, &Store)) -> (Told, usize) {
    // However slow this computer is.
    run_for(Duration::from_secs(600), both, then).await
}

async fn run_for(
    patience: Duration,
    both: &Both,
    then: impl AsyncFn(usize, &Store),
) -> (Told, usize) {
    // The preset asks here, and the server answers in its own folder.
    let dir = folder();
    let store = Store::open(&dir).unwrap();
    let mut listener = Listener::open(&dir).unwrap();
    let answers = AtomicUsize::new(0);
    let between = async {
        loop {
            let mut client = listener.accept().await.unwrap();
            // The first one only looks whether anybody listens.
            let Ok((asked, _)) = wire::receive::<Value>(&mut client).await else {
                continue;
            };
            let mut server = wire::connect(&both.dir).await.unwrap();
            wire::send(&mut server, &asked, &[]).await.unwrap();
            while let Ok((said, more)) = wire::receive::<Value>(&mut server).await {
                let is_done = said.get("done").is_some();
                if is_done {
                    then(answers.fetch_add(1, Ordering::SeqCst) + 1, &store).await;
                }
                // Whoever has the answer leaves, and the server waits for that.
                if wire::send(&mut client, &said, &more).await.is_err() || is_done {
                    break;
                }
            }
        }
    };
    let writes = async {
        wait_while!(keys(&both.server.phone) < 3);
        both.server.phone.shows(page(Some("abc")));
        std::future::pending::<()>().await;
    };
    let own = Own::read(APP, STEPS).unwrap().waits_for(patience);
    let values = ["abc".to_owned()];
    let answer = tokio::select! {
        answer = own::run(&dir, &both.address, &own, &values, false, None) => answer.unwrap(),
        () = between => unreachable!("never ends"),
        () = writes => unreachable!("never ends"),
    };
    let _ = std::fs::remove_dir_all(&dir);
    (answer, answers.load(Ordering::SeqCst))
}

async fn ready() -> Both {
    let phone = Fake::default();
    phone.shows(page(None));
    both(phone).await
}

fn code(answer: &Told) -> &str {
    answer.reason.as_ref().map_or("", |why| &why.code)
}

async fn agent_opens(both: &Both) {
    let opened = both.server.outcome("iphone_open_app", open_app()).await;
    assert_eq!(opened, ("sent".into(), false));
    both.server.phone.show(app_in_front(APP));
}

#[tokio::test]
async fn a_text_goes_out_once_when_an_agent_comes_in_between() {
    for at in [PICTURE, READ] {
        let both = ready().await;
        let (answer, requests) = run(&both, async |n, _| {
            if n == at {
                agent_opens(&both).await;
            }
        })
        .await;
        assert_eq!(answer.outcome, Ending::Sent, "{at}: {answer:?}");
        assert_eq!((answer.done, keys(&both.server.phone)), (Some(3), 3));
        // Read, picture, read and typed once more.
        assert_eq!(requests, TYPED + 4 + 2, "{at}");
    }
}

#[tokio::test]
async fn a_text_is_given_up_when_agents_never_stop() {
    let both = ready().await;
    let (answer, _) = run_for(Duration::from_secs(3), &both, async |n, _| {
        if n >= PICTURE {
            agent_opens(&both).await;
        }
    })
    .await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Partial, "no_capture")
    );
    assert_eq!((answer.done, keys(&both.server.phone)), (Some(1), 0));
}

/// Also while it would try again.
#[tokio::test]
async fn the_owner_ends_a_text_at_once_and_it_says_why() {
    type Change = fn(&mut state::State);
    let ways: [(&str, Option<Change>); 4] = [
        (
            "taken_over",
            Some(|s| {
                s.take();
            }),
        ),
        (
            "taken_over",
            Some(|s| {
                s.take();
                s.give();
            }),
        ),
        (
            "protected",
            Some(|s| {
                s.protected.insert(APP.into());
            }),
        ),
        ("locked", None),
    ];
    for (wanted, change) in ways {
        for at in [READ, TYPED] {
            let both = ready().await;
            let (answer, requests) = run(&both, async |n, store| {
                if at == TYPED && n == READ {
                    agent_opens(&both).await;
                }
                if n != at {
                    return;
                }
                if let Some(change) = change {
                    store.update(change).unwrap();
                    both.server.store.update(change).unwrap();
                } else {
                    let lock = Request::Key {
                        key: Key::Lock,
                        capture: None,
                        show: false,
                    };
                    assert_eq!(both.ask(lock).await.outcome, Ending::Sent);
                }
            })
            .await;
            assert_eq!(answer.outcome, Ending::Partial, "{wanted} {at}: {answer:?}");
            assert_eq!(code(&answer), wanted, "{at}: {answer:?}");
            assert_eq!(keys(&both.server.phone), 0);
            assert!(requests <= at + 2, "{wanted} {at}: {requests}");
        }
    }
}

#[tokio::test]
async fn a_text_that_may_have_gone_out_is_not_repeated() {
    let both = ready().await;
    let phone = both.server.phone.clone();
    let (answer, requests) = run(&both, async |n, _| {
        if n == READ {
            phone.trouble(Trouble::AfterAction);
        }
    })
    .await;
    assert_eq!(answer.outcome, Ending::Unknown, "{answer:?}");
    assert_eq!((requests, keys(&phone)), (TYPED, 1));
}
