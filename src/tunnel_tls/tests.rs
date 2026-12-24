use std::time::Duration;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex},
    time::sleep,
};

use super::*;

const SECRET: [u8; 32] = [0xA7; 32];
const ONE_MIB: usize = 1 << 20;

fn server(secret: [u8; 32], suites: &str) -> Ssl {
    let mut context = SslContext::builder(SslMethod::tls_server()).unwrap();
    context
        .set_max_proto_version(Some(SslVersion::TLS1_2))
        .unwrap();
    context.set_cipher_list(suites).unwrap();
    context.set_mode(SslMode::ACCEPT_MOVING_WRITE_BUFFER | SslMode::ENABLE_PARTIAL_WRITE);
    context.set_psk_server_callback(move |_, name, out| {
        assert_eq!(name, Some(&b""[..]));
        out[..32].copy_from_slice(&secret);
        Ok(32)
    });
    Ssl::new(&context.build()).unwrap()
}

async fn accept(stream: DuplexStream, ssl: Ssl) -> Result<SslStream<DuplexStream>, ssl::Error> {
    let mut stream = SslStream::new(ssl, stream).unwrap();
    Pin::new(&mut stream).accept().await?;
    Ok(stream)
}

/// Not the same twice within any packet.
fn text(length: usize) -> Vec<u8> {
    (0..length.div_ceil(4) as u32)
        .flat_map(u32::to_be_bytes)
        .take(length)
        .collect()
}

#[tokio::test]
async fn both_suites_carry_much_data_each_way_at_once() {
    for suite in SUITES.split(':') {
        // A record does not fit, so that every write has to wait.
        for room in [100, 5000, ONE_MIB] {
            let (ours, theirs) = duplex(room);
            let (ours, theirs) = tokio::join!(
                connect(ours, &SECRET),
                accept(theirs, server(SECRET, suite))
            );
            let (ours, theirs) = (ours.unwrap(), theirs.unwrap());
            assert_eq!(ours.ssl().current_cipher().unwrap().name(), suite);
            assert_eq!(ours.ssl().version_str(), "TLSv1.2");

            let sent = text(ONE_MIB + 7);
            let half = |stream: SslStream<DuplexStream>| {
                let sent = sent.clone();
                async move {
                    let (mut from, mut to) = tokio::io::split(stream);
                    let mut arrived = vec![0; sent.len()];
                    let writing = async {
                        let mut rest = &sent[..];
                        for n in (1..1500).step_by(7).chain([40_000, usize::MAX]) {
                            let (piece, after) = rest.split_at(rest.len().min(n));
                            to.write_all(piece).await.unwrap();
                            rest = after;
                        }
                        to.flush().await.unwrap();
                    };
                    let reading = from.read_exact(&mut arrived);
                    let ((), read) = tokio::join!(writing, reading);
                    read.unwrap();
                    assert!(arrived == sent, "{suite} {room}");
                }
            };
            tokio::join!(half(ours), half(theirs));
        }
    }
}

/// The adapter of the tunnel gives a write up and repeats it later.
#[tokio::test(start_paused = true)]
async fn a_write_that_was_given_up_and_repeated_arrives_once() {
    let (ours, theirs) = duplex(700);
    let (ours, theirs) = tokio::join!(
        connect(ours, &SECRET),
        accept(theirs, server(SECRET, SUITES))
    );
    let (mut ours, mut theirs) = (ours.unwrap(), theirs.unwrap());
    let sent = text(200_000);
    let whole = sent.clone();
    let reading = tokio::spawn(async move {
        let mut arrived: Vec<u8> = Vec::new();
        let mut piece = [0; 900];
        while arrived.len() < whole.len() {
            sleep(Duration::from_millis(3)).await;
            let n = theirs.read(&mut piece).await.unwrap();
            assert!(n > 0);
            arrived.extend(&piece[..n]);
        }
        assert!(arrived == whole);
    });
    let mut gave_up = 0;
    for packet in sent.chunks(1280) {
        let mut done = 0;
        while done < packet.len() {
            // From another place in memory every time.
            let again = packet[done..].to_vec();
            let wait = Duration::from_millis(1);
            match tokio::time::timeout(wait, ours.write(&again)).await {
                Ok(n) => done += n.unwrap(),
                Err(_) => gave_up += 1,
            }
        }
    }
    ours.flush().await.unwrap();
    reading.await.unwrap();
    assert!(gave_up > 50, "{gave_up}");
}

#[tokio::test]
async fn only_who_has_the_secret_gets_a_tunnel() {
    let (ours, theirs) = duplex(ONE_MIB);
    let theirs = accept(theirs, server([1; 32], SUITES));
    let (ours, theirs) = tokio::join!(connect(ours, &SECRET), theirs);
    assert!(theirs.is_err());
    let error = ours.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("the encryption of the tunnel failed")
    );

    // One that is too long for OpenSSL is not cut.
    let (ours, theirs) = duplex(ONE_MIB);
    let theirs = accept(theirs, server(SECRET, SUITES));
    let (ours, _) = tokio::join!(connect(ours, &[7; 5000]), theirs);
    assert_eq!(ours.unwrap_err().kind(), ErrorKind::InvalidData);
}

