//! Help an agent on another computer to pair with an iPhone on this Wi-Fi.
//!
//! This computer only passes the messages of one pairing on. The key is made where the
//! agent runs, and nothing is saved here. It listens in the tailnet for one agent with
//! the owner's text, and on the Wi-Fi for iPhones that want to pair. It connects to
//! nobody, and passes nothing else on. The owner still has to trust this computer.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use base64::{Engine as _, prelude::BASE64_STANDARD};
use idevice::remote_pairing::{PAIRABLE_HOST_SERVICE_TYPE, PairableHostInfo};
use tokio::{
    io::{AsyncRead, WriteHalf, split},
    net::{TcpListener, TcpStream, tcp::OwnedWriteHalf},
    sync::{Notify, mpsc, oneshot},
    task::{AbortHandle, JoinSet},
    time::{Instant, sleep, timeout, timeout_at},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use uuid::Uuid;

pub use super::link::{Invitation, Tried, Why};
use super::{
    AGENT_NAME, Announced, Event, LIMITS, MODEL, is_iphone,
    link::{
        GREETING, LIFE, PHONES, ToFar, ToNear, VERSION, binding, is_answer, is_from_pairing,
        number, promise, read_message, receive, send, server, write_message,
    },
    next,
};
use crate::{
    phone::{Error, Result},
    serve::{
        state::{hash, random, same},
        tailnet::{self, TailnetOnly},
    },
};

/// So that the agent's side ends first, and can say why.
const EARLY: Duration = Duration::from_secs(5);
/// Of what goes to one iPhone, and as much back. A pairing needs about 4000 bytes.
const MOST_BYTES: usize = 64 * 1024;
/// More than a pairing has, however often its owner tries.
const MOST_EVENTS: usize = 200;
/// An iPhone says nothing for so long at most, while its owner types the code.
const SILENT: Duration = Duration::from_secs(5 * 60 + 10);
/// How long an iPhone has to read the last message.
const LAST_WORD: Duration = Duration::from_secs(1);

type Announce =
    Box<dyn Fn(&[(String, String)], &str, u16) -> Result<Option<Announced>> + Send + Sync>;

/// Waits for the agent. Nothing is announced on the Wi-Fi before the owner allowed it.
pub struct Near {
    agents: Agents,
    invitation: Invitation,
    until: Instant,
    /// Whether an iPhone may come from this address.
    is_near: fn(IpAddr) -> bool,
    announce: Announce,
}

impl Near {
    /// `address`: which of this computer's own Tailscale addresses to use, if not the first.
    pub async fn open(address: Option<IpAddr>, port: u16) -> Result<Self> {
        let failed = |e: std::io::Error| Error::Invalid(format!("not started: {e}"));
        let all = tailnet::local_addresses().map_err(failed)?;
        let ip = tailnet::choose(&all, address)?;
        let listener = TcpListener::bind((ip, port)).await.map_err(|e| {
            if e.kind() != std::io::ErrorKind::AddrInUse {
                return failed(e);
            }
            Error::Invalid(format!(
                "not started: another program uses port {port}, maybe `ohand serve`. Choose another port with --port"
            ))
        })?;
        let announce = |records: &[(String, String)], id: &str, port| {
            Announced::start(PAIRABLE_HOST_SERVICE_TYPE, records, id, port)
                .map(Some)
                .map_err(super::cannot_announce)
        };
        Self::with(listener, tailnet::allow, is_private, Box::new(announce))
    }

    pub(super) fn with(
        listener: TcpListener,
        allow: fn(IpAddr, IpAddr) -> bool,
        is_near: fn(IpAddr) -> bool,
        announce: Announce,
    ) -> Result<Self> {
        let address = listener
            .local_addr()
            .map_err(|e| Error::Invalid(format!("not started: {e}")))?;
        let (config, certificate) = server()?;
        let invitation = Invitation::new(address, certificate);
        let agents = Agents {
            listener: TailnetOnly {
                listener,
                allow,
                only: None,
            },
            tls: TlsAcceptor::from(config),
            secret: hash(&invitation.secret),
            greeting: JoinSet::new(),
            room: Room::new(2, 16),
        };
        Ok(Self {
            agents,
            invitation,
            until: Instant::now() + LIFE,
            is_near,
            announce,
        })
    }

    /// What the owner gives to the agent.
    pub fn invitation(&self) -> &Invitation {
        &self.invitation
    }

    #[cfg(test)]
    pub(super) fn ends_in(&mut self, life: Duration) {
        self.until = Instant::now() + life;
    }

    /// Passes one pairing on. Ends with it, and in any case after 10 minutes. The agent
    /// tells the owner a number, and `allows` says whether it is this one. There is only one
    /// try, so do not show it here. The code in [`Event::Code`] is for the owner's ears and
    /// for nothing else. `answered` hears it before the first answer goes to an iPhone. From
    /// then on it may be paired, whatever the agent says.
    ///
    /// `iphone` is its address in the tailnet, where the agent finds it afterwards.
    /// `leave.notify_one()` lets go of an iPhone that has no code yet, and the next one can
    /// come.
    pub async fn run(
        self,
        iphone: IpAddr,
        allows: impl AsyncFnOnce(u8) -> bool,
        leave: &Notify,
        tell: &dyn Fn(Event),
        answered: &dyn Fn(),
    ) -> std::result::Result<Paired, Why> {
        let until = self.until;
        timeout_at(until, self.pass_on(iphone, allows, leave, tell, answered))
            .await
            .unwrap_or(Err(Why::TimeOver))
    }

    async fn pass_on(
        self,
        iphone: IpAddr,
        allows: impl AsyncFnOnce(u8) -> bool,
        leave: &Notify,
        tell: &dyn Fn(Event),
        answered: &dyn Fn(),
    ) -> std::result::Result<Paired, Why> {
        let Self {
            mut agents,
            until,
            is_near,
            announce,
            ..
        } = self;
        let mut agent = Agent::new(agents.next().await)?;
        let about = About {
            iphone,
            until,
            is_near,
            announce,
        };
        let ended = tokio::select! {
            ended = agent.pass_on(&about, allows, leave, tell, answered) => ended,
            // Two parties have the text. Nobody can tell which one is the owner's.
            mut other = agents.next() => {
                let _ = send(&mut other, &ToFar::No(Why::UsedTwice)).await;
                Err(Why::UsedTwice)
            }
        };
        if let Err(why) = ended {
            agent.say(&ToFar::No(why)).await;
            return Err(why);
        }
        agent.say(&ToFar::Bye).await;
        Ok(Paired { agent, until })
    }
}

/// The iPhone is paired with the agent's computer. Nothing is announced any more, and
/// nobody else is let in.
pub struct Paired {
    agent: Agent,
    until: Instant,
}

impl Paired {
    /// What the agent's side could do with it. `None` when it did not say so in time.
    pub async fn tried(mut self) -> Option<Tried> {
        let said = timeout_at(self.until, self.agent.from.recv()).await;
        let Ok(Some(ToNear::Tried(tried))) = said else {
            return None;
        };
        self.agent.say(&ToFar::Bye).await;
        Some(tried)
    }
}

/// What stays the same for one pairing.
struct About {
    iphone: IpAddr,
    until: Instant,
    is_near: fn(IpAddr) -> bool,
    announce: Announce,
}

/// Whether an iPhone on the same Wi-Fi can have this address.
pub(super) fn is_private(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.is_private() || ip.is_link_local())
}

