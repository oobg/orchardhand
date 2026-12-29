//! A duplex stream reports FIN as EOF. Exercise the TCP adapter used by the
//! iPhone, including its translation of FIN and RST into service read errors.
use super::super::tests::{HERE, THERE, packet};
use super::*;
use idevice::tcp::{
    adapter::Adapter,
    packets::{Ipv6Packet, ProtocolNumber, TcpFlags, TcpPacket},
};
use plist::Value;
use tokio::io::{AsyncReadExt, DuplexStream, duplex};

const PORT: u16 = 1234;

struct Peer<'a> {
    wire: &'a mut DuplexStream,
    port: u16,
    seq: u32,
    ack: u32,
}

impl<'a> Peer<'a> {
    async fn accept(wire: &'a mut DuplexStream) -> Self {
        let mut peer = Self::incoming(wire).await;
        peer.establish().await;
        peer
    }

    async fn incoming(wire: &'a mut DuplexStream) -> Self {
        loop {
            let syn = packet(wire).await;
            if syn.flags.syn {
                return Self {
                    wire,
                    port: syn.source_port,
                    seq: 7,
                    ack: syn.sequence_number.wrapping_add(1),
                };
            }
        }
    }

    async fn establish(&mut self) {
        self.send(
            TcpFlags {
                syn: true,
                ..Default::default()
            },
            &[],
        )
        .await;
    }

    async fn finish(&mut self, bytes: &[u8]) {
        self.send(
            TcpFlags {
                fin: true,
                ..Default::default()
            },
            bytes,
        )
        .await;
    }

    async fn send(&mut self, flags: TcpFlags, bytes: &[u8]) {
        self.try_send(flags, bytes).await.unwrap();
    }

    async fn try_send(&mut self, mut flags: TcpFlags, bytes: &[u8]) -> io::Result<()> {
        flags.ack = true;
        let segment = TcpPacket::create(
            THERE.into(),
            HERE.into(),
            PORT,
            self.port,
            self.seq,
            self.ack,
            flags,
            60_000,
            &[],
            bytes,
        );
        let packet = Ipv6Packet::create(THERE, HERE, ProtocolNumber::Tcp, 64, &segment);
        self.wire.write_all(&packet).await?;
        self.seq += bytes.len() as u32 + u32::from(flags.syn);
        Ok(())
    }

    async fn receive(&mut self, ids: &[u32]) -> Received {
        let mut inbox = Inbox::default();
        let mut ids = ids.iter();
        loop {
            let sent = packet(self.wire).await;
            if sent.source_port != self.port || sent.payload.is_empty() {
                continue;
            }
            assert_eq!(sent.sequence_number, self.ack);
            self.ack = self.ack.wrapping_add(sent.payload.len() as u32);
            self.send(TcpFlags::default(), &[]).await;
            let mut bytes = &sent.payload[..];
            while let Some(message) = inbox.next(&mut bytes).await.unwrap() {
                assert_eq!(Some(&message.id), ids.next());
                if ids.len() == 0 {
                    return message;
                }
            }
        }
    }

    async fn screen(&mut self, name: &str) -> Vec<u8> {
        let start = self.receive(&[1, 2]).await;
        assert!(!start.wants_reply);
        let tree = tests::screen_of(true, Some(name));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        self.send(
            TcpFlags::default(),
            &dtx::call(2, SCREEN, Value::Data(tree), false),
        )
        .await;
        let off = self.receive(&[LAST_CALL]).await;
        assert!(off.wants_reply && off.channel == 0 && off.turn == 0);
        let arg = Archive::open(&off.arguments[0]).unwrap();
        assert_eq!(arg.root().unwrap().number_or_flag(), Some(false.into()));
        off.acknowledgement()
    }
}

