//! Everything about an iPhone belongs to its gate, so two of them know nothing of each other.

use super::*;
use crate::{notices::Kind as Notable, serve::gate::Gate};

struct Open {
    gate: Gate,
    phone: Fake,
    store: Store,
    caller: Caller,
}

fn opened() -> Open {
    let (phone, store) = (Fake::default(), temporary());
    let (used, stop) = (phone.clone(), CancellationToken::new());
    let gate = Gate::open(move || used, &store, quick(), None, stop).unwrap();
    let caller = Caller {
        connection: connect(&store, Rights::ALL, "test").0,
        app: "Test".into(),
    };
    Open {
        gate,
        phone,
        store,
        caller,
    }
}

impl Open {
    fn sends(&self, order: Order) -> impl Future<Output = Answer> + use<> {
        let (desk, caller) = (self.gate.desk.clone(), self.caller.clone());
        async move { desk.submit(caller, order).await }
    }

    fn kinds(&self) -> Vec<&'static str> {
        let events = self.gate.desk.live().events();
        events.iter().map(|event| event.kind).collect()
    }
}

/// Goes to the Home Screen and stays busy.
fn busy() -> Order {
    Order::Batch {
        steps: vec![Move::Home, Move::Pause(Duration::from_secs(30))],
        capture: None,
        then: Then::Nothing,
    }
}

fn how(answer: &Answer) -> Outcome {
    match answer {
        Answer::Batch(batch) => batch.outcome,
        other => outcome(other),
    }
}

#[tokio::test]
async fn two_iphones_share_no_queue_no_control_and_no_events() {
    let (one, other) = (opened(), opened());
    let mut heard = [&one, &other].map(|open| open.gate.feed.listen());
    let running = tokio::spawn(one.sends(busy()));
    wait_while!(one.phone.actions().is_empty());
    let waiting: Vec<_> = (0..3).map(|_| tokio::spawn(one.sends(busy()))).collect();
    wait_while!(one.gate.desk.waiting() < 3);
    let before = one.phone.actions();

    // The first one is busy, and its agent has no more places.
    assert_eq!(how(&one.sends(busy()).await), Outcome::NotSent);
    assert_eq!(how(&other.sends(open(APP)).await), Outcome::Sent);
    assert_eq!(other.gate.desk.waiting(), 0);
    assert_eq!(one.phone.actions(), before);

    one.store.update(|s| s.take()).unwrap();
    let taken = heard[0].recv().await.unwrap();
    assert_eq!(taken.kind, Notable::Taken);
    running.await.unwrap();
    for waiting in waiting {
        assert_eq!(how(&waiting.await.unwrap()), Outcome::NotSent);
    }
    assert_eq!(how(&one.sends(busy()).await), Outcome::NotSent);
    assert_eq!(how(&other.sends(open(APP)).await), Outcome::Sent);

    assert!(one.kinds().contains(&"control.taken"));
    assert_eq!(other.kinds(), ["input.open", "input.open"]);
    assert!(heard[1].try_recv().is_err());
    assert_eq!([&one, &other].map(|open| open.phone.connections()), [1, 1]);
}
