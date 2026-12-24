//! Programs that run when something happens. Only the owner adds them, with
//! `ohand hook add` on this computer. No tool for agents leads here.
//!
//! They run in whichever process uses the iPhone, apart from everything that stops
//! an input. What they print is thrown away.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::{
        Semaphore,
        broadcast::{Receiver, error::RecvError},
    },
    task::JoinSet,
    time::timeout,
};

use crate::{
    cli::saved,
    notices::{Kind, Notice},
    phone::{Error, Result},
};

const FILE: &str = "hooks.json";
const MOST: usize = 20;
/// How many run at the same time. The others wait for their turn.
pub const AT_ONCE: usize = 4;
/// How long each may take.
pub const LONGEST: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hook {
    /// Never used again for another one.
    pub id: u64,
    pub on: Kind,
    /// The program with its whole path, and what it is given.
    pub command: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Hooks {
    last: u64,
    hooks: Vec<Hook>,
}

fn load(dir: &Path) -> Result<Hooks> {
    let file = dir.join(FILE);
    let data = match fs::read(&file) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Hooks::default()),
        Err(e) => return Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    };
    serde_json::from_slice(&data).map_err(|_| {
        Error::Invalid(format!(
            "{} is damaged, so no hook runs. Correct or delete it",
            file.display()
        ))
    })
}

fn change<T>(dir: &Path, change: impl FnOnce(&mut Hooks) -> Result<T>) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    saved::sweep(&dir.join(FILE));
    let mut hooks = load(dir)?;
    let done = change(&mut hooks)?;
    saved::replace(&dir.join(FILE), &hooks)?;
    Ok(done)
}

pub fn list(dir: &Path) -> Result<Vec<Hook>> {
    Ok(load(dir)?.hooks)
}

pub fn add(dir: &Path, on: Kind, mut command: Vec<String>) -> Result<Hook> {
    let program = command
        .first_mut()
        .ok_or_else(|| Error::Invalid("give a command".into()))?;
    // Whoever runs it later may have another folder and another PATH.
    let found =
        find(program).ok_or_else(|| Error::Invalid(format!("there is no program {program:?}")))?;
    *program = found
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Invalid("the path of the program is not Unicode".into()))?;
    change(dir, |hooks| {
        if hooks.hooks.len() >= MOST {
            return Err(Error::Invalid(format!(
                "there are {MOST} hooks already. Remove one first"
            )));
        }
        hooks.last += 1;
        let hook = Hook {
            id: hooks.last,
            on,
            command,
        };
        hooks.hooks.push(hook.clone());
        Ok(hook)
    })
}

/// `false` when there is none with this number.
pub fn remove(dir: &Path, id: u64) -> Result<bool> {
    change(dir, |hooks| {
        let before = hooks.hooks.len();
        hooks.hooks.retain(|hook| hook.id != id);
        Ok(hooks.hooks.len() < before)
    })
}

fn find(program: &str) -> Option<PathBuf> {
    const ENDINGS: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    let is_path = Path::new(program).components().count() > 1 || Path::new(program).is_absolute();
    let folders = if is_path {
        vec![env::current_dir().ok()?]
    } else {
        env::split_paths(&env::var_os("PATH")?).collect()
    };
    folders
        .iter()
        .flat_map(|folder| {
            ENDINGS
                .iter()
                .map(move |ending| folder.join(format!("{program}{ending}")))
        })
        .find(|file| is_program(file))
        .and_then(|file| std::path::absolute(file).ok())
}

fn is_program(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(file)
            .is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    file.is_file()
}

/// Runs the hooks for every notice. When this is dropped, those that still run are
/// ended.
pub async fn run(dir: PathBuf, notices: Receiver<Notice>) {
    run_for(dir, notices, LONGEST).await;
}