/// Keeps one device from using up every place.
struct Room {
    inside: Vec<(IpAddr, AbortHandle)>,
    from_one: usize,
    together: usize,
}

impl Room {
    fn new(from_one: usize, together: usize) -> Self {
        Self {
            inside: Vec::new(),
            from_one,
            together,
        }
    }

    fn has_place(&mut self, ip: IpAddr) -> bool {
        self.inside.retain(|(_, task)| !task.is_finished());
        let from_it = self.inside.iter().filter(|(other, _)| *other == ip);
        from_it.count() < self.from_one && self.inside.len() < self.together
    }
}

/// Lets in whoever has the secret.
struct Agents {
    listener: TailnetOnly,
    tls: TlsAcceptor,
    /// Its hash.
    secret: String,
    greeting: JoinSet<Option<TlsStream<TcpStream>>>,
    room: Room,
}

impl Agents {
    async fn next(&mut self) -> TlsStream<TcpStream> {
        loop {
            tokio::select! {
                (stream, from) = axum::serve::Listener::accept(&mut self.listener) => {
                    if !self.room.has_place(from.ip()) {
                        continue;
                    }
                    let _ = stream.set_nodelay(true);
                    let (tls, secret) = (self.tls.clone(), self.secret.clone());
                    let task = self.greeting.spawn(async move {
                        timeout(GREETING, greet(tls, stream, &secret)).await.ok()?
                    });
                    self.room.inside.push((from.ip(), task));
                }
                Some(greeted) = self.greeting.join_next() => {
                    if let Ok(Some(agent)) = greeted {
                        return agent;
                    }
                }
            }
        }
    }
}

async fn greet(tls: TlsAcceptor, stream: TcpStream, secret: &str) -> Option<TlsStream<TcpStream>> {
    let mut stream = tls.accept(stream).await.ok()?;
    let ToNear::Hello { version, secret: s } = receive(&mut stream).await.ok()? else {
        return None;
    };
    let why = match same(&hash(&s), secret) {
        false => Why::NotInvited,
        true if version != VERSION => Why::OtherVersion,
        true => return Some(stream),
    };
    let _ = send(&mut stream, &ToFar::No(why)).await;
    None
}

