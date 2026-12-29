//! Exercise the stop exchange through the same inbox as a screen reading.
use super::*;
use dtx::tests::in_pieces;
use plist::Value;
use tokio::io::AsyncReadExt;

async fn reply() -> Vec<u8> {
    let request = dtx::call(LAST_CALL, START, false, true);
    Inbox::default()
        .next(&mut &request[..])
        .await
        .unwrap()
        .unwrap()
        .acknowledgement()
}

/// Compare a single delivery with a stream that holds only one byte.
async fn exchange(bytes: &[u8]) -> End {
    let mut result = None;
    for capacity in [1 << 16, 1] {
        let (input, mut peer) = tokio::io::duplex(capacity);
        let sender = async move {
            // A decision may leave later messages unread.
            let _ = peer.write_all(bytes).await;
        };
        let reader = async move {
            let mut sent = Vec::new();
            let mut stream = tokio::io::join(input, &mut sent);
            let end = stop(&mut stream, &mut Inbox::default(), Instant::now() + END).await;
            drop(stream);
            assert!(sent == dtx::call(LAST_CALL, START, false, true));
            end
        };
        let ((), end) = tokio::join!(sender, reader);
        assert_eq!(*result.get_or_insert(end), end);
    }
    result.unwrap()
}

fn altered(bytes: &[u8], offset: usize, word: u32) -> Vec<u8> {
    let mut copy = bytes.to_vec();
    copy[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    copy
}

#[tokio::test(start_paused = true)]
async fn a_fast_dump_still_allows_the_full_stop_deadline_and_returns_on_reply() {
    for (dump_ms, fragment, confirmed, expected_ms) in [
        (150, false, false, 2000),
        (150, false, true, 110),
        (150, false, true, 990),
        (150, false, true, 1400),
        (150, true, true, 1999),
        (150, true, true, 240),
        (900, false, true, 240),
    ] {
        let (ours, mut peer) = tokio::io::duplex(1 << 16);
        let turns = Turns::default();
        let reading = begin(async { Ok(ours) }, async { true }, turns.clone(), true);
        let mut inbox = Inbox::default();
        for id in [1, 2] {
            assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
        }
        tokio::time::sleep(Duration::from_millis(dump_ms)).await;
        let data = dtx::call(2, SCREEN, Value::Data(tests::screen_of(false, None)), false);
        peer.write_all(&data).await.unwrap();
        let off = inbox.next(&mut peer).await.unwrap().unwrap();
        assert_eq!(off.id, LAST_CALL);
        let began = Instant::now();
        if confirmed {
            let bytes = off.acknowledgement();
            let (prefix, rest) = bytes.split_at(if fragment { 7 } else { 0 });
            peer.write_all(prefix).await.unwrap();
            tokio::time::sleep(Duration::from_millis(expected_ms)).await;
            peer.write_all(rest).await.unwrap();
        }
        assert_eq!(reading.await.unwrap().has_ended, confirmed);
        assert_eq!(began.elapsed(), Duration::from_millis(expected_ms));
        assert!(!turns.are_stuck());
        assert!(inbox.next(&mut peer).await.unwrap().is_none());
        fresh_read(turns).await;
    }
}

async fn fresh_read(turns: Turns) {
    let (ours, mut peer) = tokio::io::duplex(1 << 16);
    let next = begin(async { Ok(ours) }, async { true }, turns.clone(), true);
    let mut inbox = Inbox::default();
    for id in [1, 2] {
        assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
    }
    let data = dtx::call(
        2,
        SCREEN,
        Value::Data(tests::screen_of(true, Some("new"))),
        false,
    );
    peer.write_all(&data).await.unwrap();
    let off = inbox.next(&mut peer).await.unwrap().unwrap();
    assert_eq!(off.id, LAST_CALL);
    let now = Instant::now();
    peer.write_all(&off.acknowledgement()).await.unwrap();
    let tree = next.await.unwrap();
    assert_eq!(tree.elements[0].identifier.as_deref(), Some("new"));
    assert!(tree.has_ended && !turns.are_stuck());
    assert!(now.elapsed().is_zero());
}

#[tokio::test(start_paused = true)]
async fn no_dump_and_a_stalled_shutdown_fail_closed_without_holding_the_next_turn() {
    use std::{
        pin::Pin,
        sync::atomic::{AtomicBool, Ordering},
        task::{Context, Poll},
    };
    struct Blocked(Arc<AtomicBool>);
    impl AsyncWrite for Blocked {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            self.0.store(true, Ordering::SeqCst);
            Poll::Pending
        }
    }
    let turns = Turns::default();
    let shutdown = Arc::new(AtomicBool::new(false));
    let (ours, _peer) = tokio::io::duplex(4096);
    let stream = tokio::io::join(ours, Blocked(shutdown.clone()));
    let began = Instant::now();
    let reading = begin(async { Ok(stream) }, async { true }, turns.clone(), true);
    let result = timeout(ANSWER + END + Duration::from_secs(1), reading)
        .await
        .unwrap();
    assert!(matches!(result, Err(Unread::CleanupUnconfirmed)));
    assert!(shutdown.load(Ordering::SeqCst));
    assert!(began.elapsed() >= ANSWER + END);
    fresh_read(turns).await;
}

