//! Pair with an iPhone on the Wi-Fi of another computer.
//!
//! That computer passes the messages on, see [`near`](super::near). The key is made
//! here and never leaves this computer. This one only connects to the other, so it needs
//! no open port and can be behind a proxy.

use std::{
    collections::HashMap,
    fmt, io,
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use idevice::remote_pairing::{PairableHostInfo, RpPairingFile};
use rustls::pki_types::ServerName;
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf, duplex, split},
    sync::{Mutex, Notify, mpsc},
    task::{AbortHandle, JoinSet},
    time::{Instant, timeout, timeout_at},
};
use tokio_rustls::TlsConnector;
use uuid::Uuid;

pub use super::link::{Invitation, Tried};
use super::{
    AGENT_NAME, Door, Event, Limits, MODEL, NOBODY, PATIENT, TOO_MANY, accept,
    link::{
        GREETING, LIFE, PHONES, ToFar, ToNear, VERSION, Why, binding, client, number, outcome,
        promise, read_message, receive, send, write_message,
    },
};
use crate::{
    identity::Pairing,
    native::{dial, proxy_for},
    phone::{Error, Result},
    proxy::LocalProxy,
    serve::{state::random, tailnet},
};

/// More than one message of the pairing.
const ROOM: usize = 64 * 1024;
/// For what is still on its way when it ends.
const GOODBYE: Duration = Duration::from_secs(5);

/// What happens here meanwhile.
#[derive(Clone, PartialEq, Eq)]
pub enum Told {
    /// The owner types it at the other computer.
    Number(u8),
    Event(Event),
}

/// Without the number, so that it gets into no log.
impl fmt::Debug for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(_) => f.write_str("Number(..)"),
            Self::Event(event) => event.fmt(f),
        }
    }
}

/// The iPhone is paired with this computer. Its last message may still have been lost on
/// the way, so connect once before you say that it works.
pub struct Paired {
    pub pairing: Pairing,
    /// Where the other computer sees the iPhone in the tailnet. Only connecting with the
    /// pairing shows if it is the right one.
    pub iphone: IpAddr,
    near: Near,
}

impl Paired {
    /// Tells the owner at the other computer what came of it.
    pub async fn tell(&mut self, tried: Tried) {
        self.near.say(ToNear::Tried(tried));
        self.near.goodbye().await;
    }
}

/// Pairs through the computer that made the invitation. It works once.
pub async fn through(
    invitation: &Invitation,
    proxy: Option<LocalProxy>,
    tell: &dyn Fn(Told),
) -> Result<Paired> {
    let address = invitation.address;
    // The iPhone has another address and may have a different NO_PROXY rule.
    let proxy = proxy_for(address.ip(), address.port(), proxy)?;
    let stream = dial(address.ip(), address.port(), proxy)
        .await
        .map_err(|e| {
            // It is the usual way to an iPhone, and this is none.
            let why = e.to_string().replace("the iPhone", "that computer");
            Error::Connect(format!(
                "cannot reach the computer near the iPhone: {why}. Check that it still waits"
            ))
        })?;
    over(stream, invitation, tell).await
}

fn lost() -> Error {
    error(Why::Other, false)
}

fn error(why: Why, answered: bool) -> Error {
    let outcome = outcome(answered);
    match why {
        Why::OtherVersion => Error::Invalid(format!(
            "the computer near the iPhone has another version of ohand. {outcome}"
        )),
        Why::NotInvited | Why::UsedTwice => Error::Invalid(format!(
            "this text is no longer good, or it was used twice. {outcome}. Ask the owner for a \
             new one"
        )),
        Why::Refused => Error::Invalid(format!(
            "the owner did not allow it, or typed another number. {outcome}"
        )),
        Why::NotAnnounced => Error::Connect(format!(
            "the computer near the iPhone could not announce itself on its Wi-Fi. {outcome}"
        )),
        Why::Nobody => Error::Connect(format!(
            "{NOBODY}. Check that it is on the same Wi-Fi as the computer that helps"
        )),
        Why::TooManyWrong => Error::Invalid(format!("{TOO_MANY}. Nothing was paired")),
        Why::Other | Why::TimeOver => Error::Connect(format!(
            "the computer near the iPhone ended it, or the connection was lost. {outcome}"
        )),
    }
}

