//! Files that only the current user of this computer may read.

use std::{fs, io, path::Path};

/// Create `dir`, or take away everyone else's access to it.
pub fn secure_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Fails when the folder belongs to someone else.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    only_me(dir)
}

/// Open options for a file inside a [`secure_dir`].
pub fn options() -> fs::OpenOptions {
    #[allow(unused_mut)]
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// Drop what the folder inherits and allow only the current user. Files made in
/// it inherit that.
/// <https://learn.microsoft.com/windows-server/administration/windows-commands/icacls>
#[cfg(windows)]
fn only_me(dir: &Path) -> io::Result<()> {
    use std::process::Command;
    let system = std::env::var_os("SystemRoot")
        .map(|root| Path::new(&root).join("System32"))
        .ok_or_else(|| io::Error::other("SystemRoot is not set"))?;
    // The security identifier (SID), because names can be ambiguous.
    let me = Command::new(system.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .output()?;
    let me = String::from_utf8_lossy(&me.stdout);
    let sid = me
        .trim()
        .rsplit(',')
        .next()
        .map(|sid| sid.trim_matches('"'))
        .filter(|sid| sid.starts_with("S-1-"))
        .ok_or_else(|| io::Error::other("cannot tell who the current user is"))?;
    let done = Command::new(system.join("icacls.exe"))
        .arg(dir)
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])
        // SYSTEM and Administrators, which some folders name themselves.
        .args(["/remove:g", "*S-1-5-18", "*S-1-5-32-544"])
        .output()?;
    if !done.status.success() {
        return Err(io::Error::other("cannot restrict access to the folder"));
    }
    // Access that was given to others on this very folder is still there.
    let list = Command::new(system.join("icacls.exe")).arg(dir).output()?;
    let entries = String::from_utf8_lossy(&list.stdout);
    if !list.status.success() || entries.matches(":(").count() != 1 {
        return Err(io::Error::other(format!(
            "others have access to the folder. Remove that or use another folder:\n{entries}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_else_can_read() {
        let dir = std::env::temp_dir().join(format!("ohand-private-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        secure_dir(&dir).unwrap();
        let file = dir.join("secret");
        let mut open = options();
        open.write(true).create(true).open(&file).unwrap();
        #[cfg(unix)]
        for (path, mode) in [(&dir, 0o700), (&file, 0o600)] {
            use std::os::unix::fs::PermissionsExt;
            let got = fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(got, mode, "{path:?}");
        }
        #[cfg(windows)]
        for path in [&dir, &file] {
            let list = std::process::Command::new("icacls")
                .arg(path)
                .output()
                .unwrap();
            let list = String::from_utf8_lossy(&list.stdout).into_owned();
            // One entry: the current user.
            assert_eq!(list.matches(":(").count(), 1, "{list}");
            let me = std::process::Command::new("whoami").output().unwrap();
            let me = String::from_utf8_lossy(&me.stdout).trim().to_lowercase();
            assert!(list.to_lowercase().contains(&me), "{list}");
        }
        // Access that someone gave to others on purpose is refused, not ignored.
        #[cfg(windows)]
        {
            let given = std::process::Command::new("icacls")
                .arg(&dir)
                .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
                .output()
                .unwrap();
            assert!(given.status.success());
            secure_dir(&dir).unwrap_err();
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
