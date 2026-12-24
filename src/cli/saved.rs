//! The iPhone that `ohand use` saved, and the folder it is saved in.

use std::{
    fs, io,
    net::IpAddr,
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
    pub proxy: Option<LocalProxy>,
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

/// Create `dir`, or take away everyone else's access to it. On Windows, the
/// default folder is inside the user's own profile, which others cannot open.
pub fn secure(dir: &Path) -> io::Result<()> {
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

/// Like [`write_private`], but a reader sees either the old file or the new one.
pub fn replace(file: &Path, value: &impl Serialize) -> Result<()> {
    let save = || {
        file.parent().map(secure).transpose()?;
        let new = file.with_extension("new");
        write_private(&new, &serde_json::to_vec_pretty(value)?)?;
        fs::rename(new, file)
    };
    save().map_err(|e: io::Error| Error::Invalid(format!("cannot save: {e}")))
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
        self.proxy = proxy;
        self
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
        let saved: Self = serde_json::from_slice(&data).map_err(|_| {
            Error::Invalid("the saved iPhone is damaged; run `ohand use` again".into())
        })?;
        let address = Self::new(saved.host, saved.port, &saved.pairing_file)?;
        Ok(Some(address.through(saved.proxy)))
    }
}

const FILE: &str = "iphone.json";

#[cfg(test)]
mod tests {
    use super::*;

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
        let file = dir.join(FILE);
        for form in ["http://127.0.0.1:1055", "127.0.0.1:1055"] {
            let proxied = address.clone().through(Some(form.parse().unwrap()));
            proxied.save(&dir).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(saved["proxy"], form);
            assert!(Address::load(&dir).unwrap() == Some(proxied));
        }
        let near = "http://198.18.0.1:3130";
        let trusted = LocalProxy::trusted(near).unwrap();
        let trusted = address.clone().through(Some(trusted));
        trusted.save(&dir).unwrap();
        assert!(Address::load(&dir).unwrap() == Some(trusted));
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
