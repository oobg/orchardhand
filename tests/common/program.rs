//! Programs that a test writes and then runs. The tests in `src` use this file too.

use std::{
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

/// Writes a program that can run at once, in place of what was there. Another process does
/// it: while this one has a file open, so has every process that another test is starting
/// just then, and Linux does not run a file that somebody can still write to.
pub fn write_program(file: &Path, program: impl AsRef<[u8]>) {
    let script = r#"rm -f "$1" && umask 077 && cat > "$1" && chmod 700 "$1""#;
    let mut writes = Command::new("/bin/sh")
        .args(["-c", script, "sh"])
        .arg(file)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // It is closed at the end of this line, so that `cat` ends.
    let written = writes.stdin.take().unwrap().write_all(program.as_ref());
    let done = writes.wait().unwrap();
    assert!(done.success() && written.is_ok(), "{done}, {written:?}");
}
