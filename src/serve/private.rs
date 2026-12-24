//! Files that only the current user of this computer may read.

use std::{fs, io, path::Path};

/// Create `dir`, or take away everyone else's access to it.
pub fn secure_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Fails when the folder belongs to someone else.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        no_access_list(dir)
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

/// Whether nobody else can read this file, which the user made. Administrators
/// can read everything anyway.
pub fn check_file(file: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(file)?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "others can read it. Run: chmod 600 <file>",
            ));
        }
        no_access_list(file)
    }
    #[cfg(windows)]
    {
        const TRUSTED: [&str; 3] = [
            "S-1-5-18",     // SYSTEM
            "S-1-5-32-544", // Administrators
            "S-1-3-4",      // the owner of the file
        ];
        let me = my_sid()?;
        let others: Vec<String> = who_may_use(file)?
            .into_iter()
            .filter(|sid| *sid != me && !TRUSTED.contains(&sid.as_str()))
            .collect();
        if others.is_empty() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "others have access to it: {}. Remove that in its security settings",
            others.join(", ")
        )))
    }
}

/// macOS keeps a second list of permissions, which `chmod 700` does not change.
#[cfg(unix)]
fn no_access_list(path: &Path) -> io::Result<()> {
    if !cfg!(target_os = "macos") {
        return Ok(()); // on Linux, the mode limits the list
    }
    let list = std::process::Command::new("/bin/ls")
        .arg("-lde")
        .arg(path.canonicalize()?)
        .env("LC_ALL", "C")
        .output()?;
    let entries = String::from_utf8_lossy(&list.stdout);
    let allows = |line: &str| {
        let (number, entry) = line.trim_start().split_once(": ").unwrap_or_default();
        !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
            && entry.split(' ').any(|word| word == "allow")
    };
    if !list.status.success() || entries.lines().any(allows) {
        return Err(io::Error::other(
            "others have access to it. Remove that with: chmod -N <path>",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn system32() -> io::Result<std::path::PathBuf> {
    std::env::var_os("SystemRoot")
        .map(|root| Path::new(&root).join("System32"))
        .ok_or_else(|| io::Error::other("SystemRoot is not set"))
}

/// The security identifier (SID), because names can be ambiguous.
#[cfg(windows)]
fn my_sid() -> io::Result<String> {
    let me = std::process::Command::new(system32()?.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .output()?;
    let me = String::from_utf8_lossy(&me.stdout);
    me.trim()
        .rsplit(',')
        .next()
        .map(|sid| sid.trim_matches('"').to_owned())
        .filter(|sid| sid.starts_with("S-1-"))
        .ok_or_else(|| io::Error::other("cannot tell who the current user is"))
}

/// The SIDs that a file's list allows something. `icacls` shows names only, which
/// depend on the language of the system.
#[cfg(windows)]
fn who_may_use(file: &Path) -> io::Result<Vec<String>> {
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
        [IO.File]::GetAccessControl($env:OHAND_CHECKED_FILE).GetAccessRules($true, $true, \
        [Security.Principal.SecurityIdentifier]) | Where-Object AccessControlType -eq Allow | \
        ForEach-Object { $_.IdentityReference.Value }; 'end'";
    let list =
        std::process::Command::new(system32()?.join(r"WindowsPowerShell\v1.0\powershell.exe"))
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("OHAND_CHECKED_FILE", std::path::absolute(file)?)
            .env_remove("PSModulePath") // another PowerShell's modules do not work here
            .output()?;
    let text = String::from_utf8_lossy(&list.stdout);
    let mut sids: Vec<String> = text.lines().map(|line| line.trim().to_owned()).collect();
    if !list.status.success() || sids.pop().as_deref() != Some("end") {
        return Err(io::Error::other("cannot tell who has access to it"));
    }
    Ok(sids)
}

/// Drop what the folder inherits and allow only the current user. Files made in
/// it inherit that.
/// <https://learn.microsoft.com/windows-server/administration/windows-commands/icacls>
#[cfg(windows)]
fn only_me(dir: &Path) -> io::Result<()> {
    use std::process::Command;
    let (system, sid) = (system32()?, my_sid()?);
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
        #[cfg(target_os = "macos")]
        {
            let list = |change: &[&str]| {
                let mut chmod = std::process::Command::new("/bin/chmod");
                let done = chmod.args(change).arg(&dir).status().unwrap();
                assert!(done.success());
            };
            list(&["+a", "everyone deny delete"]);
            secure_dir(&dir).unwrap();
            list(&["+a", "everyone allow read,file_inherit"]);
            secure_dir(&dir).unwrap_err();
            list(&["-N"]);
            secure_dir(&dir).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_others_can_read_is_refused() {
        let dir = std::env::temp_dir().join(format!("ohand-private-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        secure_dir(&dir).unwrap();
        let file = dir.join("key.pem");
        let mut open = options();
        open.write(true).create(true).open(&file).unwrap();
        check_file(&file).unwrap();
        #[cfg(unix)]
        let open_up = {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o640))
        };
        #[cfg(windows)]
        let open_up = std::process::Command::new("icacls")
            .arg(&file)
            .args(["/grant", "*S-1-5-32-545:R"])
            .output();
        open_up.unwrap();
        check_file(&file).unwrap_err();
        assert!(check_file(&dir.join("missing")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
