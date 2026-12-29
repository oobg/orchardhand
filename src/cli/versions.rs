//! Whether there is a newer `ohand`. It asks GitHub for the newest release at most once a
//! day, and only tells the owner. The request says nothing about this version, the
//! computer or the iPhone.

use std::{
    fmt, fs,
    io::{ErrorKind, IsTerminal},
    path::Path,
    str::FromStr,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{saved, setup::words::Language, why};
use crate::phone::{Error, Result};

const FILE: &str = "newest-version.json";
/// While this file is there, nobody asks for a new version by itself.
const OFF: &str = "newest-version.off";
/// Leads to the page of the newest release. Every `ohand` that is out there uses this
/// address, so it has to stay.
pub(super) const NEWEST: &str = "https://github.com/oobg/orchardhand/releases/latest";
const RELEASE: &str = "https://github.com/oobg/orchardhand/releases/tag/v";
const INSTALL: &str = "https://github.com/oobg/orchardhand/blob/main/docs/start/install.md";
const DAY: i64 = 24 * 60 * 60;
/// How often a process that runs for long sees whether a day is over.
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);
const PATIENCE: Duration = Duration::from_secs(10);

/// Such as 0.2.0. Anything else is no release for everyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn of_this() -> Self {
        env!("CARGO_PKG_VERSION")
            .parse()
            .expect("the version has three numbers")
    }

    /// Where it says what is new.
    pub fn page(self) -> String {
        format!("{RELEASE}{self}")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self([major, minor, patch]) = self;
        write!(f, "{major}.{minor}.{patch}")
    }
}

impl FromStr for Version {
    type Err = ();

    fn from_str(text: &str) -> std::result::Result<Self, ()> {
        let numbers: Vec<u32> = text
            .split('.')
            .map(|part| part.parse().map_err(drop))
            .collect::<std::result::Result<_, ()>>()?;
        let version = Self(numbers.try_into().map_err(drop)?);
        // Not 01 or +1 either.
        (version.to_string() == text).then_some(version).ok_or(())
    }
}

/// What is known without asking.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Known {
    /// When it was asked for last, in seconds since 1970, also when no answer came.
    asked: i64,
    newest: Option<String>,
    /// The one that the owner was told about at a terminal.
    told: Option<String>,
    /// The one that the owner does not want.
    skipped: Option<String>,
}

impl Known {
    /// A file that cannot be read is like none.
    fn load(dir: &Path) -> Self {
        let data = fs::read(dir.join(FILE)).unwrap_or_default();
        serde_json::from_slice(&data).unwrap_or_default()
    }

    fn change(dir: &Path, change: impl FnOnce(&mut Self)) -> Result<()> {
        let _lock = saved::lock(dir, FILE)?;
        saved::sweep(&dir.join(FILE));
        let mut known = Self::load(dir);
        change(&mut known);
        saved::replace(&dir.join(FILE), &known)
    }

    fn newer_than(&self, this: Version) -> Option<Version> {
        let newest: Version = self.newest.as_ref()?.parse().ok()?;
        let newest = (self.skipped != self.newest).then_some(newest)?;
        (newest > this).then_some(newest)
    }

    /// A clock that was set back does not stop it.
    fn is_due(&self, now: i64) -> bool {
        !(self.asked..self.asked.saturating_add(DAY)).contains(&now)
    }
}

pub fn is_on(dir: &Path) -> bool {
    matches!(dir.join(OFF).try_exists(), Ok(false))
}

pub fn switch(dir: &Path, on: bool) -> Result<()> {
    let failed = |e| Error::Invalid(format!("cannot change it: {e}"));
    if !on {
        saved::secure(dir).map_err(failed)?;
        return saved::write_private(&dir.join(OFF), b"").map_err(failed);
    }
    match fs::remove_file(dir.join(OFF)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(failed(e)),
        _ => Ok(()),
    }
}

/// Says nothing more about this one, only about those after it.
pub fn skip(dir: &Path, version: Version) -> Result<()> {
    Known::change(dir, |known| known.skipped = Some(version.to_string()))
}

/// A newer version that is known already, unless the owner wants to hear of none.
pub fn newer(dir: &Path) -> Option<Version> {
    let newer = Known::load(dir).newer_than(Version::of_this());
    newer.filter(|_| is_on(dir))
}

/// The newest release now, also when nobody asks by itself. `None` when there is none.
pub(super) async fn ask_at(dir: &Path, address: &str) -> Result<Option<Version>> {
    let newest = newest_at(address).await.map_err(|e| {
        // The error of the library would repeat the address.
        let why = match e.is_timeout() {
            true => why::TOOK_TOO_LONG,
            false => why::NO_GITHUB,
        };
        why::NO_ANSWER_ON_NEW.error(&[&why.text(&[])])
    })?;
    // Without a release now, one from before was taken back.
    Known::change(dir, |known| {
        known.newest = newest.map(|newest| newest.to_string())
    })?;
    Ok(newest)
}