/// Carries records from the server and passes each through `change`.
async fn between(
    mut client: DuplexStream,
    mut server: DuplexStream,
    mut change: impl FnMut(usize, &mut Vec<u8>) -> bool,
) {
    let mut up = [0; 4096];
    let mut down = Vec::new();
    let mut piece = [0; 4096];
    let mut count = 0;
    loop {
        tokio::select! {
                   n = client.read(&mut up) => match n {
                       Ok(n) if n > 0 => {
        let _ = server.write_all(&up[..n]).await;
        }
                       _ => return,
                   },
                   n = server.read(&mut piece) => {
                       let n = n.unwrap_or(0);
                       if n == 0 {
                           return;
                       }
                       down.extend(&piece[..n]);
                       while down.len() >= 5 {
                           let length = 5 + usize::from(u16::from_be_bytes([down[3], down[4]]));
                           if down.len() < length {
                               break;
                           }
                           let mut record: Vec<u8> = down.drain(..length).collect();
                           let goes_on = change(count, &mut record);
                           count += 1;
                           let _ = client.write_all(&record).await;
                           if !goes_on {
                               return;
                           }
                       }
                   }
               }
    }
}

/// What the server sends: its hello, the end of it, the change to encrypted
/// records, its proof, and then data.
#[tokio::test]
async fn whatever_is_changed_or_cut_on_the_way_is_noticed() {
    const PROOF: usize = 3;
    const DATA: usize = 4;
    for at in 0..=DATA {
        for cut in [false, true] {
            // One byte of the head, some of the body, and the last one.
            for place in [0, 6, 12, 30, usize::MAX] {
                let (ours, near) = duplex(ONE_MIB);
                let (far, theirs) = duplex(ONE_MIB);
                tokio::spawn(between(near, far, move |n, record| {
                    let place = place.min(record.len() - 1);
                    if n != at {
                        return true;
                    }
                    if cut {
                        record.truncate(place);
                        return false;
                    }
                    record[place] ^= 0x40;
                    true
                }));
                let theirs = async {
                    let mut stream = accept(theirs, server(SECRET, SUITES)).await.ok()?;
                    let _ = stream.write_all(b"hello, iPhone here").await;
                    // Otherwise a longer record would be waited for.
                    let _ = stream.write_all(&[0; 60_000]).await;
                    Some(stream)
                };
                let ours = async {
                    let mut stream = connect(ours, &SECRET).await?;
                    assert_eq!(at, DATA, "{place} {cut}");
                    let mut first = [0; 18];
                    let read = stream.read_exact(&mut first).await;
                    assert_eq!(first, [0; 18]);
                    read
                };
                // A record that seems longer now waits for more, which never comes.
                let both = async { tokio::join!(ours, theirs) };
                let wait = Duration::from_millis(300);
                if let Ok((ours, _)) = tokio::time::timeout(wait, both).await {
                    let error = ours.unwrap_err();
                    if cut && at <= PROOF {
                        assert_eq!(error.kind(), ErrorKind::UnexpectedEof, "{at} {place}");
                    }
                } else {
                    assert!(!cut && at <= PROOF, "{at} {place}");
                }
            }
        }
    }
}

#[tokio::test]
async fn a_proper_end_is_no_error() {
    let (ours, theirs) = duplex(ONE_MIB);
    let (ours, theirs) = tokio::join!(
        connect(ours, &SECRET),
        accept(theirs, server(SECRET, SUITES))
    );
    let (mut ours, mut theirs) = (ours.unwrap(), theirs.unwrap());
    theirs.write_all(b"bye").await.unwrap();
    let _ = tokio::time::timeout(Duration::from_millis(50), theirs.shutdown()).await;
    let mut out = Vec::new();
    ours.read_to_end(&mut out).await.unwrap();
    assert_eq!(out, b"bye");
}

/// Only what OpenSSL really does with these suites.
#[tokio::test]
async fn the_first_message_offers_only_what_is_supported() {
    let (ours, mut theirs) = duplex(ONE_MIB);
    let asking = tokio::spawn(async move { connect(ours, &SECRET).await.map(|_| ()) });
    let mut head = [0; 5];
    theirs.read_exact(&mut head).await.unwrap();
    let mut hello = vec![0; usize::from(u16::from_be_bytes([head[3], head[4]]))];
    theirs.read_exact(&mut hello).await.unwrap();
    drop(theirs);
    assert_eq!(
        asking.await.unwrap().unwrap_err().kind(),
        ErrorKind::UnexpectedEof
    );

    let two = |at: usize| u16::from_be_bytes([hello[at], hello[at + 1]]);
    // The kind and length, the version, a random number, and no session.
    assert_eq!((hello[0], two(4), hello[38]), (1, 0x0303, 0));
    let suites = usize::from(two(39)) / 2;
    let suites: Vec<_> = (0..suites).map(|n| two(41 + 2 * n)).collect();
    assert_eq!(suites, [0x00AF, 0x008C]);
    let mut at = 41 + 2 * suites.len() + 2 + 2;
    let mut extensions = Vec::new();
    while at < hello.len() {
        extensions.push(two(at));
        at += 4 + usize::from(two(at + 2));
    }
    extensions.sort_unstable();
    // signature_algorithms, encrypt_then_mac, extended_master_secret and
    // renegotiation_info.
    assert_eq!(extensions, [0x000D, 0x0016, 0x0017, 0xFF01]);
}