#[tokio::test(start_paused = true)]
async fn only_complete_replies_confirm_a_stop() {
    let whole = reply().await;
    assert_eq!(exchange(&altered(&whole, 32, 3)).await, End::Confirmed);
    let split = in_pieces(&whole, 2);
    // A 32-byte announcement and two pieces of 32 + 8 bytes each.
    let (start, rest) = split.split_at(32);
    let (one, two) = rest.split_at(40);
    let mut unexpected = vec![];
    for (name, bytes) in [
        ("wrong magic", vec![0]),
        ("wrong header size", altered(&whole, 4, 31)[..5].to_vec()),
        ("empty fragment count", altered(&whole[..12], 8, 0)),
        ("bad flag", altered(&whole, 28, 2)[..29].to_vec()),
        (
            "first byte of refusal",
            altered(&whole, 32, 4)[..33].to_vec(),
        ),
        (
            "first byte in a fragment",
            altered(&split, 64, 4)[..65].to_vec(),
        ),
        ("refusal before EOF", altered(&whole, 32, 4)),
        ("partial refusal", altered(&whole[..36], 32, 4)),
        ("partial invocation", altered(&whole[..40], 32, 2)),
        ("partial argument overflow", altered(&whole[..40], 36, 1)),
        ("partial payload overflow", altered(&whole[..44], 40, 1)),
        ("fragmented refusal", altered(&split[..72], 64, 4)),
        ("invocation", altered(&whole, 32, 2)),
        ("unknown kind", altered(&whole, 32, 99)),
        ("last only", two.to_vec()),
        ("gap", [start, two].concat()),
        ("no announcement", rest.to_vec()),
        ("underfilled", altered(&split, 12, 17)),
        ("short payload header", altered(&whole[..47], 12, 15)),
        ("overflow", altered(&split, 12, 15)),
        ("repeated announcement", [start, &split].concat()),
        ("duplicate", [start, one, one, two].concat()),
        ("out of order", [start, two, one].concat()),
        ("changed count", altered(&split, 32 + 8, (4 << 16) | 1)),
        ("changed channel", altered(&split, 32 + 24, 1)),
        ("zero count", altered(&whole, 8, 0)),
        ("out of range", altered(&whole, 8, (1 << 16) | 1)),
        (
            "out of range before EOF",
            altered(&whole[..32], 8, (1 << 16) | 1),
        ),
        ("short payload before EOF", altered(&whole[..32], 12, 15)),
        ("no announcement before EOF", one[..32].to_vec()),
        (
            "wrong length before EOF",
            [start, one, &altered(&two[..32], 12, 9)].concat(),
        ),
        ("replaced", [start, &whole].concat()),
        ("payload too long", altered(&whole, 40, 1)),
        ("arguments too long", altered(&whole, 36, 1)),
        (
            "undeclared byte",
            altered(&[whole.clone(), vec![0]].concat(), 12, 17),
        ),
        (
            "missing argument header",
            altered(
                &altered(&altered(&[whole.clone(), vec![0]].concat(), 12, 17), 40, 1),
                36,
                1,
            ),
        ),
    ] {
        let end = exchange(&bytes).await;
        if end != End::Unknown {
            unexpected.push((name, end));
        }
    }
    assert!(unexpected.is_empty(), "{unexpected:?}");
}

#[tokio::test(start_paused = true)]
async fn every_prefix_of_a_valid_stop_ack_can_end_in_fin() {
    let ack = reply().await;
    for bytes in [ack.clone(), in_pieces(&ack, 2)] {
        for cut in 0..bytes.len() {
            assert_eq!(exchange(&bytes[..cut]).await, End::HungUp, "cut at {cut}");
        }
        assert_eq!(exchange(&bytes).await, End::Confirmed);
    }
    // The first byte of the length is 1, but there is room for 257 bytes.
    let mut large = altered(&ack, 12, 16 + 257);
    large = altered(&large, 36, 257);
    large = altered(&large, 40, 257);
    large.extend(496_u64.to_le_bytes());
    large.extend(241_u64.to_le_bytes());
    large.extend(10_u32.to_le_bytes());
    large.extend(2_u32.to_le_bytes());
    large.extend(229_u32.to_le_bytes());
    large.extend([0; 229]);
    assert_eq!(exchange(&large[..37]).await, End::HungUp);
    assert_eq!(exchange(&large).await, End::Confirmed);
}