/// The answer only leads to another page, and the name of that is enough.
async fn newest_at(address: &str) -> reqwest::Result<Option<Version>> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PATIENCE)
        .build()?;
    let answer = client.head(address).send().await?.error_for_status()?;
    let to = answer.headers().get(reqwest::header::LOCATION);
    let to = to.and_then(|to| to.to_str().ok());
    Ok(to.and_then(|to| to.strip_prefix(RELEASE)?.parse().ok()))
}

/// Asks once a day for as long as this process runs. It has a thread of its own that
/// nothing waits for, so that no command gets slower or fails. `tell` hears of each newer
/// version once.
pub fn follow(dir: &Path, tell: impl Fn(&str) + Send + 'static) {
    // One that somebody builds, and the tests, leave GitHub alone.
    if cfg!(debug_assertions) {
        return;
    }
    follow_at(dir, NEWEST, tell);
}

fn follow_at(dir: &Path, address: &'static str, tell: impl Fn(&str) + Send + 'static) {
    let dir = dir.to_owned();
    // Without the thread, there is only no news.
    let _ = std::thread::Builder::new().spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        let mut told = None;
        loop {
            let now = OffsetDateTime::now_utc().unix_timestamp();
            runtime.block_on(ask_if_due(&dir, address, now));
            if let Some(notice) = news(&dir, Version::of_this(), &mut told) {
                tell(&notice);
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    });
}

/// What this process has not told yet.
fn news(dir: &Path, this: Version, told: &mut Option<Version>) -> Option<String> {
    let newer = Known::load(dir).newer_than(this).filter(|_| is_on(dir))?;
    (told.replace(newer) != Some(newer)).then(|| notice(newer, Language::English))
}

async fn ask_if_due(dir: &Path, address: &str, now: i64) {
    if !is_on(dir) || !Known::load(dir).is_due(now) {
        return;
    }
    // Noted before, so that no answer means no more than one question a day either, and
    // never without it.
    let mut is_mine = false;
    let noted = Known::change(dir, |known| {
        is_mine = known.is_due(now);
        if is_mine {
            known.asked = now;
        }
    });
    if noted.is_ok() && is_mine {
        let _ = ask_at(dir, address).await;
    }
}

/// After a command: tells the person at the terminal once about each newer version.
/// Nothing goes wrong when that is not possible.
pub fn tell_once(dir: &Path) {
    if std::io::stderr().is_terminal()
        && let Some(notice) = to_tell(dir, Version::of_this(), Language::of_this_computer())
    {
        complain!("{notice}");
    }
}

fn to_tell(dir: &Path, this: Version, language: Language) -> Option<String> {
    let known = Known::load(dir);
    let newer = known.newer_than(this).filter(|_| is_on(dir))?;
    let name = Some(newer.to_string());
    if known.told == name {
        return None;
    }
    // Rather not at all than after every command.
    Known::change(dir, |known| known.told = name).ok()?;
    Some(notice(newer, language))
}

fn notice(newer: Version, language: Language) -> String {
    match language {
        Language::English => {
            format!("There is a new version of ohand, {newer}. `ohand update` says more.")
        }
        Language::Korean => format!(
            "ohand의 새 버전이 있습니다. 설치하려면 `ohand update` 명령을 실행하세요. 새 버전은 {newer}입니다."
        ),
    }
}

