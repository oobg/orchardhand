//! Asks the iPhone which processes run, because its list says what is in front.

use std::{borrow::Cow, io};

use idevice::{
    IdeviceError, RsdService,
    dvt::{message::AuxValue, remote_server::RemoteServerClient},
};
use plist::{Dictionary, Value};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use super::{
    Socket,
    archive::{Archive, Item},
    dtx::{self, Inbox, Received},
};

const DEVICE_INFO: &str = "com.apple.instruments.server.services.deviceinfo";
/// The first channel that is opened.
const CHANNEL: u32 = 1;
/// Many times what an iPhone has.
const MOST_PROCESSES: usize = 10_000;
const MOST_FIELDS: usize = 100;
/// What the whole list may take in memory, in bytes. Many processes can name one text.
const LARGEST: usize = 16 << 20;
/// What every field counts for, however short it is.
const FIELD: usize = 128;

/// A connection that only asks for the list.
pub struct Processes<S = Socket> {
    stream: S,
    inbox: Inbox,
    last_id: u32,
    is_open: bool,
}

impl RsdService for Processes {
    fn rsd_service_name() -> Cow<'static, str> {
        RemoteServerClient::<Socket>::rsd_service_name()
    }

    async fn from_stream(stream: Socket) -> Result<Self, IdeviceError> {
        Ok(Self::over(stream))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Processes<S> {
    fn over(stream: S) -> Self {
        Self {
            stream,
            inbox: Inbox::default(),
            last_id: 0,
            is_open: false,
        }
    }

    pub async fn list(&mut self, only_front: bool) -> Result<Vec<Dictionary>, IdeviceError> {
        if !self.is_open {
            let name = AuxValue::archived_value(DEVICE_INFO);
            let arguments = vec![AuxValue::U32(CHANNEL), name];
            self.ask(0, "_requestChannelWithCode:identifier:", Some(arguments))
                .await?;
            self.is_open = true;
        }
        let answer = self.ask(CHANNEL, "runningProcesses", None).await?;
        let list = Archive::open(&answer.body).and_then(|list| processes(list.root()?, only_front));
        list.ok_or_else(|| odd("no process list, or one that is too large"))
    }

    async fn ask(
        &mut self,
        channel: u32,
        method: &str,
        arguments: Option<Vec<AuxValue>>,
    ) -> Result<Received, IdeviceError> {
        self.last_id = self.last_id.wrapping_add(1);
        let id = self.last_id;
        self.send(&dtx::question_on(channel, id, method, arguments))
            .await?;
        loop {
            let message = self.inbox.next(&mut self.stream).await?;
            let message = message.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
            if message.answers(id) {
                return Ok(message);
            }
            if message.refuses(id) {
                return Err(odd("the question about processes was refused"));
            }
            if message.wants_reply {
                self.send(&message.acknowledgement()).await?;
            }
        }
    }

    async fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes).await?;
        self.stream.flush().await
    }
}

fn odd(why: &str) -> IdeviceError {
    IdeviceError::UnexpectedResponse(why.into())
}