#[tokio::test(start_paused = true)]
async fn every_argument_header_is_checked_across_reads_and_fragments() {
    // The first value and the body contain bytes that are not tags. A
    // second tag begins at 77, after a five-byte value, and its size at 81.
    let mut bytes = altered(&reply().await, 12, 16 + 40 + 8);
    bytes = altered(&bytes, 36, 40);
    bytes = altered(&bytes, 40, 48);
    bytes.extend(496_u64.to_le_bytes());
    bytes.extend(24_u64.to_le_bytes());
    for size in [5_u32, 3] {
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(size.to_le_bytes());
        bytes.extend(vec![99; size as usize]);
    }
    bytes.extend([99; 8]);
    for cut in 64..bytes.len() {
        assert_eq!(exchange(&bytes[..cut]).await, End::HungUp, "cut at {cut}");
    }
    assert_eq!(exchange(&bytes).await, End::Confirmed);
    let bad_tag = altered(&bytes, 77, 99);
    let too_long = altered(&bytes, 81, 100);
    for (bad, at) in [(&bad_tag, 77), (&too_long, 81)] {
        for cut in at + 1..bytes.len() {
            assert_eq!(exchange(&bad[..cut]).await, End::Unknown, "cut at {cut}");
        }
        // Four-byte pieces split both the tag and the length. Stop after
        // the piece containing the first bad byte, before the final piece.
        let split = in_pieces(bad, 16);
        let cut = 32 + ((at - 32) / 4 + 1) * (32 + 4);
        assert_eq!(exchange(&split[..cut]).await, End::Unknown);
    }
    assert_eq!(exchange(&in_pieces(&bytes, 16)).await, End::Confirmed);
}

#[tokio::test(start_paused = true)]
async fn other_messages_may_still_be_in_pieces() {
    let whole = reply().await;
    let split = in_pieces(&whole, 2);
    let note = in_pieces(&dtx::call(4, SCREEN, true, false), 2);
    let same_number = in_pieces(&dtx::call(LAST_CALL, SCREEN, true, false), 2);
    let other_channel = altered(&split, 24, 2);
    let other_turn = altered(&split, 20, 2);
    for bytes in [
        whole.clone(),
        split.clone(),
        [&note[..32], &whole].concat(),
        [&same_number[..32], &whole].concat(),
        [&other_channel[..32], &whole].concat(),
        [&other_turn[..32], &whole].concat(),
        [&split[..72], &note[..32], &split[72..]].concat(),
        [&split[..32], &note, &split[32..]].concat(),
        [altered(&whole, 16, 9), whole.clone()].concat(),
        [whole.clone(), whole.clone()].concat(),
    ] {
        assert_eq!(exchange(&bytes).await, End::Confirmed);
    }
}

