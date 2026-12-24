//! How a process that has the iPhone is asked to end, so that it can let go of
//! everything first.

/// Ends with Ctrl-C, when the system asks this process to end, and when its terminal
/// is closed. `nohup` still keeps it running after that.
pub async fn asked_to_end() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let printed = terminals();
        let mut hangup = (!ignores_hangup())
            .then(|| signal(SignalKind::hangup()).ok())
            .flatten();
        let closed = async {
            match &mut hangup {
                Some(hangup) => hangup.recv().await,
                None => std::future::pending().await,
            }
        };
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
                _ = closed => print_nowhere(&printed),
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(unix)]
fn ignores_hangup() -> bool {
    let mut now = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
    // SAFETY: with a null pointer this only reads, into memory that is large enough
    // and valid when it is all zeros.
    unsafe {
        libc::sigaction(libc::SIGHUP, std::ptr::null(), now.as_mut_ptr()) == 0
            && now.assume_init().sa_sigaction == libc::SIG_IGN
    }
}

/// Which of standard output and standard error go to a terminal.
#[cfg(unix)]
fn terminals() -> Vec<i32> {
    use std::io::IsTerminal;
    [
        (libc::STDOUT_FILENO, std::io::stdout().is_terminal()),
        (libc::STDERR_FILENO, std::io::stderr().is_terminal()),
    ]
    .into_iter()
    .filter_map(|(output, is_terminal)| is_terminal.then_some(output))
    .collect()
}

/// Printing to a closed terminal is an error, and `eprintln!` would panic in the
/// middle of letting go.
#[cfg(unix)]
fn print_nowhere(outputs: &[i32]) {
    use std::os::fd::AsRawFd;
    let Ok(nowhere) = std::fs::File::options().write(true).open("/dev/null") else {
        return;
    };
    for output in outputs {
        // SAFETY: both are open, and nothing else owns the standard ones.
        unsafe { libc::dup2(nowhere.as_raw_fd(), *output) };
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        env,
        io::{BufRead, BufReader},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    use super::*;

    #[tokio::test]
    #[ignore = "the others run it as a program"]
    async fn is_a_program() {
        let asked = async {
            // The signals are there once this has been looked at for the first time.
            let mut asked = std::pin::pin!(asked_to_end());
            tokio::select! {
                biased;
                () = &mut asked => {}
                () = async { println!("\nready") } => asked.await,
            }
        };
        asked.await;
        println!("\nended well");
    }

    /// What it printed, after a signal.
    fn after(signal: &str, by: &[&str]) -> (String, bool) {
        let this = env::current_exe().unwrap();
        let mut line: Vec<&str> = by.to_vec();
        line.extend([
            this.to_str().unwrap(),
            "ending::tests::is_a_program",
            "--exact",
            "--ignored",
            "--nocapture",
        ]);
        let mut child = Command::new(line[0])
            .args(&line[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap() == "ready"));
        let id = child.id().to_string();
        let sent = Command::new("kill").args([signal, &id]).status().unwrap();
        assert!(sent.success());
        let until = Instant::now() + Duration::from_secs(2);
        let mut ended = false;
        while !ended && Instant::now() < until {
            ended = child.try_wait().unwrap().is_some();
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        child.wait().unwrap();
        let rest: Vec<_> = lines.map_while(Result::ok).collect();
        (rest.join("\n"), ended)
    }

    #[test]
    fn closing_the_terminal_ends_it_like_any_other_request() {
        for signal in ["-HUP", "-TERM", "-INT"] {
            let (printed, ended) = after(signal, &[]);
            assert!(
                ended && printed.contains("ended well"),
                "{signal}: {printed}"
            );
        }
    }

    #[test]
    fn nohup_keeps_it_running() {
        let (printed, ended) = after("-HUP", &["nohup"]);
        assert!(!ended && !printed.contains("ended well"), "{printed}");
    }
}
