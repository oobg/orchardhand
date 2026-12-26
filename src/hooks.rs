//! Programs that run when something happens. Only the owner adds them, with
//! `ohand hook add` on this computer. No tool for agents leads here.
//!
//! They run in whichever process uses the iPhone, apart from everything that stops
//! an input. What they print is thrown away.

use std::{
    collections::HashMap,
    env,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    sync::{
        Semaphore,
        broadcast::{Receiver, error::RecvError},
    },
    task::{AbortHandle, JoinSet},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::{
    aloud::warn_once,
    cli::{
        arrivals,
        logins::screens,
        rules::Rules,
        saved,
        setup::words::{Line, Words},
        switcher::Memory,
        why,
    },
    notices::{Feed, Kind, Notice},
    phone::{Error, Result},
    serve::desk::Logins,
};

const FILE: &str = "hooks.json";
const MOST: usize = 20;
/// How many run at the same time. The others wait for their turn.
pub const AT_ONCE: usize = 4;
/// Besides those, for what happens on the screen.
const AT_ONCE_FOR_THE_SCREEN: usize = 2;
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

/// The one place that everyone hears about an iPhone from, in whichever process has the
/// connection: the hooks, waiting agents, and whoever else listens to the feed. It tells by
/// itself when control changes hands, when another app comes, when the iPhone is locked and
/// when something else is known about the screen or changes there. Only the connection is up
/// to the caller, see [`crate::serve::broken`]. All of that and the hooks end when the set is
/// dropped.
pub(crate) fn open_feed(
    dir: &Path,
    screen: Memory,
    logins: Logins,
    stop: CancellationToken,
) -> (Feed, JoinSet<()>) {
    let feed = Feed::new(dir, stop).with_the_connection();
    let mut telling = JoinSet::new();
    telling.spawn(run(dir.to_owned(), feed.listen_for_hooks()));
    telling.spawn(feed.clone().follow());
    telling.spawn(feed.clone().follow_screen(screen.clone()));
    let rules = Rules::in_folder(dir.to_owned());
    telling.spawn(arrivals::follow(screen, rules, logins, feed.clone()));
    (feed, telling)
}

fn load(dir: &Path) -> Result<Hooks> {
    let file = dir.join(FILE);
    let data = match fs::read(&file) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Hooks::default()),
        Err(e) => return Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    };
    serde_json::from_slice(&data)
        .map_err(|_| why::HOOKS_DAMAGED.error(&[&file.display().to_string()]))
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
    let found = find(program).ok_or_else(|| why::NO_PROGRAM.error(&[&format!("{program:?}")]))?;
    *program = found
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Invalid("the path of the program is not Unicode".into()))?;
    change(dir, |hooks| {
        if hooks.hooks.len() >= MOST {
            return Err(why::MANY_HOOKS.error(&[&MOST.to_string()]));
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

pub(crate) fn find(program: &str) -> Option<PathBuf> {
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
async fn run(dir: PathBuf, notices: [Receiver<Notice>; 2]) {
    run_for(dir, notices, LONGEST).await;
}

/// A slow hook for what happens on the screen holds up none for anything else.
async fn run_for(dir: PathBuf, [rare, often]: [Receiver<Notice>; 2], longest: Duration) {
    tokio::join!(
        run_each(&dir, rare, longest),
        run_newest(&dir, often, longest)
    );
}

/// Agents could make it happen again and again.
fn failed(why: impl std::fmt::Display, otherwise: impl FnOnce()) {
    warn_once(Words::because(Line::HookFailed, why), otherwise);
}

/// Read each time, so that a change counts at once.
fn hooks_now(dir: &Path) -> Vec<Hook> {
    list(dir).unwrap_or_else(|e| {
        failed(&e, || complain!("warning: {e}"));
        Vec::new()
    })
}

/// What a hook gets now. The owner may have protected an app while others ran. `None` when it
/// says nothing any more.
fn line_for(notice: &Notice, rules: &Rules) -> Option<String> {
    let notice = notice.clone();
    let notice = notice.without(|app| screens::is_unnamed(rules, app))?;
    let line = serde_json::to_string(&notice).ok()?;
    Some(format!("{line}\n"))
}

async fn run_one(hook: Hook, line: String, longest: Duration) {
    if let Err(e) = carry_out(&hook, &line, longest).await {
        let why = format!("hook {} for {}: {e}", hook.id, hook.on.name());
        failed(&why, || complain!("warning: {why}"));
    }
}

/// Every notice counts.
async fn run_each(dir: &Path, mut notices: Receiver<Notice>, longest: Duration) {
    let rules = Rules::in_folder(dir.to_owned());
    let places = Arc::new(Semaphore::new(AT_ONCE));
    let mut running = JoinSet::new();
    loop {
        let notice = match notices.recv().await {
            Ok(notice) => notice,
            Err(RecvError::Lagged(missed)) => {
                let why = format!("no hook ran for {missed} events, because too many came");
                failed(&why, || complain!("warning: {why}"));
                continue;
            }
            Err(RecvError::Closed) => return,
        };
        while running.try_join_next().is_some() {}
        let hooks = hooks_now(dir).into_iter();
        for hook in hooks.filter(|hook| hook.on == notice.kind) {
            let Ok(place) = places.clone().acquire_owned().await else {
                return;
            };
            let Some(line) = line_for(&notice, &rules) else {
                break;
            };
            running.spawn(async move {
                let _place = place;
                run_one(hook, line, longest).await;
            });
        }
    }
}

/// These come often. While a hook runs, only the newest one waits for it.
async fn run_newest(dir: &Path, mut notices: Receiver<Notice>, longest: Duration) {
    let rules = Rules::in_folder(dir.to_owned());
    let mut tasks = JoinSet::new();
    // Both by the number of the hook.
    let mut running: HashMap<u64, AbortHandle> = HashMap::new();
    let mut waiting: Vec<(u64, Notice)> = Vec::new();
    loop {
        tokio::select! {
            notice = notices.recv() => match notice {
                // One that says nothing takes the place of none.
                Ok(notice) if line_for(&notice, &rules).is_some() => {
                    let hooks = hooks_now(dir).into_iter();
                    for hook in hooks.filter(|hook| hook.on == notice.kind) {
                        match waiting.iter_mut().find(|(id, _)| *id == hook.id) {
                            Some((_, older)) => *older = notice.clone(),
                            None => waiting.push((hook.id, notice.clone())),
                        }
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
            Some(_) = tasks.join_next() => {}
        }
        running.retain(|_, task| !task.is_finished());
        // Who waited longest comes first.
        while running.len() < AT_ONCE_FOR_THE_SCREEN
            && let Some(at) = waiting.iter().position(|(id, _)| !running.contains_key(id))
        {
            let (id, notice) = waiting.remove(at);
            let hook = hooks_now(dir).into_iter().find(|hook| hook.id == id);
            if let (Some(hook), Some(line)) = (hook, line_for(&notice, &rules)) {
                running.insert(id, tasks.spawn(run_one(hook, line, longest)));
            }
        }
    }
}

async fn carry_out(hook: &Hook, line: &str, longest: Duration) -> io::Result<()> {
    let (program, arguments) = hook.command.split_first().ok_or(io::ErrorKind::NotFound)?;
    let mut command = Command::new(program);
    command
        .args(arguments)
        .env_clear()
        .envs(env::vars_os().filter(|(name, _)| is_passed(name)))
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
        const CREATE_SUSPENDED: u32 = 0x4;
        // `Family` lets it run, once nothing that it starts can get away.
        command.creation_flags(NO_WINDOW | CREATE_SUSPENDED);
    }
    let mut child = command.spawn()?;
    // Dropped before the child, however this ends.
    let _family = Family::of(&child)?;
    let work = async {
        if let Some(mut input) = child.stdin.take() {
            // It does not have to read it.
            let _ = input.write_all(line.as_bytes()).await;
        }
        child.wait().await
    };
    let Ok(ended) = timeout(longest, work).await else {
        return Err(io::Error::other(format!(
            "ended, because it took more than {} seconds",
            longest.as_secs()
        )));
    };
    match ended? {
        status if status.success() => Ok(()),
        status => Err(io::Error::other(format!("it failed with {status}"))),
    }
}

/// What a program needs to run. The rest may hold keys and passwords, which are not
/// for hooks.
#[cfg(not(any(windows, target_os = "linux")))]
const PASSED: &[&str] = &["PATH", "HOME", "LANG", "TMPDIR"];
/// The last four say where the desktop is, for example for `notify-send`. They hold
/// no password.
#[cfg(target_os = "linux")]
const PASSED: &[&str] = &[
    "PATH",
    "HOME",
    "LANG",
    "TMPDIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
];
#[cfg(windows)]
const PASSED: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "TEMP",
    "TMP",
];

pub(crate) fn is_passed(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    if cfg!(windows) {
        PASSED.iter().any(|known| known.eq_ignore_ascii_case(name))
    } else {
        PASSED.contains(&name) || name.starts_with("LC_")
    }
}

/// A program and everything it started, unless that left its group. Dropping this ends
/// them all, also when the program itself has ended already.
#[cfg(unix)]
struct Family(libc::pid_t);

#[cfg(unix)]
impl Family {
    fn of(child: &Child) -> io::Result<Self> {
        child
            .id()
            .and_then(|id| id.try_into().ok())
            // These would mean other processes.
            .filter(|id| *id > 1)
            .map(Self)
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

#[cfg(unix)]
impl Drop for Family {
    fn drop(&mut self) {
        // The number stays taken while anyone is in the group. An empty one is an
        // error that means nothing.
        // SAFETY: this only sends a signal.
        unsafe { libc::killpg(self.0, libc::SIGKILL) };
    }
}

/// The same with a job, which Windows also ends when `ohand` is killed.
#[cfg(windows)]
struct Family(#[allow(dead_code)] std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl Family {
    /// The program was started without running. What it starts belongs to the job too.
    fn of(child: &Child) -> io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        let program = child.raw_handle().ok_or(io::ErrorKind::NotFound)?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: nobody else has the new handle, and it is checked before it is used.
        let job = unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(job)
        };
        // SAFETY: both handles are open, and the size is that of `limits`.
        let is_done = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ) != 0
                && AssignProcessToJobObject(job.as_raw_handle(), program) != 0
        };
        if !is_done {
            return Err(io::Error::last_os_error());
        }
        resume(child.id().ok_or(io::ErrorKind::NotFound)?)?;
        Ok(Self(job))
    }
}

/// Lets a program run that was started without that. The standard library does not
/// hand out its thread, so this looks for it.
#[cfg(windows)]
fn resume(program: u32) -> io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
        },
    };
    // SAFETY: nobody else has the new handle, and it is checked before it is used.
    let threads = unsafe {
        let threads = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if threads == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(threads)
    };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..THREADENTRY32::default()
    };
    let mut is_running = false;
    // SAFETY: the handle is open, and `entry` says how large it is.
    let mut is_there = unsafe { Thread32First(threads.as_raw_handle(), &mut entry) } != 0;
    while is_there {
        if entry.th32OwnerProcessID == program {
            // SAFETY: nobody else has the new handle, and it is checked before it is used.
            let thread = unsafe {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                OwnedHandle::from_raw_handle(thread)
            };
            // SAFETY: the handle is open.
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            is_running = true;
        }
        // SAFETY: as above.
        is_there = unsafe { Thread32Next(threads.as_raw_handle(), &mut entry) } != 0;
    }
    if is_running {
        Ok(())
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Instant;

    use tokio::time::sleep;
    use tokio_util::task::AbortOnDropHandle;

    use super::*;
    use crate::notices::{AfterInput, Side, Sight};
    use crate::{
        cli::switcher::Watched,
        control::{Control, Limits},
        fake::Fake,
        serve::state::temporary,
    };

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
            // What it got, in a file of its own, and then it takes long.
            "keep" => {
                let text = io::read_to_string(io::stdin()).unwrap();
                let id = std::process::id();
                fs::write(file.join(id.to_string()), text).unwrap();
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
            // It ends at once, and leaves something behind.
            #[expect(clippy::zombie_processes, reason = "nobody waits for it on purpose")]
            "leave" => {
                let command = hook("tick", &file);
                std::process::Command::new(&command[0])
                    .args(&command[1..])
                    .spawn()
                    .unwrap();
                wait_while!(sync: !fs::read(&file).is_ok_and(|ticks| !ticks.is_empty()));
            }
            "names" => {
                let names: Vec<_> = env::vars_os()
                    .map(|(name, _)| name.into_string().unwrap())
                    .collect();
                fs::write(file, names.join("\n") + "\n").unwrap();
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

    /// Where the setup hears it.
    pub(crate) async fn hooks_fail_twice() {
        let store = temporary();
        let dir = store.dir().to_owned();
        fs::write(dir.join(FILE), "broken").unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let running = tokio::spawn(run(dir, feed.listen_for_hooks()));
        feed.tell(Kind::Lost);
        feed.tell(Kind::Lost);
        // It ends after the last event.
        drop(feed);
        let _ = timeout(Duration::from_secs(20), running).await;
    }

    #[tokio::test]
    async fn a_hook_gets_the_event_and_only_its_own_kind() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let (lost, taken) = (dir.join("lost"), dir.join("taken"));
        add(&dir, Kind::Lost, hook("copy", &lost)).unwrap();
        add(&dir, Kind::Taken, hook("copy", &taken)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let _running =
            AbortOnDropHandle::new(tokio::spawn(run(dir.clone(), feed.listen_for_hooks())));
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

    /// It leaves this computer's control, and an agent may not know of that app.
    #[tokio::test]
    async fn a_hook_does_not_get_the_name_of_an_app_that_somebody_logged_in_to() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let file = dir.join("changed");
        add(&dir, Kind::AppChanged, hook("copy", &file)).unwrap();
        screens::close(&dir, "com.example.Shop", None).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let _running =
            AbortOnDropHandle::new(tokio::spawn(run(dir.clone(), feed.listen_for_hooks())));
        feed.tell_seen(
            Kind::AppChanged,
            Sight {
                from: Side::Home,
                to: Side::App("com.example.Shop".into()),
                after_input: AfterInput::Known(false),
            },
        );
        let text = until(|| fs::read_to_string(&file).ok().filter(|t| t.ends_with('\n'))).await;
        assert!(text.contains(r#""app":"hidden""#), "{text}");
        assert!(!text.to_ascii_lowercase().contains("shop"), "{text}");
    }

    #[tokio::test]
    async fn a_hook_that_waited_for_its_turn_goes_by_the_rules_of_now() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let [counted, protected, closed, after] =
            ["counted", "protected", "closed", "after"].map(|name| dir.join(name));
        fs::create_dir(&counted).unwrap();
        for _ in 0..AT_ONCE_FOR_THE_SCREEN {
            add(&dir, Kind::Locked, hook("count", &counted)).unwrap();
        }
        add(&dir, Kind::AppChanged, hook("copy", &protected)).unwrap();
        add(&dir, Kind::ScreenChanged, hook("copy", &closed)).unwrap();
        add(&dir, Kind::ScreenState, hook("copy", &after)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let longest = Duration::from_secs(5);
        let running = run_for(dir.clone(), feed.listen_for_hooks(), longest);
        let _running = AbortOnDropHandle::new(tokio::spawn(running));
        feed.tell(Kind::Locked);
        let shop = || Side::App("com.example.Shop".into());
        let bank = || Side::App("com.example.Bank".into());
        let seen = |from, to| Sight {
            from,
            to,
            after_input: AfterInput::Known(false),
        };
        feed.tell_seen(Kind::AppChanged, seen(Side::Home, shop()));
        // This one says nothing any more.
        feed.tell_seen(Kind::ScreenChanged, seen(bank(), bank()));
        feed.tell(Kind::ScreenState);
        let count = || fs::read_dir(&counted).unwrap().count();
        until(|| (count() == AT_ONCE_FOR_THE_SCREEN).then_some(())).await;
        assert!(!protected.exists());
        store
            .update(|s| s.protect("com.example.Shop".into()))
            .unwrap();
        screens::close(&dir, "com.example.Bank", None).unwrap();
        let read = |file: &Path| fs::read_to_string(file).ok().filter(|t| t.ends_with('\n'));
        let text = until(|| read(&protected)).await;
        assert!(text.contains(r#""app":"hidden""#), "{text}");
        assert!(!text.to_ascii_lowercase().contains("shop"), "{text}");
        until(|| read(&after)).await;
        assert!(!closed.exists());
    }

    #[tokio::test]
    async fn hooks_and_listeners_hear_the_same_events() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let kinds = [Kind::ScreenState, Kind::Taken];
        let files = kinds.map(|kind| dir.join(kind.name()));
        for (kind, file) in kinds.iter().zip(&files) {
            add(&dir, *kind, hook("copy", file)).unwrap();
        }
        let screen = Memory::new(Some(dir.clone()));
        let (feed, telling) = open_feed(
            &dir,
            screen.clone(),
            Logins::default(),
            CancellationToken::new(),
        );
        let mut heard = [feed.listen(), feed.listen()];
        // Its first look has to be before the change.
        sleep(Duration::from_millis(50)).await;
        let phone = Watched::new(Fake::default(), screen.watch.clone());
        let control = Control::start(phone, Limits::default());
        control.front().await.unwrap();
        for (kind, file) in kinds.iter().zip(&files) {
            if *kind == Kind::Taken {
                store.update(|s| s.take()).unwrap();
            }
            let text = until(|| fs::read_to_string(file).ok().filter(|t| t.ends_with('\n'))).await;
            let event: serde_json::Value = serde_json::from_str(&text).unwrap();
            for heard in &mut heard {
                assert_eq!(serde_json::json!(heard.recv().await.unwrap()), event);
            }
        }
        drop(telling);
        until(|| (feed.listeners() == heard.len()).then_some(())).await;
    }

    #[test]
    fn what_often_happens_has_places_of_its_own() {
        let feed = Feed::new(temporary().dir(), CancellationToken::new());
        let [mut rare, mut often] = feed.listen_for_hooks();
        for kind in [Kind::Taken, Kind::Returned, Kind::Lost, Kind::Reused] {
            feed.tell(kind);
            assert_eq!(rare.try_recv().unwrap().kind, kind);
        }
        for kind in [
            Kind::AppChanged,
            Kind::ScreenChanged,
            Kind::OrientationChanged,
            Kind::ScreenState,
        ] {
            feed.tell(kind);
            assert_eq!(often.try_recv().unwrap().kind, kind);
        }
        assert!(rare.is_empty() && often.is_empty());
    }

    #[tokio::test]
    async fn a_slow_hook_for_the_screen_holds_up_no_other_and_gets_only_the_newest() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let [slow, taken] = ["slow", "taken"].map(|name| dir.join(name));
        fs::create_dir(&slow).unwrap();
        // Without rules that can be read, no app has a name.
        store
            .update(|s| s.protect("com.example.Bank".into()))
            .unwrap();
        add(&dir, Kind::AppChanged, hook("keep", &slow)).unwrap();
        add(&dir, Kind::Taken, hook("copy", &taken)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let longest = Duration::from_secs(3);
        let running = run_for(dir.clone(), feed.listen_for_hooks(), longest);
        let _running = AbortOnDropHandle::new(tokio::spawn(running));
        let app = |number: usize| Side::App(format!("com.example.app{number}"));
        let opens = |number| {
            let seen = Sight {
                from: app(number),
                to: app(number + 1),
                after_input: AfterInput::Known(true),
            };
            feed.tell_seen(Kind::AppChanged, seen);
        };
        let got = || {
            let files = fs::read_dir(&slow).unwrap();
            let texts = files.map(|file| fs::read_to_string(file.unwrap().path()).unwrap());
            texts.filter(|t| t.ends_with('\n')).collect::<Vec<_>>()
        };
        opens(0);
        until(|| (got().len() == 1).then_some(())).await;
        // More than a listener can miss.
        feed.tell(Kind::Taken);
        for number in 1..200 {
            opens(number);
            if number % 20 == 0 {
                tokio::task::yield_now().await;
            }
        }
        until(|| taken.exists().then_some(())).await;
        assert_eq!(got().len(), 1);
        until(|| (got().len() == 2).then_some(())).await;
        assert!(got().iter().any(|text| text.contains("com.example.app200")));
        sleep(longest + Duration::from_millis(500)).await;
        assert_eq!(got().len(), 2);
    }

    #[tokio::test]
    async fn slow_hooks_wait_for_each_other_and_not_the_sender() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let counted = dir.join("counted");
        fs::create_dir(&counted).unwrap();
        add(&dir, Kind::Lost, hook("count", &counted)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let _running =
            AbortOnDropHandle::new(tokio::spawn(run(dir.clone(), feed.listen_for_hooks())));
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
        let running = run_for(dir.clone(), feed.listen_for_hooks(), longest);
        let _running = AbortOnDropHandle::new(tokio::spawn(running));
        feed.tell(Kind::Lost);
        until_started_and_ended(&ticks).await;
    }

    #[tokio::test]
    async fn a_hook_leaves_nothing_behind_when_it_ends() {
        let store = temporary();
        let dir = store.dir().to_owned();
        let ticks = dir.join("ticks");
        add(&dir, Kind::Lost, hook("leave", &ticks)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        // Longer than this test, so that only its own end can count.
        let running = run_for(
            dir.clone(),
            feed.listen_for_hooks(),
            Duration::from_secs(600),
        );
        let _running = AbortOnDropHandle::new(tokio::spawn(running));
        feed.tell(Kind::Lost);
        until_started_and_ended(&ticks).await;
    }

    #[tokio::test]
    async fn a_hook_gets_no_other_variables() {
        for name in [
            "OHAND_PROXY",
            "OHAND_STATE_DIR",
            "SOME_API_KEY",
            "LCX",
            "Path_",
        ] {
            assert!(!is_passed(OsStr::new(name)), "{name}");
        }
        let store = temporary();
        let dir = store.dir().to_owned();
        let file = dir.join("names");
        add(&dir, Kind::Lost, hook("names", &file)).unwrap();
        let feed = Feed::new(&dir, CancellationToken::new());
        let _running =
            AbortOnDropHandle::new(tokio::spawn(run(dir.clone(), feed.listen_for_hooks())));
        feed.tell(Kind::Lost);
        let names = || {
            fs::read_to_string(&file)
                .ok()
                .filter(|all| all.ends_with('\n'))
        };
        let names = until(names).await;
        assert!(names.lines().any(|name| name.eq_ignore_ascii_case("path")));
        let desktop = is_passed(OsStr::new("DBUS_SESSION_BUS_ADDRESS"));
        assert_eq!(desktop, cfg!(target_os = "linux"));
        // macOS adds this one by itself.
        let mut others = names
            .lines()
            .filter(|name| *name != "__CF_USER_TEXT_ENCODING");
        assert_eq!(others.find(|name| !is_passed(OsStr::new(name))), None);
    }

    /// It would go on forever if nobody ended it.
    async fn until_started_and_ended(ticks: &Path) {
        let size = || fs::read(ticks).map_or(0, |ticks| ticks.len());
        until(|| (size() > 0).then_some(())).await;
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