#[tokio::test(start_paused = true)]
async fn twenty_reads_over_one_tunnel_with_five_interrupted_stop_replies() {
    let (host, mut wire) = duplex(1 << 16);
    let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
    let service = Service::default();
    let turns = Turns::default();
    let mut unconfirmed = vec![];
    for i in 0..20 {
        let began = Instant::now();
        let reading = service.read(&adapter, PORT, &turns, i % 2 == 0);
        let mut peer = Peer::accept(&mut wire).await;
        let name = i.to_string();
        let reply = peer.screen(&name).await;
        let mut flags = TcpFlags::default();
        let data = match i % 4 {
            0 => {
                // Valid stop header and half the payload header, then FIN.
                tokio::time::sleep(Duration::from_millis(109)).await;
                flags.fin = true;
                &reply[..40]
            }
            1 => {
                // A device call with the same number needs its own reply.
                peer.send(
                    TcpFlags::default(),
                    &dtx::call(LAST_CALL, SCREEN, true, true),
                )
                .await;
                let ack = peer.receive(&[LAST_CALL]).await;
                assert!(ack.answers(LAST_CALL));
                tokio::time::sleep(Duration::from_millis(492)).await;
                &reply[..]
            }
            2 => {
                flags.rst = true;
                &[][..]
            }
            _ => &reply[..],
        };
        peer.send(flags, data).await;
        let tree = reading.await.unwrap();
        let elapsed = [1609, 1992, 1500, 1500][i % 4];
        assert_eq!(began.elapsed(), Duration::from_millis(elapsed));
        assert_eq!(tree.elements[0].identifier.as_ref(), Some(&name));
        if !tree.has_ended {
            unconfirmed.push(i);
        }
        assert!(!turns.are_stuck());
    }
    assert!(unconfirmed.is_empty(), "{unconfirmed:?}");
}

