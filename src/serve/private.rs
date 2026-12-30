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
            let path = std::path::absolute(file)?;
            let quoted = path.to_string_lossy().replace('\'', "'\\''");
            return Err(io::Error::other(format!(
                "others can read it. Run: chmod 600 '{quoted}'"
            )));
        }
        no_access_list(file)
    }
    #[cfg(windows)]
    check_access(file)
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

/// Every command checks the pairing file, including while it holds a lock. Starting
/// PowerShell here can take longer than other commands have to wait for that lock.
#[cfg(windows)]
fn check_access(file: &Path) -> io::Result<()> {
    use std::{os::windows::io::AsRawHandle, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, IsValidAcl,
            IsWellKnownSid, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser,
            WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid, WinLocalSystemSid,
        },
        System::{
            SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };

    let file = fs::File::open(file)?;
    // TokenUser writes both the structure and its SID into the caller's buffer.
    #[repr(C)]
    struct User {
        token: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut user = User {
        token: TOKEN_USER::default(),
        sid: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    let (mut token, mut size) = (null_mut(), 0);
    // SAFETY: The handle is owned until CloseHandle. The SID stays in user until
    // the comparisons below are done. No pointer is read on a failed call.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let got = GetTokenInformation(
            token,
            TokenUser,
            (&raw mut user).cast(),
            size_of::<User>() as u32,
            &mut size,
        );
        let error = (got == 0).then(io::Error::last_os_error);
        windows_sys::Win32::Foundation::CloseHandle(token);
        if let Some(e) = error {
            return Err(e);
        }
    }

    let (mut acl, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: GetSecurityInfo returns a descriptor containing the ACL. The file
    // stays open, and we free the descriptor only after reading all its entries.
    let private = unsafe {
        let status = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        );
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        // A missing or null DACL gives everyone access. Only accept ordinary
        // allow entries with a known SID. A deny entry grants nothing.
        let private = !acl.is_null()
            && IsValidAcl(acl) != 0
            && (0..(*acl).AceCount).all(|i| {
                let mut entry = null_mut();
                if GetAce(acl, i.into(), &mut entry) == 0 {
                    return false;
                }
                match u32::from((*entry.cast::<ACE_HEADER>()).AceType) {
                    ACCESS_DENIED_ACE_TYPE => true,
                    ACCESS_ALLOWED_ACE_TYPE => {
                        let sid = (&raw mut (*entry.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast();
                        EqualSid(sid, user.token.User.Sid) != 0
                            || [
                                WinLocalSystemSid,
                                WinBuiltinAdministratorsSid,
                                WinCreatorOwnerRightsSid,
                            ]
                            .into_iter()
                            .any(|kind| IsWellKnownSid(sid, kind) != 0)
                    }
                    _ => false,
                }
            });
        LocalFree(descriptor);
        private
    };
    if !private {
        return Err(io::Error::other(
            "others have access to it. Remove that in its security settings",
        ));
    }
    Ok(())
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
        #[cfg(windows)]
        {
            let trusted = std::process::Command::new("icacls")
                .arg(&file)
                .args(["/grant", "*S-1-5-18:R", "*S-1-5-32-544:R"])
                .output()
                .unwrap();
            assert!(trusted.status.success());
            check_file(&file).unwrap();
        }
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
