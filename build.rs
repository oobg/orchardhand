//! Gives every build a name that changes with its source, so that a command notices when
//! the process in the background is from another one.

use std::{env, fs, io, path::Path};

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=Cargo.lock");
    let root = env::var_os("CARGO_MANIFEST_DIR").ok_or(io::ErrorKind::NotFound)?;
    println!("cargo::rustc-env=OHAND_BUILD={}", build(Path::new(&root))?);
    Ok(())
}

/// A hash of `src` and `Cargo.lock`. It is the same in every folder and on every system.
pub fn build(root: &Path) -> io::Result<String> {
    let mut files = vec![("Cargo.lock".into(), fs::read(root.join("Cargo.lock"))?)];
    collect(&root.join("src"), "src", &mut files)?;
    // Folders are listed in another order on another system.
    files.sort();
    // FNV-1a. The one of the standard library may change with the version of Rust.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut add = |bytes: &[u8]| {
        for byte in (bytes.len() as u64).to_le_bytes().iter().chain(bytes) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
    };
    for (name, content) in files {
        add(name.as_bytes());
        // Git can write other line ends on Windows, but only in text.
        match str::from_utf8(&content) {
            Ok(text) => add(text.replace("\r\n", "\n").as_bytes()),
            Err(_) => add(&content),
        }
    }
    Ok(format!("{hash:016x}"))
}

fn collect(folder: &Path, inside: &str, files: &mut Vec<(String, Vec<u8>)>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Systems and editors leave these, such as `.DS_Store`.
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        let name = format!("{inside}/{name}");
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), &name, files)?;
        } else {
            files.push((name, fs::read(entry.path())?));
        }
    }
    Ok(())
}