/// The one that was let in.
struct Agent {
    to: WriteHalf<TlsStream<TcpStream>>,
    from: mpsc::Receiver<ToNear>,
    /// See [`binding`].
    binding: [u8; 32],
    _reading: JoinSet<()>,
}

impl Agent {
    fn new(stream: TlsStream<TcpStream>) -> std::result::Result<Self, Why> {
        let binding = binding(stream.get_ref().1).map_err(|_| Why::Other)?;
        let (from, to) = split(stream);
        let (said, heard) = mpsc::channel(4);
        let mut reading = JoinSet::new();
        reading.spawn(read(from, said));
        Ok(Self {
            to,
            from: heard,
            binding,
            _reading: reading,
        })
    }

    async fn say(&mut self, what: &ToFar) -> bool {
        send(&mut self.to, what).await.is_ok()
    }

    async fn pass_on(
        &mut self,
        about: &About,
        allows: impl AsyncFnOnce(u8) -> bool,
        leave: &Notify,
        tell: &dyn Fn(Event),
        answered: &dyn Fn(),
    ) -> std::result::Result<(), Why> {
        // So neither side can choose what the number will be.
        let ours = random();
        let hash = promise(&ours);
        self.say(&ToFar::Promise { hash }).await;
        let Some(ToNear::Random { random: theirs }) = self.from.recv().await else {
            return Err(Why::Other);
        };
        self.say(&ToFar::Reveal { random: ours }).await;
        let number = number(&self.binding, &ours, &theirs);
        let is_allowed = tokio::select! {
            is_allowed = allows(number) => is_allowed,
            // It has nothing to say yet.
            _ = self.from.recv() => return Err(Why::Other),
        };
        if !is_allowed {
            return Err(Why::Refused);
        }
        let left = about.until - Instant::now();
        let seconds = left.saturating_sub(EARLY).as_secs();
        let iphone = about.iphone;
        self.say(&ToFar::Allowed { seconds, iphone }).await;

        let Some(ToNear::Announce { identifier, tag }) = self.from.recv().await else {
            return Err(Why::Other);
        };
        let (records, id) = entry(&identifier, &tag).ok_or(Why::Other)?;
        let phones = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await;
        let phones = phones.map_err(|_| Why::NotAnnounced)?;
        let port = phones.local_addr().map_err(|_| Why::NotAnnounced)?.port();
        let announced = (about.announce)(&records, &id, port).map_err(|_| Why::NotAnnounced)?;
        self.say(&ToFar::Listening).await;
        tell(Event::Listening);
        let ended = self
            .pair(&phones, about.is_near, leave, tell, answered)
            .await;
        drop(phones);
        if let Some(announced) = announced {
            announced.stop().await;
        }
        ended
    }

    async fn pair(
        &mut self,
        listener: &TcpListener,
        is_near: fn(IpAddr) -> bool,
        leave: &Notify,
        tell: &dyn Fn(Event),
        answered: &dyn Fn(),
    ) -> std::result::Result<(), Why> {
        let mut tasks = JoinSet::new();
        let mut room = Room::new(2, PHONES);
        let mut open: HashMap<u32, Phone> = HashMap::new();
        let mut devices = Vec::new();
        let (said, mut heard) = mpsc::channel(4);
        let mut last = 0;
        let mut events = 0;
        loop {
            tokio::select! {
                (stream, from) = next(listener) => {
                    while tasks.try_join_next().is_some() {}
                    if is_near(from.ip()) && room.has_place(from.ip()) {
                        last += 1;
                        let task = tasks.spawn(listen(stream, from, last, said.clone()));
                        room.inside.push((from.ip(), task));
                    }
                }
                Some((phone, heard)) = heard.recv() => {
                    let said = match heard {
                        Heard::Came(to, from, open_until) => {
                            let known = devices.iter().position(|ip| *ip == from);
                            let device = known.unwrap_or_else(|| {
                                devices.push(from);
                                devices.len() - 1
                            });
                            let device = u32::try_from(device).map_err(|_| Why::Other)?;
                            let left = MOST_BYTES;
                            open.insert(phone, Phone { to, left, _open: open_until });
                            ToFar::Came { phone, device }
                        }
                        // The agent's side let go of it already.
                        _ if !open.contains_key(&phone) => continue,
                        Heard::Said(message) => ToFar::Said { phone, message },
                        Heard::Gone => {
                            open.remove(&phone);
                            ToFar::Gone { phone }
                        }
                    };
                    if !self.say(&said).await {
                        return Err(Why::Other);
                    }
                }
                () = leave.notified() => {
                    // The agent's side knows whether it has a code.
                    if !self.say(&ToFar::Leave).await {
                        return Err(Why::Other);
                    }
                }
                said = self.from.recv() => match said.ok_or(Why::Other)? {
                    ToNear::Said { phone, message } => {
                        if !is_answer(&message) {
                            return Err(Why::Other);
                        }
                        if let Some(to) = open.get_mut(&phone) {
                            answered();
                            if !to.say(&message).await {
                                open.remove(&phone);
                                self.say(&ToFar::Gone { phone }).await;
                            }
                        }
                    }
                    // It has all that was sent, and hears that this is the end.
                    ToNear::Gone { phone } => drop(open.remove(&phone)),
                    ToNear::Event(event) => {
                        // These come with every device that looks, and are not said again.
                        let is_step =
                            !matches!(event, Event::Came | Event::NotStarted | Event::Ended);
                        events += usize::from(is_step);
                        if !is_fine(&event) || events > MOST_EVENTS {
                            return Err(Why::Other);
                        }
                        tell(event);
                    }
                    ToNear::Paired => return Ok(()),
                    ToNear::Failed(why) => return Err(why),
                    ToNear::Hello { .. }
                    | ToNear::Random { .. }
                    | ToNear::Announce { .. }
                    | ToNear::Tried(_) => {
                        return Err(Why::Other);
                    }
                },
            }
        }
    }
}

