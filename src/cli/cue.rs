//! A single attempt. Never queue a write that might start after cancellation.
use super::waiting::{End, Waited};
use super::{Code, ReadySignal, Why};
use crate::elements::Language;
use Language::Korean;
use tokio::time::Instant;

pub(super) fn result(waited: &Waited, language: Language) -> &'static str {
    let reason = waited.reason.as_ref().map(|why| why.code.as_str());
    let (en, ko) = match waited.outcome {
        End::Changed => (
            "A new change was observed. Leave the setting as it is.",
            "새 변경을 확인했습니다. 설정은 그대로 두세요.",
        ),
        End::Already if reason.is_none() => (
            "Already at the goal. Leave it as it is.",
            "처음 확인했을 때 이미 목표 상태였습니다. 그대로 두세요.",
        ),
        End::Already => (
            "The goal was reached during the check. Leave it as it is.",
            "확인 중에 목표 상태가 됐습니다. 그대로 두세요.",
        ),
        End::TimedOut => (
            "Time ran out. Leave the setting as it is.",
            "시간이 끝났습니다. 설정은 그대로 두세요.",
        ),
        End::Stopped if matches!(reason, Some("taken_over" | "protected")) => (
            "Guide access ended. Stopped.",
            "안내 권한이 끝나 멈췄습니다.",
        ),
        _ => (
            "Could not confirm a change. Leave the setting as it is.",
            "변경을 확인하지 못했습니다. 설정은 그대로 두세요.",
        ),
    };
    if language == Korean { ko } else { en }
}

pub(super) fn unavailable(language: Language) -> &'static str {
    if language == Korean {
        "이 출력으로는 안내할 수 없어 멈췄습니다. 설정은 그대로 두세요. 터미널에서는 지원되는 낭독기와 --speak=ko가 필요합니다. 줄 출력은 전용 비차단 파이프나 소켓만 지원합니다."
    } else {
        "Could not deliver the guide. Leave the setting as it is. A terminal needs --speak with a supported voice. Line output needs a dedicated nonblocking pipe or socket."
    }
}

pub(super) fn failed() -> Why {
    Why::new(Code::Invalid, "could not safely deliver the ready signal")
}

pub(super) struct Cue {
    #[cfg(unix)]
    child: Option<tokio::process::Child>,
}

impl Cue {
    #[cfg(unix)]
    pub(super) async fn prepare(signal: ReadySignal) -> Result<Self, Why> {
        use super::speak::{Kind, Program};
        use std::process::Stdio;
        use tokio::process::Command;
        let ReadySignal::Speech(language) = signal else {
            writable(libc::STDERR_FILENO)?;
            return Ok(Self { child: None });
        };
        let program = Program::for_cue().map_err(|_| failed())?;
        let mut command = Command::new(&program.file);
        let code = if language == Korean { "ko" } else { "en" };
        // Probe the requested language without handing over any words.
        let mut probe = Command::new(&program.file);
        match program.kind {
            Kind::Say => {
                probe.args(["-v", "?"]);
            }
            Kind::Espeak => {
                probe.arg(format!("--voices={code}"));
            }
            _ => return Err(failed()),
        }
        let list = probe
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|_| failed())?;
        if !list.status.success() {
            return Err(failed());
        }
        let voices = String::from_utf8_lossy(&list.stdout);
        match program.kind {
            Kind::Say => {
                let voice = if language == Korean {
                    super::read_aloud::chosen(&voices)
                } else {
                    voices.lines().find_map(|line| {
                        let (name, locale) = line.split('#').next()?.trim_end().rsplit_once(' ')?;
                        locale.starts_with("en").then(|| name.trim().to_owned())
                    })
                }
                .filter(|name| !name.is_empty())
                .ok_or_else(failed)?;
                command.args(["-v", &voice]);
            }
            Kind::Espeak => {
                if !voices.lines().any(|line| {
                    line.split_whitespace()
                        .nth(1)
                        .is_some_and(|locale| locale.split('-').next() == Some(code))
                }) {
                    return Err(failed());
                }
                command.args(["--stdin", "-v", code]);
            }
            _ => return Err(failed()),
        }
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| failed())?;
        use std::os::fd::AsRawFd;
        writable(child.stdin.as_ref().ok_or_else(failed)?.as_raw_fd())?;
        Ok(Self { child: Some(child) })
    }

    #[cfg(not(unix))]
    pub(super) async fn prepare(_: ReadySignal) -> Result<Self, Why> {
        Err(failed())
    }

    pub(super) async fn deliver(
        self,
        words: &str,
        until: Instant,
        permit: impl Fn() -> Result<(), Why>,
    ) -> Result<(), Why> {
        #[cfg(not(unix))]
        {
            let _ = (words, until, permit);
            Err(failed())
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            if let Some(mut child) = self.child {
                let input = child.stdin.take().ok_or_else(failed)?;
                if child.try_wait().map_err(|_| failed())?.is_some() {
                    return Err(failed());
                }
                send(input.as_raw_fd(), words.as_bytes(), until, permit)?;
                drop(input);
                if !child.wait().await.is_ok_and(|status| status.success()) {
                    return Err(failed());
                }
                Ok(())
            } else {
                send(libc::STDERR_FILENO, b"ready\n", until, permit)
            }
        }
    }
}