/// `None` when this is no list, when it leads back to itself, or when it is too much.
fn processes(list: Item<'_>, only_front: bool) -> Option<Vec<Dictionary>> {
    let members = list.members_up_to(MOST_PROCESSES)?;
    let mut left = LARGEST;
    let mut found = Vec::new();
    let mut marked = false;
    for member in members {
        if member.is_list() {
            return None;
        }
        // Something else in the list is no process.
        let Some(fields) = member.entries_up_to(MOST_FIELDS)? else {
            continue;
        };
        // The ordinary check needs only the foreground processes. Validate and
        // charge every field as before, but do not copy the rest of the phone's
        // process list. As in Dictionary::insert, the last present value wins.
        let include = !only_front || {
            let flag = fields.iter().rev().find_map(|(key, value)| {
                (key.text() == Some("foregroundRunning"))
                    .then_some(*value)
                    .flatten()
            });
            let flag = flag
                .and_then(Item::number_or_flag)
                .and_then(|v| v.as_boolean());
            marked |= flag.is_some();
            flag == Some(true)
        };
        let mut process = Dictionary::new();
        for (key, value) in fields {
            let (Some(key), Some(value)) = (key.text(), value) else {
                continue;
            };
            // Only what is plain is needed. Of anything else the name is enough.
            let text = value.text();
            let length = key.len() + text.map_or(0, str::len);
            left = left.checked_sub(FIELD + length)?;
            if !include {
                continue;
            }
            let value = match text {
                Some(text) => text.into(),
                None => value.number_or_flag().unwrap_or(Value::Data(Vec::new())),
            };
            process.insert(key.into(), value);
        }
        if include {
            found.push(process);
        }
    }
    // Distinguish an all-background list from one without foreground flags.
    if found.is_empty() && marked {
        found.push(Dictionary::from_iter([("foregroundRunning", false)]));
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use plist::Uid;
    use tokio::io::{DuplexStream, duplex};

    use super::*;

    fn uid(at: usize) -> Value {
        Value::Uid(Uid::new(at as u64))
    }

    fn object(fields: &[(&str, Vec<usize>)]) -> Value {
        let list = |items: &Vec<usize>| Value::Array(items.iter().map(|at| uid(*at)).collect());
        let fields = fields
            .iter()
            .map(|(name, items)| ((*name).to_owned(), list(items)));
        Value::Dictionary(fields.collect())
    }

    /// The first of `objects` after `$null` is the root.
    fn archive(objects: Vec<Value>) -> Vec<u8> {
        let objects = [vec!["$null".into()], objects].concat();
        let top = Dictionary::from_iter([("root", uid(1))]);
        let list =
            Dictionary::from_iter([("$objects", Value::Array(objects)), ("$top", top.into())]);
        let mut bytes = Vec::new();
        Value::from(list).to_writer_binary(&mut bytes).unwrap();
        bytes
    }

    fn read(objects: Vec<Value>) -> Option<Vec<Dictionary>> {
        processes(Archive::open(&archive(objects))?.root()?, false)
    }

    /// One process, named so often in the list.
    fn repeated(times: usize, name: &str) -> Vec<Value> {
        vec![
            object(&[("NS.objects", vec![2; times])]),
            object(&[("NS.keys", vec![3, 4, 5]), ("NS.objects", vec![6, 7, 8])]),
            "name".into(),
            "foregroundRunning".into(),
            "startDate".into(),
            name.into(),
            true.into(),
            object(&[("NS.time", vec![])]),
        ]
    }

    #[test]
    fn reads_the_plain_fields_and_the_names_of_the_others() {
        let list = read(repeated(2, "Calculator")).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["name"].as_string(), Some("Calculator"));
        assert_eq!(list[1]["foregroundRunning"].as_boolean(), Some(true));
        assert!(list[0].contains_key("startDate"));
        assert_eq!(read(vec![object(&[("NS.objects", vec![])])]), Some(vec![]));
    }

    #[test]
    fn background_processes_still_count_toward_the_limits() {
        let foreground = |objects| processes(Archive::open(&archive(objects))?.root()?, true);
        let mut list = repeated(500, "background");
        list[6] = false.into();
        let selected = foreground(list.clone()).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0]["foregroundRunning"].as_boolean(), Some(false));
        assert!(!selected[0].contains_key("name"));
        list[5] = "x".repeat(LARGEST / 100).into();
        assert!(foreground(list).is_none());
    }

    #[test]
    fn a_duplicate_foreground_flag_uses_the_last_present_value() {
        for (first, last) in [(true, false), (false, true)] {
            let mut list = repeated(1, "app");
            list[1] = object(&[
                ("NS.keys", vec![3, 4, 4, 4]),
                ("NS.objects", vec![6, 7, 8, 0]),
            ]);
            list[6] = first.into();
            list[7] = last.into();
            let data = Archive::open(&archive(list)).unwrap();
            let root = data.root().unwrap();
            let all = processes(root, false).unwrap();
            let selected = processes(root, true).unwrap();
            assert_eq!(
                super::super::shown_in(&all),
                super::super::shown_in(&selected)
            );
            assert_eq!(selected[0].contains_key("name"), last);
        }
    }

    #[test]
    fn more_than_the_limits_is_no_list() {
        assert!(read(repeated(MOST_PROCESSES, "a")).is_some());
        assert!(read(repeated(MOST_PROCESSES + 1, "a")).is_none());
        let long = "x".repeat(LARGEST / 100);
        assert!(read(repeated(90, &long)).is_some());
        assert!(read(repeated(110, &long)).is_none());
        let fields = |many| {
            let process = object(&[("NS.keys", vec![3; many]), ("NS.objects", vec![3; many])]);
            read(vec![
                object(&[("NS.objects", vec![2])]),
                process,
                "a".into(),
            ])
        };
        assert!(fields(MOST_FIELDS).is_some());
        assert!(fields(MOST_FIELDS + 1).is_none());
    }

    #[test]
    fn only_a_complete_list_is_accepted() {
        assert!(read(vec![uid(1)]).is_none());
        assert!(read(vec![object(&[("NS.objects", vec![1])])]).is_none());
        assert!(read(vec![object(&[("NS.objects", vec![2])]), uid(2)]).is_none());
        assert!(read(vec![object(&[("NS.objects", vec![]), ("NS.keys", vec![])])]).is_none());
        let mut incomplete = repeated(1, "Clock");
        incomplete[1] = object(&[("NS.keys", vec![3]), ("NS.objects", vec![])]);
        assert!(read(incomplete).is_none());
        assert!(read(vec!["text".into()]).is_none());
    }

    /// Answers the first question, for a channel, and each one after it with `body`.
    async fn phone(mut stream: DuplexStream, body: Vec<u8>) {
        let mut inbox = Inbox::default();
        let mut is_open = false;
        while let Ok(Some(message)) = inbox.next(&mut stream).await {
            if !message.wants_reply {
                continue;
            }
            // It says something of its own in between.
            let own = dtx::call(900, "_notifyOfPublishedCapabilities:", true, false);
            let body = if is_open { &body[..] } else { &[] };
            let answer = dtx::tests::answer_with(&message, body);
            is_open = true;
            if stream.write_all(&[own, answer].concat()).await.is_err() {
                return;
            }
        }
    }

    #[tokio::test]
    async fn asks_again_over_the_same_connection() {
        let (ours, theirs) = duplex(4096);
        tokio::spawn(phone(theirs, archive(repeated(3, "Clock"))));
        let mut processes = Processes::over(ours);
        for _ in 0..2 {
            assert_eq!(processes.list(false).await.unwrap().len(), 3);
        }
    }

    #[tokio::test]
    async fn an_answer_that_cannot_be_read_is_an_error() {
        let (ours, theirs) = duplex(4096);
        tokio::spawn(phone(theirs, b"no list".to_vec()));
        let failed = Processes::over(ours).list(true).await.unwrap_err();
        assert!(matches!(failed, IdeviceError::UnexpectedResponse(_)));
        let (ours, theirs) = duplex(4096);
        drop(theirs);
        let failed = Processes::over(ours).list(true).await.unwrap_err();
        assert!(matches!(failed, IdeviceError::Socket(_)));
    }
}