/// Apart from the rest, because it cannot stop in the middle.
async fn read(mut from: impl AsyncRead + Unpin, said: mpsc::Sender<ToNear>) {
    while let Ok(what) = receive(&mut from).await {
        if said.send(what).await.is_err() {
            return;
        }
    }
}

/// The entry in the iPhone's list. The agent's side only chooses what has to be its own,
/// so it cannot put a name of its choice on this Wi-Fi.
fn entry(identifier: &str, tag: &str) -> Option<(Vec<(String, String)>, String)> {
    let id = Uuid::parse_str(identifier).ok()?.to_string();
    let bytes = BASE64_STANDARD.decode(tag).ok()?;
    if id != identifier || bytes.len() != 6 {
        return None;
    }
    let host = PairableHostInfo::generate(AGENT_NAME, MODEL);
    let mut records = host.mdns_txt_records(&id);
    let own = records.iter_mut().find(|(key, _)| key == "authTag")?;
    own.1 = tag.to_owned();
    Some((records, id))
}

/// Whether the owner may hear this. The entry in the list is made here, so only this
/// computer says when it is there.
fn is_fine(event: &Event) -> bool {
    match event {
        Event::Code(code) => code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
        Event::WrongCodes(pause) => *pause <= LIFE,
        Event::Listening | Event::CannotStart(_) => false,
        _ => true,
    }
}

struct Phone {
    to: OwnedWriteHalf,
    /// How many bytes may still go there.
    left: usize,
    /// Nobody listens to the iPhone any more once this is gone.
    _open: oneshot::Sender<()>,
}

impl Phone {
    async fn say(&mut self, message: &str) -> bool {
        let Some(left) = self.left.checked_sub(message.len()) else {
            return false;
        };
        self.left = left;
        write_message(&mut self.to, message).await.is_ok()
    }
}

enum Heard {
    Came(OwnedWriteHalf, IpAddr, oneshot::Sender<()>),
    Said(String),
    Gone,
}

/// Until the iPhone leaves, or both sides are done with it.
async fn listen(stream: TcpStream, from: SocketAddr, phone: u32, said: mpsc::Sender<(u32, Heard)>) {
    if !is_iphone(&stream, LIMITS.first_word).await {
        return;
    }
    let _ = stream.set_nodelay(true);
    let (mut stream, to) = stream.into_split();
    let (open, mut let_go) = oneshot::channel();
    let came = Heard::Came(to, from.ip(), open);
    if said.send((phone, came)).await.is_err() {
        return;
    }
    let mut left = MOST_BYTES;
    loop {
        // It ends when this gives up in the middle.
        let message = tokio::select! {
            message = timeout(SILENT, read_message(&mut stream)) => message,
            _ = &mut let_go => break,
        };
        let Ok(Ok(message)) = message else { break };
        let Some(rest) = left.checked_sub(message.len()) else {
            break;
        };
        left = rest;
        // Only what belongs to the pairing.
        if is_from_pairing(&message) && said.send((phone, Heard::Said(message))).await.is_err() {
            return;
        }
    }
    let _ = said.send((phone, Heard::Gone)).await;
    // Closing at once could take back what was sent last.
    sleep(LAST_WORD).await;
}
