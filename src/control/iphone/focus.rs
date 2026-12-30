//! Requests accessibility focus without pressing the element.
//!
//! Based on `docs/spec/screen-reading-protocol.md`, sections 5.2 and 9.2. The request was
//! sent in Calculator on a real iPhone. See the Labs section of `docs/cli.md` for what was observed.

use std::{io, time::Duration};

use plist::{Dictionary, Value};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

use super::{
    dtx::{self, Inbox},
    listen::{SIGN, check_in, send},
};
use crate::control::Fault;

/// 0 is off. While it is 2, a finger only moves the focus and does not reach the app, so
/// that is never sent.
const MONITOR: &str = "deviceInspectorSetMonitoredEventType:";
const FOCUS: &str = "deviceInspectorFocusOnElement:";
const OPEN: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(3);

/// Comes back once the phone answered something that was asked after it. It never says
/// whether the focus moved.
pub async fn on<S>(open: impl Future<Output = io::Result<S>>, handle: &[u8]) -> Result<(), Fault>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let opened = timeout(OPEN, async {
        let mut stream = open.await?;
        check_in(&mut stream).await?;
        let mut capabilities = Dictionary::new();
        capabilities.insert("com.apple.private.DTXConnection".into(), 1.into());
        let hello = dtx::call(1, "_notifyOfPublishedCapabilities:", capabilities, false);
        let off = dtx::call(2, MONITOR, 0_i64, false);
        send(&mut stream, &[hello, off].concat()).await?;
        Ok::<_, io::Error>(stream)
    });
    // Nothing was asked for yet.
    let failed = |why: String| Fault::Failed(format!("the focus cannot be moved: {why}"));
    let mut stream = match opened.await {
        Ok(Ok(stream)) => stream,
        Ok(Err(why)) => return Err(failed(why.to_string())),
        Err(_) => return Err(failed("the iPhone did not answer in time".into())),
    };
    let moved = timeout(ANSWER, async {
        let there = dtx::call(3, FOCUS, element(handle), false);
        send(&mut stream, &[there, dtx::question(4, SIGN)].concat()).await?;
        let mut inbox = Inbox::default();
        while let Some(message) = inbox.next(&mut stream).await? {
            if message.answers(4) {
                return Ok::<_, io::Error>(());
            }
        }
        Err(io::ErrorKind::UnexpectedEof.into())
    });
    // Only this connection is gone, but it may have moved.
    match moved.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) | Err(_) => Err(Fault::Slow),
    }
}

pub(super) fn wrapped(kind: &str, value: impl Into<Value>) -> Value {
    let mut all = Dictionary::new();
    all.insert("ObjectType".into(), kind.into());
    all.insert("Value".into(), value.into());
    Value::Dictionary(all)
}

pub(super) fn element(handle: &[u8]) -> Value {
    let mut fields = Dictionary::new();
    let handle = wrapped("passthrough", Value::Data(handle.to_vec()));
    fields.insert("PlatformElementValue_v1".into(), handle);
    wrapped("AXAuditElement_v1", wrapped("passthrough", fields))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    use super::*;
    use crate::control::iphone::archive::{Archive, Item};

    /// The method, and the number or the element that came with it.
    type Call = (String, Option<i64>, Option<Vec<u8>>);
    type Log = Arc<Mutex<Vec<Call>>>;

    /// Answers the question at the end only if it `answers`.
    fn phone(answers: bool, log: &Log) -> DuplexStream {
        let (ours, mut theirs) = tokio::io::duplex(1 << 16);
        let log = log.clone();
        tokio::spawn(async move {
            let length = theirs.read_u32().await.unwrap() as usize;
            theirs.read_exact(&mut vec![0; length]).await.unwrap();
            let mut empty = Vec::new();
            plist::to_writer_xml(&mut empty, &Dictionary::new()).unwrap();
            let length = (empty.len() as u32).to_be_bytes();
            let greeting = [&length[..], &empty].concat();
            theirs.write_all(&greeting.repeat(2)).await.unwrap();
            let mut inbox = Inbox::default();
            while let Ok(Some(message)) = inbox.next(&mut theirs).await {
                let method = Archive::open(&message.body).unwrap();
                let method = method.root().and_then(Item::text).unwrap().to_owned();
                let argument = message.arguments.first().and_then(|a| Archive::open(a));
                let root = argument.as_ref().and_then(Archive::root);
                let handle = root.and_then(|e| {
                    let is_element = e.entry("ObjectType")?.text()? == "AXAuditElement_v1";
                    let fields = e.entry("Value")?.entry("Value")?;
                    let handle = fields.entry("PlatformElementValue_v1")?.entry("Value")?;
                    is_element.then(|| handle.bytes().map(<[u8]>::to_vec))?
                });
                let number = root.and_then(Item::number);
                log.lock().unwrap().push((method, number, handle));
                if message.wants_reply && answers {
                    let done = message.acknowledgement();
                    theirs.write_all(&done).await.unwrap();
                }
            }
        });
        ours
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_focus_is_moved_and_nothing_is_pressed() {
        let log = Log::default();
        let stream = phone(true, &log);
        on(async { Ok(stream) }, &[7; 20]).await.unwrap();
        let log = log.lock().unwrap();
        let methods: Vec<_> = log.iter().map(|(method, ..)| method.as_str()).collect();
        assert_eq!(
            methods,
            ["_notifyOfPublishedCapabilities:", MONITOR, FOCUS, SIGN]
        );
        assert_eq!((log[1].1, &log[2].2), (Some(0), &Some(vec![7; 20])));
    }

    #[tokio::test(start_paused = true)]
    async fn without_an_answer_it_may_have_moved() {
        let log = Log::default();
        let stream = phone(false, &log);
        let silent = on(async { Ok(stream) }, &[7; 20]).await;
        assert_eq!(silent, Err(Fault::Slow));
        let none = on(
            async { Err::<DuplexStream, _>(io::ErrorKind::NotFound.into()) },
            &[7],
        )
        .await;
        assert!(matches!(none, Err(Fault::Failed(_))));
    }
}
