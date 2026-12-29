use super::*;
use plist::Value;
use std::sync::Mutex as Log;
use tokio::io::DuplexStream;

#[derive(Clone, Copy)]
enum Peer {
    KeepsOpen,
    Closes,
    LateData,
    Delayed,
    LosesSecond,
    SlowSecond,
    PartialStop,
    WrongStop,
    SilentThird,
}

#[derive(Default)]
struct Counts {
    opens: usize,
    calls: Vec<u32>,
    used: Vec<usize>,
    probes: usize,
    late_write_failed: bool,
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
                let connection = {
                    let mut counts = count.lock().unwrap();
                    counts.opens += 1;
                    counts.opens
                };
                tokio::time::sleep(Duration::from_millis(100)).await;
                let (ours, theirs) = tokio::io::duplex(1 << 16);
                tokio::spawn(answer(theirs, peer, count, connection));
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
            matches!(
                peer,
                Peer::SlowSecond | Peer::PartialStop | Peer::SilentThird
            ),
        )
    }
}

async fn answer(mut stream: DuplexStream, peer: Peer, log: Arc<Log<Counts>>, connection: usize) {
    let mut inbox = Inbox::default();
    while let Ok(Some(message)) = inbox.next(&mut stream).await {
        log.lock().unwrap().calls.push(message.id);
        if message.id == 1 {
            log.lock().unwrap().used.push(connection);
            continue;
        }
        let data = |name| {
            dtx::call(
                if name == "old" { 18 } else { 17 },
                SCREEN,
                Value::Data(super::super::tests::screen_of(true, Some(name))),
                false,
            )
        };
        if message.wants_reply {
            let mut reply = message.acknowledgement();
            match peer {
                Peer::PartialStop if connection == 1 => {
                    tokio::time::sleep(Duration::from_millis(101)).await;
                    stream.write_all(&reply[..40]).await.unwrap();
                    return;
                }
                Peer::SlowSecond if connection == 2 => {
                    // A second dump is already in flight when the phone
                    // receives OFF. Neither this nor its ACK ends the read.
                    tokio::time::sleep(Duration::from_millis(1100)).await;
                    stream.write_all(&data("old")).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Peer::WrongStop if connection == 2 => {
                    reply[16..20].copy_from_slice(&(LAST_CALL - 1).to_le_bytes());
                }
                Peer::SilentThird if connection == 3 => {
                    stream.write_all(&reply[..40]).await.unwrap();
                    tokio::time::sleep(END + Duration::from_millis(10)).await;
                    reply.extend(data("old"));
                    let failed = stream.write_all(&reply[40..]).await.is_err();
                    log.lock().unwrap().late_write_failed = failed;
                    return;
                }
                Peer::LateData => reply.extend(data("old")),
                _ => {}
            }
            if stream.write_all(&reply).await.is_err() || matches!(peer, Peer::Closes) {
                return;
            }
            if matches!(peer, Peer::Delayed) && connection == 1 && message.id == LAST_CALL {
                // The stop was already confirmed. The next start is still
                // in transit when the old screen arrives on this socket.
                tokio::time::sleep(Duration::from_millis(10)).await;
                if stream.write_all(&data("old")).await.is_err() {
                    return;
                }
            }
        } else {
            if matches!(peer, Peer::LosesSecond) && connection == 2 {
                return;
            }
            let name = match connection {
                1 => "first",
                4 => "fourth",
                _ => "second",
            };
            if stream.write_all(&data(name)).await.is_err() {
                return;
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_third_stop_cannot_poison_or_supply_the_fourth_reading() {
    let phone = Phone::default();
    for ended in [true, true, false] {
        let tree = phone.read(Peer::SilentThird).await.unwrap();
        assert_eq!(tree.has_ended, ended);
    }
    assert!(!phone.turns.are_stuck());
    assert_eq!(phone.counts.lock().unwrap().opens, 3);
    let fourth = phone.read(Peer::SilentThird).await.unwrap();
    assert!(fourth.has_ended);
    assert_eq!(fourth.elements[0].identifier.as_deref(), Some("fourth"));
    let counts = phone.counts.lock().unwrap();
    assert!(counts.late_write_failed);
    assert_eq!(counts.used, [1, 2, 3, 4]);
    assert_eq!(counts.calls, [1, 2, 3].repeat(4));
    assert_eq!(counts.probes, 1);
}

#[tokio::test(start_paused = true)]
async fn eof_during_stop_replaces_only_the_ax_socket() {
    let phone = Phone::default();
    let began = Instant::now();
    let first = phone.read(Peer::PartialStop).await.unwrap();
    assert!(first.has_ended && !phone.turns.are_stuck());
    assert_eq!(began.elapsed(), Duration::from_millis(100 + 101));
    tokio::time::sleep(Duration::from_millis(150)).await;
    let began = Instant::now();
    let next = phone.read(Peer::PartialStop).await.unwrap();
    assert!(next.has_ended && began.elapsed().is_zero());
    assert_eq!(next.elements[0].identifier.as_deref(), Some("second"));
    let counts = phone.counts.lock().unwrap();
    assert_eq!(counts.used, [1, 2]);
    assert_eq!(counts.calls, [1, 2, 3, 1, 2, 3]);
    assert_eq!(counts.probes, 1);
}

#[tokio::test(start_paused = true)]
async fn a_late_second_stop_allows_a_third_read_on_the_same_tunnel() {
    let phone = Phone::default();
    for (expected, waited) in [("first", 100), ("second", 1400), ("second", 0)] {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let began = Instant::now();
        let tree = phone.read(Peer::SlowSecond).await.unwrap();
        assert_eq!(tree.elements[0].identifier.as_deref(), Some(expected));
        assert_eq!(began.elapsed(), Duration::from_millis(waited));
        assert!(tree.has_ended && !phone.turns.are_stuck());
    }
    let counts = phone.counts.lock().unwrap();
    assert_eq!(counts.used, [1, 2, 3]);
    assert_eq!(counts.calls, [1, 2, 3, 1, 2, 3, 1, 2, 3]);
    assert_eq!(counts.probes, 0);
}

#[tokio::test(start_paused = true)]
async fn only_unused_connections_are_kept_ready_between_reads() {
    let phone = Phone::default();
    let mut waited = Duration::ZERO;
    for expected in ["first", "second", "second"] {
        // Other work between commands lets the next connection open.
        tokio::time::sleep(Duration::from_millis(150)).await;
        let began = Instant::now();
        let tree = phone.read(Peer::KeepsOpen).await.unwrap();
        waited += began.elapsed();
        assert_eq!(tree.elements[0].identifier.as_deref(), Some(expected));
        assert!(tree.has_ended);
    }
    let counts = phone.counts.lock().unwrap();
    assert_eq!(counts.used, [1, 2, 3]);
    assert_eq!(counts.probes, 0);
    assert_eq!(counts.calls, [1, 2, 3, 1, 2, 3, 1, 2, 3]);
    assert_eq!(waited, Duration::from_millis(100));
    println!("three reads 150 ms apart with a 100 ms setup per socket waited {waited:?} in total");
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
        assert_eq!(tree.elements[0].identifier.as_deref(), Some("second"));
        assert!(began.elapsed() < Duration::from_millis(10));
    }
}

#[tokio::test(start_paused = true)]
async fn a_broken_preconnection_retries_only_the_read_on_a_new_socket() {
    let phone = Phone::default();
    for _ in 0..2 {
        assert!(phone.read(Peer::LosesSecond).await.unwrap().has_ended);
    }
    let counts = phone.counts.lock().unwrap();
    assert_eq!(counts.used, [1, 2, 3]);
    assert_eq!(counts.calls, [1, 2, 3, 1, 2, 1, 2, 3]);
}

#[tokio::test(start_paused = true)]
async fn a_mismatched_stop_prevents_prefetch_but_the_next_request_opens_a_fresh_socket() {
    let phone = Phone::default();
    assert!(phone.read(Peer::WrongStop).await.unwrap().has_ended);
    assert!(!phone.read(Peer::WrongStop).await.unwrap().has_ended);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(phone.counts.lock().unwrap().opens, 2);
    assert!(phone.read(Peer::WrongStop).await.unwrap().has_ended);
    assert_eq!(phone.counts.lock().unwrap().used, [1, 2, 3]);
}

#[tokio::test(start_paused = true)]
async fn idle_connections_expire_and_do_not_cross_tunnels() {
    let phone = Phone::default();
    assert!(phone.read(Peer::KeepsOpen).await.unwrap().has_ended);
    tokio::time::sleep(IDLE + Duration::from_secs(1)).await;
    assert!(phone.read(Peer::KeepsOpen).await.unwrap().has_ended);
    let next = Phone {
        turns: phone.turns.clone(),
        ..Phone::default()
    };
    assert!(next.read(Peer::KeepsOpen).await.unwrap().has_ended);
    assert_eq!(phone.counts.lock().unwrap().used, [1, 3]);
    assert_eq!(next.counts.lock().unwrap().calls, [1, 2, 3]);
}

#[tokio::test(start_paused = true)]
async fn a_late_screen_after_a_confirmed_stop_cannot_answer_the_next_read() {
    let phone = Phone::default();
    let first = phone.read(Peer::Delayed).await.unwrap();
    assert!(first.has_ended);
    assert_eq!(first.elements[0].identifier.as_deref(), Some("first"));
    let second = phone.read(Peer::Delayed).await.unwrap();
    assert!(second.has_ended);
    assert_eq!(second.elements[0].identifier.as_deref(), Some("second"));
}
