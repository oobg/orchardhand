//! How a command talks to the process that keeps the connection: a Unix socket,
//! or a named pipe on Windows. Nothing here can be reached over a network.
//!
//! Every message is JSON and an attachment, each after its length.

use std::{io, path::Path};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{
    answer::{Answer, Request, Why},
    devices::Found,
    net::Ask,
    saved::Address,
    screen_state::ScreenState,
    steps::{Draft, Kept},
};
use crate::notices::{self, Told};

/// Changes with the source, so that another build of `ohand` replaces the process in the
/// background instead of misunderstanding it. `build.rs` makes the second part.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "-", env!("OHAND_BUILD"));

const LONGEST_TEXT: usize = 4 * 1024 * 1024;
const LONGEST_ATTACHMENT: usize = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToKeeper {
    Work {
        version: String,
        address: Address,
        request: Request,
        /// How often the owner had taken control when this was asked for, if that is known.
        asked: Option<u64>,
        /// It wants to see what was measured.
        timing: bool,
    },
    /// The server wants the iPhone. What runs may end first.
    HandOver {
        version: String,
    },
    /// Asks for everything that happens to inputs from now on.
    Watch {
        version: String,
        address: Address,
    },
    /// Asks what is known about the screen. Nothing is asked of the iPhone.
    State {
        version: String,
        address: Address,
    },
    /// The same, and again whenever something else is known.
    Follow {
        version: String,
        address: Address,
    },
    /// Asks to hear whenever something on the screen moved. Nothing is asked of the iPhone.
    Moves {
        version: String,
        address: Address,
    },
    /// Waits for an event that only the process with the connection knows. Nothing is asked
    /// of the iPhone.
    Await {
        version: String,
        address: Address,
        event: notices::Kind,
        millis: u64,
    },
    /// Reads what a Safari tab sends and receives.
    Net {
        version: String,
        address: Address,
        ask: Ask,
        /// How often the owner had taken control when this was asked for.
        asked: u64,
    },
    /// After `Net`: the person has heard enough and waits for the result. After `Work`:
    /// the person stopped it. The answer is `Done` when it had not begun.
    Enough,
    Describe,
    /// The same as `Describe`, but only for this iPhone.
    Check {
        version: String,
        address: Address,
    },
    /// A slow command found a relay. Only the first one in this session should say so.
    RelayNotice {
        version: String,
        address: Address,
    },
    /// Makes a draft with this name of the steps so far. Works without the iPhone.
    Draft {
        version: String,
        name: String,
    },
    /// The names that this draft left out. Only for the owner at a terminal.
    LeftOut {
        version: String,
        name: String,
    },
    /// Ends an `ohand login` that the server is running.
    EndLogin,
    /// Must stay the same in every version.
    Stop,
}

/// `None` when it comes from another version, which may ask for something that is not
/// known here.
pub(crate) fn understood(message: Value) -> Option<ToKeeper> {
    let mut parts = message.as_object().into_iter().flat_map(|m| m.values());
    let version = parts.find_map(|part| part.get("version"));
    if version.is_some_and(|version| version != VERSION) {
        return None;
    }
    serde_json::from_value(message).ok()
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromKeeper {
    /// From here on, the request may have an effect.
    Started,
    /// For the person at the terminal.
    Say(String),
    /// The attachment is the picture, or the text that was read.
    Done(Box<Answer>),
    /// As the control module made it, so that new kinds pass through.
    Event(serde_json::Value),
    /// The attachment is the result, unless there is a reason why not.
    Net(Option<Why>),
    OtherVersion,
    OtherIphone,
    /// Nothing was begun, and the server takes over. For a request, how often the owner
    /// had taken control when it came, so that a take ends it there too.
    HandingOver(Option<u64>),
    /// Trying again does not help. Says what the person can do.
    Refused(String),
    Described(Found),
    RelayNotice(bool),
    State(Box<ScreenState>),
    /// Something on the screen moved. Not what.
    Moved,
    /// How the wait for an event ended.
    Told(Told),
    Drafted(Draft),
    LeftOut(Option<Kept>),
    Stopping,
    /// Whether there was one to end.
    LoginEnded(bool),
}

pub async fn send(
    to: &mut (impl AsyncWrite + Unpin),
    message: &impl Serialize,
    attachment: &[u8],
) -> io::Result<()> {
    let mut frame = Vec::with_capacity(256);
    frame.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut frame, message)?;
    let len = u32::try_from(frame.len() - 4).map_err(|_| io::ErrorKind::InvalidData)?;
    frame[..4].copy_from_slice(&len.to_le_bytes());
    let attachment_len = u32::try_from(attachment.len()).map_err(|_| io::ErrorKind::InvalidData)?;
    frame.extend_from_slice(&attachment_len.to_le_bytes());
    to.write_all(&frame).await?;
    if !attachment.is_empty() {
        to.write_all(attachment).await?;
    }
    to.flush().await
}

