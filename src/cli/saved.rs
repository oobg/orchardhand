//! The iPhone that `ohand use` saved, and the folder it is saved in.

use std::{
    fs, io,
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::setup::words::Language;
use crate::{
    phone::{Error, Result},
    proxy::LocalProxy,
};

/// How long to wait for another process that changes a file. That takes a moment,
/// unless it was suspended.
const LOCK: Duration = Duration::from_secs(3);

/// How to reach one iPhone.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Address {
    pub host: IpAddr,
    pub port: u16,
    pub pairing_file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<LocalProxy>,
}

/// For people, in whole minutes, hours or days.
pub fn ago(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    let (count, unit) = match minutes {
        0 => return "less than a minute ago".into(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

/// The same in the owner's language.
pub fn ago_in(age: Duration, language: Language) -> String {
    let minutes = age.as_secs() / 60;
    match (language, minutes) {
        (Language::English, _) => ago(age),
        (Language::Korean, 0) => "방금".into(),
        (Language::Korean, 1..60) => format!("{minutes}분 전에"),
        (Language::Korean, 60..1440) => format!("{}시간 전에", minutes / 60),
        (Language::Korean, _) => format!("{}일 전에", minutes / 1440),
    }
}

/// The same folder as `ohand serve` uses, so that both follow the same rules.
pub fn folder() -> Result<PathBuf> {
    match std::env::var_os("OHAND_STATE_DIR") {
        Some(dir) => Ok(dir.into()),
        None => dirs::data_local_dir()
            .map(|dir| dir.join("orchardhand"))
            .ok_or_else(|| Error::Invalid("this computer has no user data folder".into())),
    }
}

/// Create `dir`, or take away everyone else's access to it. On Windows this is
/// slow, so each process does it once, and leaves out the default folder, which is
/// inside the user's own profile.
pub fn secure(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::{collections::BTreeSet, sync::Mutex};
        static DONE: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
        let is_default = std::env::var_os("OHAND_STATE_DIR").is_none()
            && folder().is_ok_and(|default| default == dir);
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if !(is_default && dir.is_dir()) && !done.contains(dir) {
            crate::serve::private::secure_dir(dir)?;
            done.insert(dir.to_owned());
        }
    }
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Fails when the folder belongs to someone else.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes a file that only the current user can read.
pub fn write_private(file: &Path, data: &[u8]) -> io::Result<()> {
    use io::Write;
    open_private(fs::OpenOptions::new().create(true).truncate(true), file)?.write_all(data)
}

/// The same, but never writes over a file, and leaves none that is only half there.
pub fn write_new(file: &Path, data: &[u8]) -> io::Result<()> {
    use io::Write;
    fill_new(file, |file| file.write_all(data))
}

fn fill_new(file: &Path, fill: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    let mut new = open_private(fs::OpenOptions::new().create_new(true), file)?;
    let done = fill(&mut new);
    // Windows removes no open file.
    drop(new);
    if done.is_err() {
        let _ = fs::remove_file(file);
    }
    done
}

fn open_private(options: &mut fs::OpenOptions, file: &Path) -> io::Result<fs::File> {
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    let file = options.open(file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The mode above does not count for a file that was there already.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Like [`write_private`], but a reader sees either the old file or the new one, also
/// after the computer lost its power. Two processes can do this at once.
pub fn replace(file: &Path, value: &impl Serialize) -> Result<()> {
    put(file, value, fs::File::sync_all)
}

/// The same without waiting for the disk, which takes some milliseconds. After a loss of
/// power the file may be damaged, so this is only for what is written often and can be
/// missing.
pub fn replace_record(file: &Path, value: &impl Serialize) -> Result<()> {
    put(file, value, |_| Ok(()))
}

fn put(
    file: &Path,
    value: &impl Serialize,
    settle: impl FnOnce(&fs::File) -> io::Result<()>,
) -> Result<()> {
    let save = || {
        file.parent().map(secure).transpose()?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let new = file.with_extension(format!("{}.new", &id[..8]));
        let data = serde_json::to_vec_pretty(value)?;
        let fill = |new: &mut fs::File| {
            io::Write::write_all(new, &data)?;
            settle(new)
        };
        let done = fill_new(&new, fill).and_then(|()| fs::rename(&new, file));
        if done.is_err() {
            let _ = fs::remove_file(new);
        }
        done
    };
    save().map_err(|e: io::Error| Error::Invalid(format!("cannot save: {e}")))
}

/// Opens this file to lock it. What is in it does not matter.
pub(super) fn open_lock(dir: &Path, file: &str) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(dir.join(file))
}

/// Keeps other processes from changing the file with this name, until it is dropped.
/// Whoever only reads it needs no lock, because of [`replace`].
pub fn lock(dir: &Path, name: &str) -> Result<fs::File> {
    let failed = |e: io::Error| Error::Invalid(format!("cannot lock {name}: {e}"));
    let open = || {
        secure(dir)?;
        open_lock(dir, &format!("{name}.lock"))
    };
    let file = open().map_err(failed)?;
    let until = Instant::now() + LOCK;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::Error(e)) => return Err(failed(e)),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(Error::Invalid(format!(
                    "nothing was changed, because another ohand has been changing {name} for more \
                     than {} seconds. It may be suspended with Ctrl-Z. Let it go on with fg, or \
                     end it, and try again",
                    LOCK.as_secs()
                )));
            }
        }
    }
}