/// The same over a connection that is there already.
pub(super) async fn over(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    invitation: &Invitation,
    tell: &dyn Fn(Told),
) -> Result<Paired> {
    let tls = TlsConnector::from(client(invitation.certificate)?);
    let name = ServerName::from(invitation.address.ip());
    let stream = timeout(GREETING, tls.connect(name, stream))
        .await
        .map_err(|_| lost())?
        .map_err(|e| match e.kind() {
            io::ErrorKind::InvalidData => Error::Invalid(
                "whatever answered is not the computer that made this text, so nothing was sent \
                 to it"
                    .into(),
            ),
            _ => lost(),
        })?;
    let binding = binding(stream.get_ref().1).map_err(|_| lost())?;
    let (from, mut to) = split(stream);
    let hello = ToNear::Hello {
        version: VERSION,
        secret: invitation.secret.clone(),
    };
    send(&mut to, &hello).await.map_err(|_| lost())?;

    // Apart from the rest, because neither can stop in the middle. Both end with this.
    let mut tasks = JoinSet::new();
    let (said, heard) = mpsc::channel(4);
    tasks.spawn(read(from, said));
    let (say, saying) = mpsc::unbounded_channel();
    tasks.spawn(write(to, saying));
    let mut near = Near {
        from: heard,
        to: say,
        answered: Arc::default(),
        _tasks: tasks,
    };

    let until = Instant::now() + LIFE;
    let ToFar::Promise { hash } = near.hear(until).await? else {
        return Err(lost());
    };
    let ours = random();
    near.say(ToNear::Random { random: ours });
    let theirs = match near.hear(until).await {
        Ok(ToFar::Reveal { random }) if promise(&random) == hash => random,
        _ => {
            return Err(Error::Invalid(
                "it ended before there was a number, and nothing was paired. Do not use this text \
                 again, and ask the owner for a new one"
                    .into(),
            ));
        }
    };
    tell(Told::Number(number(&binding, &theirs, &ours)));
    let ToFar::Allowed { seconds, iphone } = near.hear(until).await? else {
        return Err(lost());
    };
    if !iphone.is_ipv4() || !tailnet::in_range(iphone) {
        return Err(Error::Invalid(
            "the computer near the iPhone gave an address that is not from Tailscale. Nothing \
             was paired"
                .into(),
        ));
    }
    // See `wait` for the name.
    let pairing = RpPairingFile::generate(&Uuid::new_v4().to_string());
    let host = PairableHostInfo::generate(AGENT_NAME, MODEL);
    let id = &pairing.identifier;
    let mut records = host.mdns_txt_records(id).into_iter();
    let tag = records.find(|(key, _)| key == "authTag");
    near.say(ToNear::Announce {
        identifier: id.clone(),
        tag: tag.map(|(_, tag)| tag).unwrap_or_default(),
    });
    let ToFar::Listening = near.hear(until).await? else {
        return Err(lost());
    };
    tell(Told::Event(Event::Listening));

    let limits = Limits {
        total: Some(Duration::from_secs(seconds).min(until - Instant::now())),
        ..PATIENT
    };
    let result = pair(&mut near, &host, pairing, &limits, tell).await;
    match result {
        Ok(pairing) => {
            // Heard for sure, before anything here can end.
            near.say(ToNear::Paired);
            near.goodbye().await;
            Ok(Paired {
                pairing,
                iphone,
                near,
            })
        }
        Err(why) => {
            near.say(ToNear::Failed(why));
            near.goodbye().await;
            Err(error(why, near.answered.load(Ordering::Relaxed)))
        }
    }
}

async fn read(mut from: impl AsyncRead + Unpin, said: mpsc::Sender<ToFar>) {
    while let Ok(what) = receive(&mut from).await {
        if said.send(what).await.is_err() {
            return;
        }
    }
}

async fn write(mut to: impl AsyncWrite + Unpin, mut saying: mpsc::UnboundedReceiver<ToNear>) {
    while let Some(what) = saying.recv().await {
        if send(&mut to, &what).await.is_err() {
            return;
        }
    }
}

/// The computer near the iPhone.
struct Near {
    from: mpsc::Receiver<ToFar>,
    /// Never more than one pairing says.
    to: mpsc::UnboundedSender<ToNear>,
    /// Whether an iPhone got an answer.
    answered: Arc<AtomicBool>,
    /// They read and write.
    _tasks: JoinSet<()>,
}

impl Near {
    /// What it says before the pairing begins.
    async fn hear(&mut self, until: Instant) -> Result<ToFar> {
        match timeout_at(until, self.from.recv()).await {
            Ok(Some(ToFar::No(why))) => Err(error(why, false)),
            Ok(Some(said)) => Ok(said),
            Ok(None) => Err(lost()),
            Err(_) => Err(Error::Connect(
                "the computer near the iPhone did not go on in time. Nothing was paired".into(),
            )),
        }
    }

    /// The other one has everything when it answers this. Something else may still be on
    /// its way before that.
    async fn goodbye(&mut self) {
        let _ = timeout(GOODBYE, async {
            while !matches!(
                self.from.recv().await,
                Some(ToFar::Bye | ToFar::No(_)) | None
            ) {}
        })
        .await;
    }