#[tokio::test(start_paused = true)]
async fn a_close_alone_is_not_a_reply() {
    let answer = reply().await;
    for bytes in [
        vec![],
        answer[..47].to_vec(),
        in_pieces(&answer, 2)[..72].to_vec(),
        altered(&answer, 16, 9),
        altered(&answer, 20, 0),
    ] {
        assert_eq!(exchange(&bytes).await, End::HungUp);
    }
    let (mut ours, _peer) = tokio::io::duplex(4096);
    let until = Instant::now() + END;
    let end = timeout_at(until, stop(&mut ours, &mut Inbox::default(), until)).await;
    assert!(end.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_malformed_stop_header_invalidates_only_its_own_reading_even_on_eof() {
    let header = altered(&reply().await[..32], 8, 0);
    let (ours, mut peer) = tokio::io::duplex(4096);
    let turns = Turns::default();
    let reading = begin(async { Ok(ours) }, async { true }, turns.clone(), true);
    let mut inbox = Inbox::default();
    for id in [1, 2] {
        assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
    }
    let screen = dtx::call(2, SCREEN, Value::Data(tests::screen_of(false, None)), false);
    peer.write_all(&screen).await.unwrap();
    assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, LAST_CALL);
    peer.write_all(&header).await.unwrap();
    peer.shutdown().await.unwrap();
    assert!(!reading.await.unwrap().has_ended);
    assert!(!turns.are_stuck());
    assert!(inbox.next(&mut peer).await.unwrap().is_none());
    fresh_read(turns).await;
}

#[tokio::test(start_paused = true)]
async fn only_a_live_tunnel_distinguishes_a_service_close_from_a_lost_connection() {
    let reply = reply().await;
    for live in [true, false] {
        for (response, ended) in [
            (vec![], live),
            (reply[..47].to_vec(), live),
            (in_pieces(&reply, 2)[..72].to_vec(), live),
            // Missing the announcement is malformed, even followed by EOF.
            (in_pieces(&reply, 2)[32..].to_vec(), false),
            (
                [
                    &in_pieces(&dtx::call(4, SCREEN, true, false), 2)[..32],
                    &reply,
                ]
                .concat(),
                true,
            ),
        ] {
            let (ours, mut peer) = tokio::io::duplex(4096);
            let turns = Turns::default();
            let reading = begin(async { Ok(ours) }, async move { live }, turns.clone(), true);
            let mut inbox = Inbox::default();
            for id in [1, 2] {
                assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
            }
            let screen = dtx::call(2, SCREEN, Value::Data(tests::screen_of(false, None)), false);
            peer.write_all(&screen).await.unwrap();
            let stop = inbox.next(&mut peer).await.unwrap().unwrap();
            assert!(stop.id == LAST_CALL && stop.wants_reply);
            peer.write_all(&response).await.unwrap();
            peer.shutdown().await.unwrap();
            let raw = reading.await.unwrap();
            assert_eq!(raw.has_ended, ended);
            assert_eq!(turns.are_stuck(), !live && !ended);
            assert!(inbox.next(&mut peer).await.unwrap().is_none());
            fresh_read(turns).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_reply_on_another_channel_cannot_confirm_this_call() {
    assert_eq!(exchange(&altered(&reply().await, 24, 1)).await, End::HungUp);
}

#[tokio::test(start_paused = true)]
async fn both_forms_of_eof_but_not_a_reset_can_end_a_partial_reply() {
    struct Failure(io::ErrorKind);
    impl tokio::io::AsyncRead for Failure {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Err(self.0.into()))
        }
    }
    let whole = reply().await;
    let split = in_pieces(&whole, 2);
    for (kind, on_empty, on_partial) in [
        (io::ErrorKind::UnexpectedEof, End::HungUp, End::HungUp),
        (io::ErrorKind::ConnectionReset, End::HungUp, End::Unknown),
        (io::ErrorKind::BrokenPipe, End::HungUp, End::HungUp),
        (io::ErrorKind::Other, End::Unknown, End::Unknown),
        (io::ErrorKind::TimedOut, End::Unknown, End::Unknown),
    ] {
        for (bytes, expected) in [
            (&[][..], on_empty),
            (&whole[..47], on_partial),
            (&split[..72], on_partial),
            (&split[..], End::Confirmed),
        ] {
            let mut stream = tokio::io::join(bytes.chain(Failure(kind)), tokio::io::sink());
            let end = stop(&mut stream, &mut Inbox::default(), Instant::now() + END).await;
            assert_eq!(end, expected, "{kind:?}");
        }
    }
}

/// A stop response is already arriving when another message needs a reply.
/// Closing the peer after delivering the message makes that write fail.
#[tokio::test(start_paused = true)]
async fn a_broken_notification_write_does_not_drop_a_complete_stop_already_in_flight() {
    let split = in_pieces(&reply().await, 2);
    let note = dtx::call(5, SCREEN, true, true);
    for boundary in [0, 32, 72] {
        let (ours, mut peer) = tokio::io::duplex(8192);
        let reading = begin(
            async { Ok(ours) },
            std::future::pending(),
            Turns::default(),
            true,
        );
        let screen = dtx::call(2, SCREEN, Value::Data(tests::screen_of(false, None)), false);
        peer.write_all(&screen).await.unwrap();
        let mut inbox = Inbox::default();
        for id in [1, 2, LAST_CALL] {
            assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
        }
        let (before, after) = split.split_at(boundary);
        peer.write_all(&[before, &note, after].concat())
            .await
            .unwrap();
        drop(peer);
        let tree = timeout(END, reading).await.unwrap().unwrap();
        assert!(tree.has_ended);
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_notification_write_cannot_finish_a_partial_reply() {
    let split = in_pieces(&reply().await, 2);
    let note = dtx::call(5, SCREEN, true, true);
    let unrelated = in_pieces(&dtx::call(6, SCREEN, true, false), 2);
    let screen = dtx::call(2, SCREEN, Value::Data(tests::screen_of(false, None)), false);
    for (prefix, pending) in [
        (&split[..0], false),
        (&unrelated[..32], false),
        (&split[..32], true),
        (&split[..72], true),
    ] {
        for live in [true, false] {
            let (ours, mut peer) = tokio::io::duplex(8192);
            let turns = Turns::default();
            let reading = begin(async { Ok(ours) }, async move { live }, turns.clone(), true);
            peer.write_all(&screen).await.unwrap();
            let mut inbox = Inbox::default();
            for id in [1, 2, LAST_CALL] {
                assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
            }
            peer.write_all(&[prefix, &note].concat()).await.unwrap();
            drop(peer);
            let raw = reading.await.unwrap();
            assert_eq!(raw.has_ended, live && !pending);
            assert_eq!(turns.are_stuck(), !live);
            fresh_read(turns).await;
        }
    }
}

/// Poll the session only after both the reply and (at the boundary) its timer
/// can be ready. A timeout alone may still poll its inner future first.
#[tokio::test(start_paused = true)]
async fn the_stop_reply_must_be_observed_before_the_deadline() {
    let whole = reply().await;
    let split = in_pieces(&whole, 2);
    let screen = dtx::call(2, SCREEN, Value::Data(tests::screen_of(false, None)), false);
    let tick = Duration::from_millis(1);
    let mut outcomes = Vec::new();
    for pause in [END - tick, END, END + tick] {
        for (prefix, rest) in [(&whole[..0], &whole[..]), (&split[..72], &split[72..])] {
            let (mut stream, mut peer) = tokio::io::duplex(8192);
            peer.write_all(&screen).await.unwrap();
            let (mut caller, _answer) = oneshot::channel();
            let mut reading = Box::pin(session(&mut stream, &mut caller, true));
            let start = Instant::now();
            assert!(futures_util::poll!(reading.as_mut()).is_pending());
            let mut inbox = Inbox::default();
            for id in [1, 2, LAST_CALL] {
                assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
            }
            if !prefix.is_empty() {
                peer.write_all(prefix).await.unwrap();
                assert!(futures_util::poll!(reading.as_mut()).is_pending());
            }
            tokio::time::advance(pause).await;
            peer.write_all(rest).await.unwrap();
            assert_eq!(start.elapsed(), pause);
            let (tree, end) = reading.await;
            assert!(tree.is_ok());
            outcomes.push(end);
            drop(stream);
            assert!(inbox.next(&mut peer).await.unwrap().is_none());
        }
    }
    use End::{Confirmed, Unknown};
    assert_eq!(
        outcomes,
        [Confirmed, Confirmed, Unknown, Unknown, Unknown, Unknown]
    );
}

#[tokio::test(start_paused = true)]
async fn no_notification_write_after_the_stop_deadline() {
    let (input, mut peer) = tokio::io::duplex(4096);
    let mut sent = Vec::new();
    let mut stream = tokio::io::join(input, &mut sent);
    let mut inbox = Inbox::default();
    let mut waiting = Box::pin(stop(&mut stream, &mut inbox, Instant::now() + END));
    assert!(futures_util::poll!(waiting.as_mut()).is_pending());
    tokio::time::advance(END).await;
    peer.write_all(&dtx::call(5, SCREEN, true, true))
        .await
        .unwrap();
    assert_eq!(waiting.await, End::Unknown);
    drop(stream);
    assert!(sent == dtx::call(LAST_CALL, START, false, true));
}

/// Only the greeting and start fit. The stop write first gets polled again
/// when the peer closes, possibly at the same time as the timer.
#[tokio::test(start_paused = true)]
async fn a_blocked_stop_write_can_only_report_a_hangup_before_the_deadline() {
    let mut capabilities = Dictionary::new();
    capabilities.insert("com.apple.private.DTXConnection".into(), 1.into());
    let hello = dtx::call(1, "_notifyOfPublishedCapabilities:", capabilities, false);
    let start = dtx::call(2, START, true, false);
    let screen = dtx::call(2, SCREEN, Value::Data(tests::screen_of(false, None)), false);
    let tick = Duration::from_millis(1);
    let mut outcomes = Vec::new();
    for pause in [END - tick, END, END + tick] {
        let (out, peer) = tokio::io::duplex(hello.len() + start.len());
        let mut stream = tokio::io::join(&screen[..], out);
        let (mut caller, _answer) = oneshot::channel();
        let mut reading = Box::pin(session(&mut stream, &mut caller, true));
        assert!(futures_util::poll!(reading.as_mut()).is_pending());
        tokio::time::advance(pause).await;
        drop(peer);
        let (tree, end) = reading.await;
        assert!(tree.is_ok());
        outcomes.push(end);
    }
    assert_eq!(outcomes, [End::HungUp, End::Unknown, End::Unknown]);
}
