use super::*;
use plist::Value;
use std::sync::Mutex as Log;
use tokio::io::DuplexStream;

#[derive(Clone, Copy)]
enum Peer {
    Reusable,
    Closes,
    LateData,
    LosesSecond,
    WrongStop,
}

#[derive(Default)]
struct Counts {
    opens: usize,
    calls: Vec<u32>,
    probes: usize,
}

#[derive(Default)]
struct Phone {
    service: Service<DuplexStream>,
    turns: Turns,
    counts: Arc<Log<Counts>>,
}

impl Phone {
    fn read(&self, peer: Peer) -> TreeReading {
        let count = self.counts.clone();
        let open = move || {
            let count = count.clone();
            async move {
                count.lock().unwrap().opens += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
                let (ours, theirs) = tokio::io::duplex(1 << 16);
                tokio::spawn(answer(theirs, peer, count));
                Ok(ours)
            }
        };
        let count = self.counts.clone();
        self.service.request(
            open,
            move || {
                count.lock().unwrap().probes += 1;
                async { true }
            },
            self.turns.clone(),
            false,
        )
    }
}

async fn answer(mut stream: DuplexStream, peer: Peer, log: Arc<Log<Counts>>) {
    let mut inbox = Inbox::default();
    while let Ok(Some(message)) = inbox.next(&mut stream).await {
        log.lock().unwrap().calls.push(message.id);
        if message.id == 1 {
            continue;
        }
        let data = |name| {
            dtx::call(
                17,
                SCREEN,
                Value::Data(super::super::tests::screen_of(true, Some(name))),
                false,
            )
        };
        if message.wants_reply {
            let mut reply = message.acknowledgement();
            match peer {
                Peer::WrongStop if message.id == 5 => {
                    reply[16..20].copy_from_slice(&LAST_CALL.to_le_bytes());
                }
                Peer::LateData => reply.extend(data("old")),
                _ => {}
            }
            if stream.write_all(&reply).await.is_err() || matches!(peer, Peer::Closes) {
                return;
            }
        } else {
            if matches!(peer, Peer::LosesSecond) && message.id == 4 {
                return;
            }
            let name = if message.id == 2 { "first" } else { "second" };
            if stream.write_all(&data(name)).await.is_err() {
                return;
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_warm_service_still_asks_and_stops_for_every_reading() {
    let phone = Phone::default();
    let began = Instant::now();
    for expected in ["first", "second", "second"] {
        let tree = phone.read(Peer::Reusable).await.unwrap();
        assert_eq!(tree.elements[0].identifier.as_deref(), Some(expected));
        assert!(tree.has_ended);
    }
    let elapsed = began.elapsed();
    let counts = phone.counts.lock().unwrap();
    assert_eq!((counts.opens, counts.probes), (1, 0));
    assert_eq!(counts.calls, [1, 2, 3, 4, 5, 6, 7]);
    assert!(elapsed < Duration::from_millis(110));
    println!("three reads with a simulated 100 ms open: {elapsed:?}, one open");
}

#[tokio::test(start_paused = true)]
async fn a_closed_or_dirty_socket_is_replaced_without_starting_a_reading() {
    for peer in [Peer::Closes, Peer::LateData] {
        let phone = Phone::default();
        assert!(phone.read(peer).await.unwrap().has_ended);
        tokio::time::sleep(Duration::from_millis(150)).await;
        {
            let counts = phone.counts.lock().unwrap();
            assert_eq!(counts.opens, 2);
            assert_eq!(counts.calls, [1, 2, 3]);
        }
        let began = Instant::now();
        let tree = phone.read(peer).await.unwrap();
        assert_eq!(tree.elements[0].identifier.as_deref(), Some("first"));
        assert!(began.elapsed() < Duration::from_millis(10));
    }
}

#[tokio::test(start_paused = true)]
async fn a_broken_reuse_retries_only_the_read_on_a_new_socket() {
    let phone = Phone::default();
    for _ in 0..2 {
        assert!(phone.read(Peer::LosesSecond).await.unwrap().has_ended);
    }
    let counts = phone.counts.lock().unwrap();
    assert_eq!(counts.opens, 2);
    assert_eq!(counts.calls, [1, 2, 3, 4, 1, 2, 3]);
}

#[tokio::test(start_paused = true)]
async fn an_old_stop_never_confirms_the_next_one_or_allows_a_retry() {
    let phone = Phone::default();
    assert!(phone.read(Peer::WrongStop).await.unwrap().has_ended);
    assert!(!phone.read(Peer::WrongStop).await.unwrap().has_ended);
    assert_eq!(
        phone.read(Peer::WrongStop).await.unwrap_err(),
        Unread::CleanupUnconfirmed
    );
    assert_eq!(phone.counts.lock().unwrap().opens, 1);
}

#[tokio::test(start_paused = true)]
async fn idle_connections_expire_and_do_not_cross_tunnels() {
    let phone = Phone::default();
    assert!(phone.read(Peer::Reusable).await.unwrap().has_ended);
    tokio::time::sleep(IDLE + Duration::from_secs(1)).await;
    assert!(phone.read(Peer::Reusable).await.unwrap().has_ended);
    let next = Phone {
        turns: phone.turns.clone(),
        ..Phone::default()
    };
    assert!(next.read(Peer::Reusable).await.unwrap().has_ended);
    assert_eq!(phone.counts.lock().unwrap().opens, 2);
    assert_eq!(next.counts.lock().unwrap().calls, [1, 2, 3]);
}