    /// Whether it arrives shows when the next thing is heard.
    fn say(&self, what: ToNear) {
        let _ = self.to.send(what);
    }
}

/// The iPhones that came to the other computer.
struct Passed(Mutex<mpsc::Receiver<(DuplexStream, u32)>>);

impl Door for Passed {
    type Stream = DuplexStream;
    type Who = u32;

    async fn next(&self) -> (DuplexStream, u32) {
        match self.0.lock().await.recv().await {
            Some(phone) => phone,
            // Whoever sends them says why it ended.
            None => std::future::pending().await,
        }
    }

    /// The other computer has looked.
    async fn is_iphone(&self, _: &DuplexStream, _: Duration) -> bool {
        true
    }
}

async fn pair(
    near: &mut Near,
    host: &PairableHostInfo,
    pairing: RpPairingFile,
    limits: &Limits,
    tell: &dyn Fn(Told),
) -> std::result::Result<Pairing, Why> {
    let to = near.to.clone();
    let told = |event: Event| {
        // The other computer repeats no words from elsewhere.
        let safe = match &event {
            Event::CannotStart(_) => Event::NotStarted,
            event => event.clone(),
        };
        let _ = to.send(ToNear::Event(safe));
        tell(Told::Event(event));
    };
    let (came, phones) = mpsc::channel(PHONES);
    let mut passing = JoinSet::new();
    let result = {
        let door = Passed(Mutex::new(phones));
        let leave = Notify::new();
        let pairing = accept(&door, host, pairing, &told, &leave, limits);
        let ending = pass_on(near, &came, &leave, &mut passing);
        let (mut pairing, ending) = (Box::pin(pairing), std::pin::pin!(ending));
        tokio::select! {
            biased;
            result = &mut pairing => result.map_err(|e| {
                let said = e.to_string();
                match () {
                    () if said.contains(NOBODY) => Why::Nobody,
                    () if said.contains(TOO_MANY) => Why::TooManyWrong,
                    () => Why::Other,
                }
            }),
            // The iPhone may have the last message already, and then this must not be lost.
            why = ending => match timeout(Duration::from_secs(1), &mut pairing).await {
                Ok(Ok(pairing)) => Ok(pairing),
                _ => Err(why),
            },
        }
    };
    // So that all that was said is on its way before the end is.
    drop(came);
    let _ = timeout(GOODBYE, async {
        while passing.join_next().await.is_some() {}
    })
    .await;
    result
}

/// Brings what the iPhones say to the pairing, until the other computer ends it.
async fn pass_on(
    near: &mut Near,
    came: &mpsc::Sender<(DuplexStream, u32)>,
    leave: &Notify,
    passing: &mut JoinSet<()>,
) -> Why {
    let mut open: HashMap<u32, (WriteHalf<DuplexStream>, AbortHandle)> = HashMap::new();
    loop {
        match near.from.recv().await {
            Some(ToFar::Came { phone, device }) => {
                while passing.try_join_next().is_some() {}
                open.retain(|_, (_, answering)| !answering.is_finished());
                if open.len() == PHONES {
                    return Why::Other;
                }
                let (ours, theirs) = duplex(ROOM);
                let (from, to) = split(ours);
                let answering =
                    passing.spawn(answer(from, phone, near.to.clone(), near.answered.clone()));
                open.insert(phone, (to, answering));
                // Without a place it is let go of at once.
                let _ = came.try_send((theirs, device));
            }
            Some(ToFar::Said { phone, message }) => {
                if let Some((to, _)) = open.get_mut(&phone)
                    && write_message(to, &message).await.is_err()
                {
                    open.remove(&phone);
                }
            }
            Some(ToFar::Gone { phone }) => {
                if let Some((mut to, _)) = open.remove(&phone) {
                    let _ = to.shutdown().await;
                }
            }
            // Whoever has a code stays, see `accept`. It is not kept for later, because then
            // the next iPhone would be let go of.
            Some(ToFar::Leave) => leave.notify_waiters(),
            // Only this side knows how the pairing went.
            Some(ToFar::No(Why::Nobody | Why::TooManyWrong)) => return Why::Other,
            Some(ToFar::No(why)) => return why,
            _ => return Why::Other,
        }
    }
}

/// Brings the answers for one iPhone to the other computer.
async fn answer(
    mut from: ReadHalf<DuplexStream>,
    phone: u32,
    to: mpsc::UnboundedSender<ToNear>,
    answered: Arc<AtomicBool>,
) {
    while let Ok(message) = read_message(&mut from).await {
        answered.store(true, Ordering::Relaxed);
        if to.send(ToNear::Said { phone, message }).is_err() {
            return;
        }
    }
    let _ = to.send(ToNear::Gone { phone });
}