#[tokio::test(start_paused = true)]
async fn twenty_partial_stop_replies_followed_by_fin_keep_their_own_screen() {
    let (host, mut wire) = duplex(1 << 16);
    let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
    let service = Service::default();
    let turns = Turns::default();
    for cut in [
        1, 5, 11, 12, 16, 17, 20, 21, 23, 24, 27, 28, 29, 31, 32, 33, 37, 40, 41, 47,
    ] {
        let reading = service.read(&adapter, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let name = cut.to_string();
        let reply = peer.screen(&name).await;
        peer.finish(&reply[..cut]).await;
        let tree = reading.await.unwrap();
        assert!(tree.has_ended && !turns.are_stuck(), "cut at {cut}");
        assert_eq!(tree.elements[0].identifier.as_ref(), Some(&name));
    }
}

#[tokio::test(start_paused = true)]
async fn a_reset_mid_reply_or_a_lost_tunnel_is_not_a_service_fin() {
    for (lost, cut) in [
        (false, 1),
        (false, 24),
        (false, 27),
        (false, 40),
        (true, 40),
    ] {
        let (host, mut wire) = duplex(1 << 16);
        let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
        let turns = Turns::default();
        let reading = Service::default().read(&adapter, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let reply = peer.screen("partial").await;
        peer.send(TcpFlags::default(), &reply[..cut]).await;
        if lost {
            drop(wire);
        } else {
            peer.send(
                TcpFlags {
                    rst: true,
                    ..Default::default()
                },
                &[],
            )
            .await;
        }
        assert!(!reading.await.unwrap().has_ended, "cut at {cut}");
        assert_eq!(turns.are_stuck(), lost);
    }
}

#[tokio::test(start_paused = true)]
async fn fin_cannot_make_a_damaged_stop_reply_safe() {
    let (host, mut wire) = duplex(1 << 16);
    let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
    let turns = Turns::default();
    let service = Service::default();
    let mut accepted = vec![];
    for (cut, length, field, value) in [
        (28, 16, 8, 0),   // No fragments.
        (28, 16, 12, 15), // Too short for the payload header.
        (33, 16, 32, 4),  // The first byte alone identifies a refusal.
        (37, 16, 36, 1),  // Arguments cannot fit.
        (41, 16, 40, 1),  // Impossible payload length.
        (48, 17, 36, 1),  // No room for the argument header.
        (49, 18, 36, 1),
        (57, 33, 56, 1), // Wrong length repeated inside the argument area.
    ] {
        let reading = service.read(&adapter, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let mut bytes = peer.screen("damaged").await;
        bytes.resize(64, 0);
        if field == 56 {
            bytes[36] = 16;
            bytes[48..52].copy_from_slice(&496_u32.to_le_bytes());
        }
        for (at, n) in [(12, length), (40, length - 16_u32), (field, value)] {
            bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
        }
        peer.finish(&bytes[..cut]).await;
        if reading.await.unwrap().has_ended {
            accepted.push((cut, field));
        }
        assert!(!turns.are_stuck());
    }
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[tokio::test(start_paused = true)]
async fn fin_cannot_hide_a_bad_argument_entry() {
    let (host, mut wire) = duplex(1 << 16);
    let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
    let turns = Turns::default();
    let service = Service::default();
    for (cut, tag, size) in [
        (65, 99, 0),
        (68, 99, 0),
        (69, 99, 0),
        (69, 2, 100),
        (72, 2, 100),
        (73, 2, 100),
    ] {
        let reading = service.read(&adapter, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let mut bytes = peer.screen("bad entry").await;
        // A 28-byte argument area with room for four bytes of data.
        bytes.resize(76, 0);
        for (at, n) in [
            (12, 44_u32),
            (36, 28),
            (40, 28),
            (48, 496),
            (56, 12),
            (64, tag),
            (68, size),
        ] {
            bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
        }
        peer.finish(&bytes[..cut]).await;
        assert!(!reading.await.unwrap().has_ended, "cut at {cut}, tag {tag}");
        assert!(!turns.are_stuck() && !service.needs_new_tunnel());
    }
}

#[tokio::test(start_paused = true)]
async fn a_standby_connection_that_opens_too_late_is_closed_without_a_start() {
    for delay in [0, 5010, 7990] {
        let (host, mut wire) = duplex(1 << 16);
        let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
        let turns = Turns::default();
        let mut service = Service::default();
        let reading = service.read(&adapter, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let reply = peer.screen("first").await;
        peer.send(TcpFlags::default(), &reply).await;
        assert!(reading.await.unwrap().has_ended);
        let mut late = Peer::incoming(&mut wire).await;
        if delay == 0 {
            service.clear();
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        late.establish().await;
        timeout(Duration::from_secs(1), async {
            loop {
                let sent = packet(late.wire).await;
                if sent.source_port == late.port {
                    assert!(sent.payload.is_empty());
                    if sent.flags.fin {
                        return;
                    }
                }
            }
        })
        .await
        .expect("abandoned AX connection stayed open");
        assert!(!service.needs_new_tunnel());
        assert!(adapter.bind_udp(0).await.is_ok());
    }
}

#[tokio::test(start_paused = true)]
async fn no_socket_survives_a_handshake_after_the_adapter_has_timed_out() {
    for (delay, overlap) in [(8010, false), (9000, false), (8010, true), (9000, true)] {
        let (host, mut wire) = duplex(1 << 16);
        let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
        let turns = Turns::default();
        let mut service = Service::default();
        let reading = service.read(&adapter, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let reply = peer.screen("first").await;
        peer.send(TcpFlags::default(), &reply).await;
        assert!(reading.await.unwrap().has_ended);
        let mut late = Peer::incoming(&mut wire).await;
        let began = Instant::now();
        if delay == 9000 {
            service.clear();
        }
        // Our five seconds have elapsed but the adapter is still opening.
        // Leave any new SYN unanswered: it must not get ahead of close.
        let queued = if overlap {
            tokio::time::sleep(Duration::from_millis(5500)).await;
            let next = service.read(&adapter, PORT, &turns, true);
            // Other services started by this read use the same barrier.
            let pending = service.wait_for_open();
            let mut other = adapter.clone();
            let listener = tokio::spawn(async move {
                pending.await?;
                other.connect(PORT + 1).await
            });
            Some((next, listener))
        } else {
            None
        };
        tokio::time::sleep_until(began + Duration::from_millis(delay)).await;
        // The tunnel may already have closed before the late SYN-ACK.
        let syn = TcpFlags {
            syn: true,
            ..Default::default()
        };
        if let Err(e) = late.try_send(syn, &[]).await {
            assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
        }
        // Only retransmitted SYNs and possibly a final ACK may be queued.
        let mut rest = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(1);
        timeout_at(deadline, late.wire.read_to_end(&mut rest))
            .await
            .expect("a late AX socket outlived its adapter")
            .unwrap();
        let mut remaining = &rest[..];
        while !remaining.is_empty() {
            let sent = packet(&mut remaining).await;
            assert!(sent.payload.is_empty());
            if sent.flags.syn {
                assert_eq!(sent.source_port, late.port, "another SYN overtook close");
            }
        }
        if let Some((next, listener)) = queued {
            assert!(matches!(
                timeout(Duration::from_millis(100), next).await,
                Ok(Err(Unread::Disconnected(reason))) if reason == "the AX tunnel closed"
            ));
            assert!(
                listener
                    .await
                    .unwrap()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotConnected)
            );
        }
        tokio::time::sleep_until(deadline).await;
        assert_eq!(
            late.try_send(TcpFlags::default(), &[0])
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        service.clear();
        assert!(service.needs_new_tunnel());
        assert!(matches!(
            service.read(&adapter, PORT, &turns, true).await,
            Err(Unread::Disconnected(_))
        ));
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(
            late.try_send(TcpFlags::default(), &[0])
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(adapter.bind_udp(0).await.is_err());

        // The replacement tunnel shares the reading lock, but is usable.
        let (host, mut wire) = duplex(1 << 16);
        let replacement = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
        let fresh = Service::default().read(&replacement, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let reply = peer.screen("fresh").await;
        peer.send(TcpFlags::default(), &reply).await;
        assert!(fresh.await.unwrap().has_ended);
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_standby_socket_closes_before_the_next_syn() {
    for cancel in [false, true] {
        let (host, mut wire) = duplex(1 << 16);
        let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
        let turns = Turns::default();
        let service = Service::default();
        let first = service.read(&adapter, PORT, &turns, true);
        let mut peer = Peer::accept(&mut wire).await;
        let reply = peer.screen("first").await;
        peer.send(TcpFlags::default(), &reply).await;
        assert!(first.await.unwrap().has_ended);

        let mut late = Peer::incoming(&mut wire).await;
        tokio::time::sleep(Duration::from_millis(5500)).await;
        let mut queued = Some(service.read(&adapter, PORT, &turns, true));
        tokio::time::sleep(Duration::from_millis(100)).await;
        if cancel {
            drop(queued.take());
        }
        tokio::time::sleep(Duration::from_millis(2390)).await;
        late.establish().await;
        timeout(Duration::from_secs(1), async {
            loop {
                let sent = packet(late.wire).await;
                assert_eq!(sent.source_port, late.port, "SYN before the late FIN");
                assert!(sent.payload.is_empty());
                if sent.flags.fin {
                    break;
                }
            }
        })
        .await
        .unwrap();
        if cancel {
            assert!(
                timeout(Duration::from_millis(100), packet(late.wire))
                    .await
                    .is_err()
            );
        }
        let next = queued.unwrap_or_else(|| service.read(&adapter, PORT, &turns, true));
        let mut peer = timeout(Duration::from_secs(1), Peer::accept(&mut wire))
            .await
            .unwrap();
        let reply = peer.screen("fresh").await;
        peer.send(TcpFlags::default(), &reply).await;
        let tree = next.await.unwrap();
        assert!(tree.has_ended && !service.needs_new_tunnel());
        assert_eq!(tree.elements[0].identifier.as_deref(), Some("fresh"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_open_does_not_retire_the_tunnel() {
    let (host, mut wire) = duplex(1 << 16);
    let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
    let turns = Turns::default();
    let service = Service::default();
    let reading = service.read(&adapter, PORT, &turns, true);
    let mut peer = Peer::incoming(&mut wire).await;
    peer.send(
        TcpFlags {
            rst: true,
            ..Default::default()
        },
        &[],
    )
    .await;
    assert!(matches!(reading.await, Err(Unread::BadData(_))));
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert!(!service.needs_new_tunnel() && !turns.are_stuck());
    assert!(adapter.bind_udp(0).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_silent_ax_service_is_isolated_until_a_fresh_read_succeeds() {
    let (host, mut wire) = duplex(1 << 16);
    let adapter = Adapter::new(Box::new(host), HERE.into(), THERE.into()).to_async_handle();
    let turns = Turns::default();
    let service = Service::default();
    let read = || service.read(&adapter, PORT, &turns, true);
    let first = read();
    let mut peer = Peer::accept(&mut wire).await;
    let reply = peer.screen("old").await;
    peer.send(TcpFlags::default(), &reply[..40]).await;
    let began = Instant::now();
    assert!(!first.await.unwrap().has_ended);
    assert_eq!(began.elapsed(), END);

    let second = read();
    let mut peer = Peer::accept(&mut wire).await;
    peer.receive(&[1, 2]).await;
    peer.receive(&[LAST_CALL]).await;
    assert_eq!(second.await.unwrap_err(), Unread::CleanupUnconfirmed);
    assert!(!turns.are_stuck());

    let third = read();
    let mut peer = Peer::accept(&mut wire).await;
    let reply = peer.screen("new").await;
    peer.send(TcpFlags::default(), &reply).await;
    let tree = third.await.unwrap();
    assert!(tree.has_ended);
    assert_eq!(tree.elements[0].identifier.as_deref(), Some("new"));
}