async fn run_for(dir: PathBuf, mut notices: Receiver<Notice>, longest: Duration) {
    let places = Arc::new(Semaphore::new(AT_ONCE));
    let mut running = JoinSet::new();
    loop {
        let notice = match notices.recv().await {
            Ok(notice) => notice,
            Err(RecvError::Lagged(missed)) => {
                eprintln!("warning: no hook ran for {missed} events, because too many came");
                continue;
            }
            Err(RecvError::Closed) => return,
        };
        while running.try_join_next().is_some() {}
        // Read each time, so that a change counts at once.
        let hooks = list(&dir).unwrap_or_else(|e| {
            eprintln!("warning: {e}");
            Vec::new()
        });
        let Ok(line) = serde_json::to_string(&notice) else {
            continue;
        };
        for hook in hooks.into_iter().filter(|hook| hook.on == notice.kind) {
            let Ok(place) = places.clone().acquire_owned().await else {
                return;
            };
            let line = format!("{line}\n");
            running.spawn(async move {
                let _place = place;
                if let Err(e) = carry_out(&hook, &line, longest).await {
                    eprintln!("warning: hook {} for {}: {e}", hook.id, hook.on.name());
                }
            });
        }
    }
}

async fn carry_out(hook: &Hook, line: &str, longest: Duration) -> io::Result<()> {
    let (program, arguments) = hook.command.split_first().ok_or(io::ErrorKind::NotFound)?;
    let mut command = Command::new(program);
    command
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(home) = dirs::home_dir() {
        command.current_dir(home);
    }
    // So that everything that it starts can be ended with it.
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    {
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    let mut child = command.spawn()?;
    let mut family = Family(child.id());
    let work = async {
        if let Some(mut input) = child.stdin.take() {
            // It does not have to read it.
            let _ = input.write_all(line.as_bytes()).await;
        }
        child.wait().await
    };
    let Ok(ended) = timeout(longest, work).await else {
        family.end().await;
        return Err(io::Error::other(format!(
            "ended, because it took more than {} seconds",
            longest.as_secs()
        )));
    };
    family.0 = None;
    match ended? {
        status if status.success() => Ok(()),
        status => Err(io::Error::other(format!("it failed with {status}"))),
    }
}

/// A program and what it started, unless that left its group. Ends them all when it
/// is dropped, if the program has not ended by itself.
struct Family(Option<u32>);

impl Family {
    fn killer(&mut self) -> Option<std::process::Command> {
        let id = self.0.take()?;
        #[cfg(unix)]
        let (program, arguments) = ("/bin/kill", ["-KILL".into(), "--".into(), format!("-{id}")]);
        #[cfg(windows)]
        let (program, arguments) = (
            "taskkill",
            ["/F".into(), "/T".into(), "/PID".into(), id.to_string()],
        );
        let mut killer = std::process::Command::new(program);
        killer
            .args::<_, String>(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Some(killer)
    }

    /// Without holding up the thread, which may have an input to stop.
    async fn end(&mut self) {
        if let Some(killer) = self.killer() {
            let _ = Command::from(killer).status().await;
        }
    }
}

/// Only when `ohand` itself ends.
impl Drop for Family {
    fn drop(&mut self) {
        if let Some(mut killer) = self.killer() {
            let _ = killer.status();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use tokio::time::sleep;
    use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

    use super::*;
    use crate::{notices::Feed, serve::state::temporary};

    const HELPER: &str = "hooks::tests::is_a_hook";

    /// This test program as a hook that does `what` with a file.
    fn hook(what: &str, file: &Path) -> Vec<String> {
        let program = env::current_exe().unwrap().to_str().unwrap().to_owned();
        let rest = [HELPER, "--exact", "--ignored", what, file.to_str().unwrap()];
        [program]
            .into_iter()
            .chain(rest.map(String::from))
            .collect()
    }

    #[test]
    #[ignore = "the others run it as a hook"]
    fn is_a_hook() {
        let mut arguments: Vec<_> = env::args().collect();
        let (Some(file), Some(what)) = (arguments.pop(), arguments.pop()) else {
            return;
        };
        let file = PathBuf::from(file);
        match what.as_str() {
            "copy" => {
                let text = io::read_to_string(io::stdin()).unwrap();
                fs::write(file, text).unwrap();
            }
            "count" => {
                let id = std::process::id();
                fs::write(file.join(id.to_string()), "").unwrap();
                std::thread::sleep(Duration::from_secs(60));
            }
            // It goes on when only the hook itself is ended.
            "start" => {
                let command = hook("tick", &file);
                let mut child = std::process::Command::new(&command[0])
                    .args(&command[1..])
                    .spawn()
                    .unwrap();
                child.wait().unwrap();
            }
            "tick" => loop {
                let mut ticks = fs::read(&file).unwrap_or_default();
                ticks.push(b'.');
                fs::write(&file, ticks).unwrap();
                std::thread::sleep(Duration::from_millis(20));
            },
            _ => {}
        }
    }

    async fn until<T>(mut look: impl FnMut() -> Option<T>) -> T {
        let found = async {
            loop {
                match look() {
                    Some(found) => return found,
                    None => sleep(Duration::from_millis(10)).await,
                }
            }
        };
        timeout(Duration::from_secs(20), found)
            .await
            .expect("it never came")
    }

    #[test]
    fn hooks_are_added_listed_and_removed() {
        let store = temporary();
        let dir = store.dir();
        assert!(list(dir).unwrap().is_empty());
        let command = hook("copy", dir);
        let first = add(dir, Kind::Taken, command.clone()).unwrap();
        assert_eq!((first.id, &first.command), (1, &command));
        assert!(remove(dir, 1).unwrap() && !remove(dir, 1).unwrap());
        assert_eq!(add(dir, Kind::Taken, command.clone()).unwrap().id, 2);
        assert!(add(dir, Kind::Taken, vec!["no-such-program".into()]).is_err());
        assert!(add(dir, Kind::Taken, vec!["./no-such-program".into()]).is_err());
        for _ in 1..MOST {
            add(dir, Kind::Lost, command.clone()).unwrap();
        }
        assert!(add(dir, Kind::Lost, command).is_err());
        fs::write(dir.join(FILE), "{").unwrap();
        assert!(list(dir).is_err() && remove(dir, 2).is_err());
    }

    #[tokio::test]
    async fn a_hook_gets_the_event_and_only_its_own_kind() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let (lost, taken) = (dir.join("lost"), dir.join("taken"));
        add(&dir, Kind::Lost, hook("copy", &lost)).unwrap();
        add(&dir, Kind::Taken, hook("copy", &taken)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let _running = AbortOnDropHandle::new(tokio::spawn(run(dir.clone(), feed.listen())));
        feed.tell(Kind::Returned);
        feed.tell(Kind::Lost);
        let text = until(|| fs::read_to_string(&lost).ok().filter(|t| t.ends_with('\n'))).await;
        let event: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (&event["type"], &event["seq"]),
            (&"control.lost".into(), &2.into())
        );
        assert!(!taken.exists());
    }

    #[tokio::test]
    async fn slow_hooks_wait_for_each_other_and_not_the_sender() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let counted = dir.join("counted");
        fs::create_dir(&counted).unwrap();
        add(&dir, Kind::Lost, hook("count", &counted)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let _running = AbortOnDropHandle::new(tokio::spawn(run(dir.clone(), feed.listen())));
        let began = Instant::now();
        (0..500).for_each(|_| feed.tell(Kind::Lost));
        assert!(began.elapsed() < Duration::from_secs(1));
        let count = || fs::read_dir(&counted).unwrap().count();
        until(|| (count() >= AT_ONCE).then_some(())).await;
        sleep(Duration::from_millis(500)).await;
        assert_eq!(count(), AT_ONCE);
    }

    #[tokio::test]
    async fn a_hook_that_takes_too_long_ends_with_all_it_started() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let ticks = dir.join("ticks");
        add(&dir, Kind::Lost, hook("start", &ticks)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let longest = Duration::from_secs(3);
        let running = run_for(dir.clone(), feed.listen(), longest);
        let _running = AbortOnDropHandle::new(tokio::spawn(running));
        feed.tell(Kind::Lost);
        let size = || fs::read(&ticks).map_or(0, |ticks| ticks.len());
        until(|| (size() > 0).then_some(())).await;
        sleep(longest).await;
        // Windows can take more than a second to end them.
        let ended = async {
            loop {
                let before = size();
                sleep(Duration::from_millis(500)).await;
                if size() == before {
                    return;
                }
            }
        };
        timeout(Duration::from_secs(20), ended)
            .await
            .expect("it still runs");
    }
}