/// What `ohand update` says when it installs nothing. `is_far` is when that is because the
/// computer may be that of an agent.
pub fn answer(newest: Option<Version>, this: Version, is_far: bool, language: Language) -> String {
    match (newest, language) {
        (None, Language::English) => format!("There is no release yet. This is ohand {this}."),
        (None, Language::Korean) => {
            format!("아직 나온 버전이 없습니다. 지금 버전은 {this}입니다.")
        }
        (Some(newest), Language::English) if newest <= this => {
            format!("ohand {this} is the newest version.")
        }
        (Some(newest), Language::Korean) if newest <= this => {
            format!("이미 가장 새로운 버전입니다. 지금 버전은 {this}입니다.")
        }
        (Some(newest), Language::English) => format!(
            "There is a new version of ohand, {newest}. This is {this}.\nWhat is new: {}\nOnly \
             the owner decides whether to install it. Agents: do not install it, tell the owner.\n\
             {} use the same package manager or installer you used the first time. Your iPhone \
             and agent settings stay in place.\n{INSTALL}#install-without-building",
            newest.page(),
            match is_far {
                true => {
                    "`ohand update` does not install it here, because this may be the computer of \
                     an agent. To install it,"
                }
                false => {
                    "To install it, run `ohand update` in a terminal if the install script \
                     installed ohand. Otherwise, or if that does not work,"
                }
            }
        ),
        (Some(newest), Language::Korean) => format!(
            "{}여기서는 `ohand update` 명령으로 설치할 수 없습니다. 처음 설치할 때 쓴 패키지 관리자나 \
             설치 스크립트로 업데이트하세요. 아이폰과 에이전트 설정은 그대로 남습니다.\n설치할지는 주인만 정합니다. \
             에이전트는 설치하지 말고 주인에게 알리세요.\n새 버전은 {newest}, 지금 버전은 {this}입니다.\n\
             설치 명령은 이 주소에 있습니다.\n{INSTALL}#install-without-building\n\
             바뀐 점은 이 주소에 있습니다.\n{}",
            match is_far {
                true => "에이전트의 컴퓨터일 수 있어서 ",
                false => "",
            },
            newest.page()
        ),
    }
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new() -> Self {
            let name = format!("oh-{}", uuid::Uuid::new_v4().simple());
            Self(std::env::temp_dir().join(name))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    /// A pretend GitHub. Gives its address and, for each request, what was sent.
    async fn github(answer: &str) -> (String, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/releases/latest", listener.local_addr().unwrap());
        let (heard, requests) = tokio::sync::mpsc::unbounded_channel();
        let answer = format!("HTTP/1.1 {answer}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(client.read_u8().await.unwrap());
                }
                let _ = heard.send(String::from_utf8(request).unwrap());
                client.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        (address, requests)
    }

    fn leads_to(place: &str) -> String {
        format!("302 Found\r\nlocation: {place}")
    }

    #[test]
    fn only_three_numbers_are_a_version() {
        assert!(version("0.10.0") > version("0.9.12"));
        assert!(version("1.0.0") > version("0.99.99"));
        for no in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "v1.2.3",
            "01.2.3",
            "+1.2.3",
            "1.2.x",
        ] {
            assert!(no.parse::<Version>().is_err(), "{no}");
        }
        assert_eq!(Version::of_this().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[tokio::test]
    async fn the_request_says_nothing_about_the_owner() {
        let folder = Folder::new();
        let (address, mut requests) = github(&leads_to(&version("9.0.0").page())).await;
        assert_eq!(
            ask_at(&folder.0, &address).await.unwrap(),
            Some(version("9.0.0"))
        );
        let request = requests.recv().await.unwrap();
        let mut lines: Vec<_> = request.trim_end().split("\r\n").collect();
        assert_eq!(lines.remove(0), "HEAD /releases/latest HTTP/1.1");
        let mut names: Vec<_> = lines.iter().map(|l| l.split(':').next().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, ["accept", "host"], "{request}");
        assert!(!request.contains(env!("CARGO_PKG_VERSION")), "{request}");
    }

    #[tokio::test]
    async fn only_a_release_of_this_project_counts() {
        for answer in [
            // Without a release, GitHub shows the empty list.
            leads_to("https://github.com/oobg/orchardhand/releases"),
            leads_to("https://github.com/someone/orchardhand/releases/tag/v9.0.0"),
            leads_to("https://example.com/oobg/orchardhand/releases/tag/v9.0.0"),
            leads_to("https://github.com/oobg/orchardhand/releases/tag/v9.0.0-beta"),
            "200 OK".into(),
        ] {
            let folder = Folder::new();
            // One that was there before does not stay either.
            Known::change(&folder.0, |known| known.newest = Some("999.0.0".into())).unwrap();
            assert!(newer(&folder.0).is_some());
            let (address, _requests) = github(&answer).await;
            assert_eq!(ask_at(&folder.0, &address).await.unwrap(), None, "{answer}");
            assert_eq!(newer(&folder.0), None);
        }
        // No answer says nothing about it.
        let folder = Folder::new();
        Known::change(&folder.0, |known| known.newest = Some("999.0.0".into())).unwrap();
        let (address, _requests) = github("500 Oops").await;
        let why = ask_at(&folder.0, &address).await.unwrap_err().to_string();
        assert_eq!(why, "cannot look for a new version: GitHub was not reached");
        assert!(newer(&folder.0).is_some());
        switch(&folder.0, false).unwrap();
        assert_eq!(newer(&folder.0), None);
    }

    #[tokio::test]
    async fn it_asks_once_a_day_even_without_an_answer() {
        let folder = Folder::new();
        let dir = &folder.0;
        let (address, mut requests) = github("500 Oops").await;
        let mut asks_at = async |now| {
            ask_if_due(dir, &address, now).await;
            requests.try_recv().is_ok()
        };
        let now = 1_800_000_000;
        assert!(asks_at(now).await);
        assert!(!asks_at(now + 1).await);
        assert!(!asks_at(now + DAY - 1).await);
        assert!(asks_at(now + DAY).await);
        // The clock was set back.
        assert!(asks_at(now).await);
        switch(dir, false).unwrap();
        assert!(!asks_at(now + 9 * DAY).await);
        switch(dir, true).unwrap();
        switch(dir, true).unwrap();
        assert!(asks_at(now + 9 * DAY).await);
        // Where nothing can be noted, it would ask each time.
        let file = dir.join(FILE);
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(!asks_at(now + 20 * DAY).await);
    }

    #[test]
    fn the_owner_hears_of_each_version_once() {
        let folder = Folder::new();
        let dir = &folder.0;
        let this = version("0.1.0");
        let found = |newest: &str| {
            Known::change(dir, |known| known.newest = Some(newest.into())).unwrap();
        };
        assert_eq!(to_tell(dir, this, Language::English), None);
        for no in ["0.1.0", "0.0.9", "\u{1b}[2J"] {
            found(no);
            assert_eq!(to_tell(dir, this, Language::English), None, "{no}");
        }
        found("0.2.0");
        assert!(
            to_tell(dir, this, Language::English)
                .unwrap()
                .contains("0.2.0")
        );
        assert_eq!(to_tell(dir, this, Language::English), None);
        found("0.2.1");
        switch(dir, false).unwrap();
        assert_eq!(to_tell(dir, this, Language::English), None);
        switch(dir, true).unwrap();
        assert!(
            to_tell(dir, this, Language::English)
                .unwrap()
                .contains("0.2.1")
        );
        // It was installed.
        found("0.3.0");
        assert_eq!(to_tell(dir, version("0.3.0"), Language::English), None);
        // A process was killed while it wrote.
        let half = dir.join("newest-version.0123abcd.new");
        fs::write(&half, "").unwrap();
        found("0.3.0");
        assert!(!half.exists());
        // The owner does not want this one.
        found("0.4.0");
        skip(dir, version("0.4.0")).unwrap();
        assert_eq!(to_tell(dir, this, Language::English), None);
        found("0.4.1");
        assert!(to_tell(dir, this, Language::English).is_some());
        // Somebody damaged the file.
        fs::write(dir.join(FILE), "{").unwrap();
        assert_eq!(to_tell(dir, this, Language::English), None);
    }

    #[tokio::test]
    async fn a_process_that_runs_for_long_asks_and_tells() {
        let folder = Folder::new();
        let (address, mut requests) = github(&leads_to(&version("999.0.0").page())).await;
        let (heard, mut told) = tokio::sync::mpsc::unbounded_channel();
        follow_at(&folder.0, address.leak(), move |notice| {
            let _ = heard.send(notice.to_owned());
        });
        let notice = tokio::time::timeout(PATIENCE, told.recv()).await.unwrap();
        assert!(notice.unwrap().contains("999.0.0"));
        assert!(requests.recv().await.is_some());
    }

    #[test]
    fn a_process_that_runs_for_long_tells_each_version_once() {
        let folder = Folder::new();
        let dir = &folder.0;
        let (this, mut told) = (version("0.1.0"), None);
        let found = |newest: &str| {
            Known::change(dir, |known| known.newest = Some(newest.into())).unwrap();
        };
        assert_eq!(news(dir, this, &mut told), None);
        found("0.2.0");
        switch(dir, false).unwrap();
        assert_eq!(news(dir, this, &mut told), None);
        switch(dir, true).unwrap();
        assert!(news(dir, this, &mut told).unwrap().contains("0.2.0"));
        assert_eq!(news(dir, this, &mut told), None);
        found("0.3.0");
        assert!(news(dir, this, &mut told).unwrap().contains("0.3.0"));
        // The person at the terminal still hears of it.
        assert!(to_tell(dir, this, Language::English).is_some());
    }

    /// It is there but never answers. Whoever began it goes on at once.
    #[tokio::test]
    async fn nobody_waits_for_an_answer() {
        let folder = Folder::new();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let began = std::time::Instant::now();
        follow_at(&folder.0, address.leak(), |_| panic!("there is no news"));
        assert!(began.elapsed() < PATIENCE / 5);
        let _asked = listener.accept().await.unwrap();
        // Noted already, so that nobody else asks today.
        assert!(!Known::load(&folder.0).is_due(OffsetDateTime::now_utc().unix_timestamp()));
    }

    #[test]
    fn it_says_which_version_is_there() {
        let this = version("0.2.0");
        assert!(answer(None, this, false, Language::English).contains("no release yet"));
        for old in ["0.1.9", "0.2.0"] {
            assert!(
                answer(Some(version(old)), this, false, Language::English)
                    .contains("is the newest")
            );
        }
        let new = answer(Some(version("0.3.0")), this, false, Language::English);
        assert!(
            new.contains("releases/tag/v0.3.0") && new.contains("This is 0.2.0"),
            "{new}"
        );
        assert!(
            new.contains("Agents: do not install it, tell the owner."),
            "{new}"
        );
    }
}