#[cfg(unix)]
fn send(
    fd: std::os::fd::RawFd,
    bytes: &[u8],
    until: Instant,
    permit: impl Fn() -> Result<(), Why>,
) -> Result<(), Why> {
    writable(fd)?;
    permit()?;
    if Instant::now() >= until {
        return Err(Why::new(Code::Timeout, "the ready signal expired"));
    }
    // SAFETY: the descriptor and byte slice remain live for the one write.
    let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    if n == bytes.len() as isize {
        Ok(())
    } else {
        Err(failed())
    }
}

#[cfg(unix)]
fn writable(fd: std::os::fd::RawFd) -> Result<(), Why> {
    // Never change flags on a descriptor shared with the caller. On some
    // platforms MSG_DONTWAIT alone still blocks on a full local socket.
    // A regular file can block even with O_NONBLOCK.
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: on success fstat initializes stat, and poll borrows one descriptor.
    unsafe {
        if libc::fstat(fd, stat.as_mut_ptr()) != 0 {
            return Err(failed());
        }
        let kind = stat.assume_init().st_mode & libc::S_IFMT;
        if !matches!(kind, libc::S_IFIFO | libc::S_IFSOCK) {
            return Err(failed());
        }
        let flags = libc::fcntl(fd, libc::F_GETFL);
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLOUT,
            revents: 0,
        };
        if flags < 0
            || flags & libc::O_NONBLOCK == 0
            || libc::poll(&mut poll, 1, 0) != 1
            || poll.revents != libc::POLLOUT
        {
            return Err(failed());
        }
    }
    Ok(())
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::fd::AsRawFd,
        os::unix::net::UnixStream,
        time::Duration,
    };

    #[test]
    fn expiration_or_recall_at_publication_sends_no_cue() {
        for revoke in [true, false] {
            let (tx, mut rx) = UnixStream::pair().unwrap();
            tx.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_millis(10);
            let result = send(tx.as_raw_fd(), b"ready\n", until, || {
                if revoke {
                    return Err(Why::new(Code::Protected, "access ended"));
                }
                std::thread::sleep(Duration::from_millis(25));
                Ok(())
            });
            assert_eq!(
                result.unwrap_err().code,
                if revoke { "protected" } else { "timeout" }
            );
            drop(tx);
            let mut out = Vec::new();
            rx.read_to_end(&mut out).unwrap();
            assert!(out.is_empty());
        }
    }

    #[test]
    fn an_unwritable_cue_is_never_retried() {
        let (mut tx, mut rx) = UnixStream::pair().unwrap();
        tx.set_nonblocking(true).unwrap();
        let mut size = 0;
        while let Ok(n) = tx.write(&[1; 4096]) {
            size += n;
        }
        while let Ok(n) = tx.write(&[1]) {
            size += n;
        }

        let until = Instant::now() + Duration::from_secs(3);
        assert!(send(tx.as_raw_fd(), b"ready\n", until, || Ok(())).is_err());
        drop(tx);
        let mut out = Vec::new();
        rx.read_to_end(&mut out).unwrap();
        assert_eq!(out, vec![1; size]);
    }
}