/// Removes what processes that were killed during [`replace`] left behind. Only for
/// whoever holds the lock, because another process may be at it otherwise.
pub fn sweep(file: &Path) {
    let (Some(dir), Some(stem)) = (file.parent(), file.file_stem()) else {
        return;
    };
    let start = format!("{}.", stem.to_string_lossy());
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let id = name.to_str().and_then(|name| {
            let rest = name.strip_prefix(&start)?;
            rest.strip_suffix(".new")
        });
        // Named like `replace` does it, and nothing else.
        if id.is_some_and(|id| id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit())) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Is there while the app switcher may be open, because no service says so and the
/// next process cannot find out.
const SWITCHER: &str = "app-switcher";

/// Whether an earlier process may have left the app switcher open. When nobody can
/// tell, it may.
pub fn in_switcher(dir: &Path) -> bool {
    !matches!(fs::symlink_metadata(dir.join(SWITCHER)), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

pub fn opens_switcher(dir: &Path) -> io::Result<()> {
    write_private(&dir.join(SWITCHER), b"")
}

pub fn left_switcher(dir: &Path) {
    // If it stays, the next process only refuses until something is opened.
    let _ = fs::remove_file(dir.join(SWITCHER));
}

/// The pairing file is like a password.
pub fn check_private(file: &Path) -> Result<()> {
    let about = fs::metadata(file)
        .map_err(|e| Error::Invalid(format!("cannot open the pairing file: {e}")))?;
    if !about.is_file() {
        return Err(Error::Invalid("the pairing file is not a file".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if about.permissions().mode() & 0o077 != 0 {
            return Err(Error::Invalid(format!(
                "other users can open the pairing file. Run: chmod 600 {}",
                file.display()
            )));
        }
    }
    Ok(())
}

impl Address {
    /// Where [`Address::save`] writes.
    pub(super) fn file(dir: &Path) -> PathBuf {
        dir.join(FILE)
    }

    /// Whether this is the iPhone from `ohand use`, through whatever proxy.
    pub fn is_saved_in(&self, dir: &Path) -> bool {
        let saved = Self::load(dir).ok().flatten();
        saved.is_some_and(|saved| saved.host == self.host)
    }

    /// For the owner's input check, the port, pairing file and explicit proxy
    /// have to match too.
    pub(super) fn matches_saved_settings(&self, dir: &Path) -> bool {
        Self::load(dir).is_ok_and(|saved| saved == Some(self.settings()))
    }

    /// Tailscale hands out addresses from 100.64.0.0/10.
    pub fn new(host: IpAddr, port: u16, pairing_file: &Path) -> Result<Self> {
        let tailscale = match host {
            IpAddr::V4(ip) => u32::from(ip) >> 22 == u32::from_be_bytes([100, 64, 0, 0]) >> 22,
            IpAddr::V6(_) => false,
        };
        if !tailscale {
            return Err(Error::Invalid(
                "give the iPhone's Tailscale IPv4 address, which starts with 100".into(),
            ));
        }
        check_private(pairing_file)?;
        Ok(Self {
            host,
            port,
            pairing_file: std::path::absolute(pairing_file)
                .map_err(|e| Error::Invalid(format!("cannot find the pairing file: {e}")))?,
            proxy: None,
        })
    }

    /// Reaches the iPhone only through this proxy, if there is one.
    pub fn through(mut self, proxy: Option<LocalProxy>) -> Self {
        self.proxy = proxy;
        self
    }

    /// Resolve the route before comparing it with a running connection.
    /// A proxy from the environment belongs to this command, never to the file.
    pub fn for_connection(mut self) -> Result<Self> {
        self.proxy = crate::native::proxy_for(self.host, self.port, self.proxy)?;
        Ok(self)
    }

    fn settings(&self) -> Self {
        // The background process needs the current route. A later command
        // must make its own choice, including any change to NO_PROXY.
        let mut saved = self.clone();
        saved.proxy = saved.proxy.filter(|proxy| !proxy.is_automatic());
        saved
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        replace(&dir.join(FILE), &self.settings())
    }

    /// `None` when no iPhone was saved.
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let data = match fs::read(dir.join(FILE)) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::Invalid(format!("cannot read the saved iPhone: {e}"))),
        };
        let saved: Self = serde_json::from_slice(&data).map_err(|_| damaged())?;
        let address = Self::new(saved.host, saved.port, &saved.pairing_file)?;
        Ok(Some(address.through(saved.proxy)))
    }
}

const FILE: &str = "iphone.json";

/// The proxy that was saved for this iPhone. Without it, the iPhone would be
/// reached directly although the owner set up a proxy.
pub fn proxy_for(dir: &Path, host: IpAddr) -> Result<Option<LocalProxy>> {
    let data = match fs::read(dir.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Invalid(format!("cannot read the saved iPhone: {e}"))),
    };
    let saved: Address = serde_json::from_slice(&data).map_err(|_| damaged())?;
    match saved.host == host {
        true => Ok(saved.proxy),
        false => Ok(None),
    }
}