/// Waits until the other end has everything and leaves. On Windows, [`send`] returns
/// while a long message is still on its way, and the rest is lost if this process ends.
pub async fn until_left(from: &mut (impl AsyncRead + Unpin)) -> io::Result<()> {
    from.read(&mut [0]).await.map(|_| ())
}

pub async fn receive<T: DeserializeOwned>(
    from: &mut (impl AsyncRead + Unpin),
) -> io::Result<(T, Vec<u8>)> {
    let text = part(from, LONGEST_TEXT).await?;
    let attachment = part(from, LONGEST_ATTACHMENT).await?;
    Ok((serde_json::from_slice(&text)?, attachment))
}

/// Requests have no attachment. Drain it before replying, including on Windows.
pub(super) async fn request(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<ToKeeper>> {
    let text = part(from, LONGEST_TEXT).await?;
    let mut left = length(from, LONGEST_ATTACHMENT).await?;
    if left != 0 {
        let mut scratch = vec![0; left.min(64 * 1024)];
        while left != 0 {
            let n = left.min(scratch.len());
            from.read_exact(&mut scratch[..n]).await?;
            left -= n;
        }
    }
    let message = match serde_json::from_slice::<ToKeeper>(&text) {
        Ok(message) => message,
        // Distinguish unknown requests (replace the keeper) from broken JSON
        // (close the client). Keep the old duplicate-field semantics here.
        Err(_) => return Ok(understood(serde_json::from_slice(&text)?)),
    };
    use ToKeeper::*;
    let version = match &message {
        Work { version, .. }
        | HandOver { version }
        | Watch { version, .. }
        | State { version, .. }
        | Follow { version, .. }
        | Moves { version, .. }
        | Await { version, .. }
        | Net { version, .. }
        | Check { version, .. }
        | RelayNotice { version, .. }
        | Draft { version, .. }
        | LeftOut { version, .. } => version,
        Enough | Describe | EndLogin | Stop => return Ok(Some(message)),
    };
    Ok((version == VERSION).then_some(message))
}

async fn length(from: &mut (impl AsyncRead + Unpin), longest: usize) -> io::Result<usize> {
    let mut length = [0; 4];
    from.read_exact(&mut length).await?;
    let length = u32::from_le_bytes(length) as usize;
    if length > longest {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(length)
}

async fn part(from: &mut (impl AsyncRead + Unpin), longest: usize) -> io::Result<Vec<u8>> {
    let length = length(from, longest).await?;
    let mut data = vec![0; length];
    from.read_exact(&mut data).await?;
    Ok(data)
}

#[cfg(unix)]
mod local {
    use std::os::unix::fs::PermissionsExt;

    use tokio::net::{UnixListener, UnixStream};

    use super::*;

    const SOCKET: &str = "phone.sock";

    pub type Client = UnixStream;
    pub type Server = UnixStream;

    pub async fn connect(dir: &Path) -> io::Result<Client> {
        UnixStream::connect(dir.join(SOCKET)).await
    }

    pub struct Listener(UnixListener);

    impl Listener {
        /// Only for the owner of the lock, because it replaces an old socket.
        /// The folder is closed to other users already.
        pub fn open(dir: &Path) -> io::Result<Self> {
            let socket = dir.join(SOCKET);
            match std::fs::remove_file(&socket) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let listener = UnixListener::bind(&socket)?;
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self(listener))
        }

        pub async fn accept(&mut self) -> io::Result<Server> {
            Ok(self.0.accept().await?.0)
        }
    }
}

/// Other users can list the names of pipes, and by default they may open one for
/// reading only. They cannot ask for anything that way, and nothing is sent to
/// someone who did not ask.
#[cfg(windows)]
mod local {
    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };

    use super::*;
    use crate::cli::saved::write_private;

    /// Holds the name of the pipe. Because only this user can write the file,
    /// nobody else can pretend to be the other end.
    const NAME: &str = "phone.pipe";
    /// ERROR_PIPE_BUSY: between two clients, there is no free end for a moment.
    const BUSY: i32 = 231;

    pub type Client = NamedPipeClient;
    pub type Server = NamedPipeServer;

    pub async fn connect(dir: &Path) -> io::Result<Client> {
        let name = std::fs::read_to_string(dir.join(NAME))?;
        for _ in 0..100 {
            match ClientOptions::new().open(&name) {
                Err(e) if e.raw_os_error() == Some(BUSY) => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                other => return other,
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }

    pub struct Listener {
        name: String,
        next: NamedPipeServer,
    }

    impl Listener {
        pub fn open(dir: &Path) -> io::Result<Self> {
            let name = format!(r"\\.\pipe\ohand-{}", uuid::Uuid::new_v4().simple());
            // Clients on other computers are refused by default.
            let next = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&name)?;
            let new = dir.join("phone.pipe.new");
            write_private(&new, name.as_bytes())?;
            std::fs::rename(new, dir.join(NAME))?;
            Ok(Self { name, next })
        }

        /// Nothing is lost when this is dropped while it waits.
        pub async fn accept(&mut self) -> io::Result<Server> {
            loop {
                // Fails for a client that left again at once.
                let connected = self.next.connect().await;
                let next = ServerOptions::new().create(&self.name)?;
                let client = std::mem::replace(&mut self.next, next);
                if connected.is_ok() {
                    return Ok(client);
                }
            }
        }
    }
}

pub use local::{Client, Listener, Server, connect};

#[cfg(test)]
pub(crate) fn timings(name: &str, mut samples: Vec<std::time::Duration>) {
    samples.sort_unstable();
    println!(
        "{name} p50={:.2} p95={:.2} us",
        samples[49].as_secs_f64() * 1e6,
        samples[94].as_secs_f64() * 1e6
    );
}

#[cfg(test)]
#[tokio::test]
#[ignore]
async fn perf_t4_suite_wire_codec_and_ipc() {
    use std::{
        hint::black_box,
        pin::Pin,
        task::{Context, Poll},
        time::Instant,
    };
    struct Count(Client, usize);
    impl AsyncWrite for Count {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            let p = Pin::new(&mut self.0).poll_write(cx, buf);
            if matches!(p,Poll::Ready(Ok(n)) if n>0) {
                self.1 += 1;
            }
            p
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_flush(cx)
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_shutdown(cx)
        }
    }
    let store = crate::serve::state::temporary();
    let mut listener = Listener::open(store.dir()).unwrap();
    let mut client = Count(connect(store.dir()).await.unwrap(), 0);
    let mut server = listener.accept().await.unwrap();
    for kb in [1, 64] {
        let mut request = ToKeeper::Draft {
            version: VERSION.into(),
            name: String::new(),
        };
        let padding = kb * 1024 - serde_json::to_vec(&request).unwrap().len();
        if let ToKeeper::Draft { name, .. } = &mut request {
            *name = "*".repeat(padding);
        }
        for mb in [0, 1, 8] {
            let bytes = vec![42; mb << 20];
            let mut samples = vec![];
            for i in 0..110 {
                client.1 = 0;
                let start = Instant::now();
                tokio::join!(
                    async {
                        send(&mut client, black_box(&request), &bytes)
                            .await
                            .unwrap();
                        assert!(matches!(
                            receive::<FromKeeper>(&mut client.0).await.unwrap().0,
                            FromKeeper::Started
                        ));
                    },
                    async {
                        let value = self::request(&mut server).await.unwrap();
                        assert!(matches!(value, Some(ToKeeper::Draft { .. })));
                        send(&mut server, &FromKeeper::Started, &[]).await.unwrap();
                    }
                );
                if i >= 10 {
                    samples.push(start.elapsed());
                }
            }
            timings(&format!("ipc {kb}KiB {mb}MiB writes={}", client.1), samples);
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn requests_keep_the_next_frame_and_reject_impossible_lengths() {
    let mut bytes = Vec::new();
    send(
        &mut bytes,
        &ToKeeper::HandOver {
            version: "old".into(),
        },
        &vec![42; 131073],
    )
    .await
    .unwrap();
    send(&mut bytes, &ToKeeper::Stop, &[]).await.unwrap();
    let mut input = bytes.as_slice();
    assert!(request(&mut input).await.unwrap().is_none());
    assert!(matches!(
        request(&mut input).await.unwrap(),
        Some(ToKeeper::Stop)
    ));
    assert!(input.is_empty());
    for bad in [
        ((LONGEST_TEXT + 1) as u32).to_le_bytes().to_vec(),
        [
            0u32.to_le_bytes(),
            ((LONGEST_ATTACHMENT + 1) as u32).to_le_bytes(),
        ]
        .concat(),
    ] {
        assert_eq!(
            request(&mut bad.as_slice()).await.err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
    let mut truncated = &bytes[..bytes.len() - 1];
    assert!(request(&mut truncated).await.unwrap().is_none());
    assert_eq!(
        request(&mut truncated).await.err().unwrap().kind(),
        io::ErrorKind::UnexpectedEof
    );
}
