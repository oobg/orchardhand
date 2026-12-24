//! The iPhone that `ohand use` saved, and the folder it is saved in.

use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    phone::{Error, Result},
    proxy::LocalProxy,
};

/// How to reach one iPhone.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Address {
    pub host: IpAddr,
    pub port: u16,
    pub pairing_file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy: Option<SocketAddr>,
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
    write(
        fs::OpenOptions::new().create(true).truncate(true),
        file,
        data,
    )
}

/// The same, but never writes over a file.
pub fn write_new(file: &Path, data: &[u8]) -> io::Result<()> {
    write(fs::OpenOptions::new().create_new(true), file, data)
}

fn write(options: &mut fs::OpenOptions, file: &Path, data: &[u8]) -> io::Result<()> {
    use io::Write;
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    let mut file = options.open(file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The mode above does not count for a file that was there already.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(data)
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
fn check_private(file: &Path) -> Result<()> {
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
        self.proxy = proxy.map(LocalProxy::address);
        self
    }

    pub fn proxy(&self) -> Result<Option<LocalProxy>> {
        self.proxy.map(LocalProxy::new).transpose()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let save = || {
            secure(dir)?;
            write_private(&dir.join(FILE), &serde_json::to_vec_pretty(self)?)
        };
        save().map_err(|e: io::Error| Error::Invalid(format!("cannot save the iPhone: {e}")))
    }

    /// `None` when no iPhone was saved.
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let data = match fs::read(dir.join(FILE)) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::Invalid(format!("cannot read the saved iPhone: {e}"))),
        };
        let saved: Self = serde_json::from_slice(&data).map_err(|_| damaged())?;
        let proxy = saved.proxy()?;
        let address = Self::new(saved.host, saved.port, &saved.pairing_file)?;
        Ok(Some(address.through(proxy)))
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
        true => saved.proxy(),
        false => Ok(None),
    }
}

fn damaged() -> Error {
    Error::Invalid("the saved iPhone is damaged; run `ohand use` with --direct or --proxy".into())
}

/// Carriers use the addresses of Tailscale too, so without a proxy this computer
/// has to have one of its own on the way there. Asking for the way sends nothing.
pub fn only_tailscale(host: IpAddr, port: u16) -> Result<()> {
    let is_v4 = |ip: IpAddr| ip.is_ipv4() && crate::serve::tailnet::in_range(ip);
    if !is_v4(host) {
        return Err(Error::Invalid(
            "give the iPhone's Tailscale IPv4 address, which starts with 100".into(),
        ));
    }
    let ours = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|socket| {
        socket.connect((host, port))?;
        socket.local_addr()
    });
    match ours {
        Ok(ours) if is_v4(ours.ip()) => Ok(()),
        _ => Err(Error::Connect("Tailscale is not running here".into())),
    }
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
        let proxied = address.through(Some("127.0.0.1:1055".parse().unwrap()));
        proxied.save(&dir).unwrap();
        assert!(Address::load(&dir).unwrap() == Some(proxied));
        let proxy = Some("127.0.0.1:1055".parse().unwrap());
        assert_eq!(proxy_for(&dir, host).unwrap(), proxy);
        assert_eq!(
            proxy_for(&dir, "100.64.0.1".parse().unwrap()).unwrap(),
            None
        );
        let saved = fs::read_to_string(dir.join(FILE)).unwrap();
        fs::write(dir.join(FILE), saved.replace("127.0.0.1", "192.0.2.1")).unwrap();
        assert!(Address::load(&dir).is_err(), "not on this computer");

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