/// Whether nobody can tell what was saved, not even if there was a proxy.
pub fn is_damaged(dir: &Path) -> Result<bool> {
    match fs::read(dir.join(FILE)) {
        Ok(data) => Ok(serde_json::from_slice::<Address>(&data).is_err()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::Invalid(format!("cannot read the saved iPhone: {e}"))),
    }
}

fn damaged() -> Error {
    Error::Invalid("the saved iPhone is damaged; run `ohand use` with --direct or --proxy".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_switcher_counts_as_open_when_nobody_can_tell() {
        let dir = std::env::temp_dir().join(format!("ohand-saved-{}", uuid::Uuid::new_v4()));
        secure(&dir).unwrap();
        assert!(!in_switcher(&dir));
        opens_switcher(&dir).unwrap();
        assert!(in_switcher(&dir));
        // A file in place of the folder, so asking fails.
        #[cfg(unix)]
        assert!(in_switcher(&dir.join(SWITCHER)));
        left_switcher(&dir);
        assert!(!in_switcher(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_half_written_stays() {
        use io::Write;
        let file = std::env::temp_dir().join(format!("ohand-half-{}", uuid::Uuid::new_v4()));
        let full = |file: &mut fs::File| {
            file.write_all(b"half")?;
            Err(io::ErrorKind::StorageFull.into())
        };
        assert!(fill_new(&file, full).is_err());
        assert!(!file.exists());
        // A file from before is not touched.
        write_new(&file, b"whole").unwrap();
        assert!(fill_new(&file, full).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"whole");
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn what_was_saved_comes_back_and_stays_private() {
        let dir = std::env::temp_dir().join(format!("ohand-saved-{}", uuid::Uuid::new_v4()));
        assert!(Address::load(&dir).unwrap().is_none());
        secure(&dir).unwrap();
        let pairing = dir.join("pairing.plist");
        write_new(&pairing, b"secret").unwrap();
        assert!(write_new(&pairing, b"other").is_err());
        assert_eq!(fs::read(&pairing).unwrap(), b"secret");
        // The first address of the range, not anyone's.
        let host = "100.64.0.0".parse().unwrap();
        let address = Address::new(host, 1, &pairing).unwrap();
        address.save(&dir).unwrap();
        assert!(Address::load(&dir).unwrap() == Some(address.clone()));
        let automatic = serde_json::from_str(r#"{"automatic":"http://127.0.0.1:1055"}"#).unwrap();
        let routed = address.clone().through(Some(automatic));
        routed.save(&dir).unwrap();
        assert!(Address::load(&dir).unwrap() == Some(address.clone()));
        assert!(routed.matches_saved_settings(&dir));
        let mut other = routed.clone();
        other.host = "100.64.1.2".parse().unwrap();
        assert!(!other.matches_saved_settings(&dir));
        other = routed.clone();
        other.port += 1;
        assert!(!other.matches_saved_settings(&dir));
        other = routed.clone();
        other.pairing_file = dir.join("other.plist");
        assert!(!other.matches_saved_settings(&dir));
        let file = dir.join(FILE);
        for form in ["http://127.0.0.1:1055", "127.0.0.1:1055"] {
            let proxied = address.clone().through(Some(form.parse().unwrap()));
            assert!(!proxied.matches_saved_settings(&dir));
            proxied.save(&dir).unwrap();
            assert!(proxied.matches_saved_settings(&dir));
            assert!(!routed.matches_saved_settings(&dir));
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(saved["proxy"], form);
            assert!(Address::load(&dir).unwrap() == Some(proxied));
        }
        let proxy = Some("127.0.0.1:1055".parse().unwrap());
        assert_eq!(proxy_for(&dir, host).unwrap(), proxy);
        let other = "100.64.0.1".parse().unwrap();
        assert_eq!(proxy_for(&dir, other).unwrap(), None);
        let near = "http://198.18.0.1:3130";
        let trusted = LocalProxy::trusted(near).unwrap();
        let trusted = address.clone().through(Some(trusted));
        trusted.save(&dir).unwrap();
        assert!(Address::load(&dir).unwrap() == Some(trusted));
        let kept = proxy_for(&dir, host).unwrap().unwrap();
        assert_eq!((kept.to_string().as_str(), kept.is_trusted()), (near, true));
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("198.18.0.1", "192.0.2.1")).unwrap();
        assert!(Address::load(&dir).is_err(), "a proxy on the internet");

        let plain = address.through(Some("127.0.0.1:1055".parse().unwrap()));
        plain.save(&dir).unwrap();
        let elsewhere = fs::read_to_string(&file).unwrap();
        fs::write(&file, elsewhere.replace("127.0.0.1", "198.18.0.1")).unwrap();
        assert!(Address::load(&dir).is_err(), "nobody said to trust it");
        fs::write(&file, elsewhere.replace("127.0.0.1", "192.0.2.1")).unwrap();
        assert!(Address::load(&dir).is_err(), "a proxy on another computer");
        fs::remove_file(&file).unwrap();
        Address::new(host, 1, &pairing).unwrap().save(&dir).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |file: &Path| fs::metadata(file).unwrap().permissions().mode() & 0o777;
            assert_eq!([mode(&dir), mode(&dir.join(FILE))], [0o700, 0o600]);
            fs::set_permissions(&pairing, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(Address::load(&dir).is_err(), "others can read the pairing");
        }
        let elsewhere = "192.0.2.1".parse().unwrap();
        assert!(Address::new(elsewhere, 1, &pairing).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
