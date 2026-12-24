//! The name of a build, which `build.rs` makes.

#[allow(dead_code)]
#[path = "../build.rs"]
mod script;

use std::{fs, path::Path};

use orchardhand::cli::wire;

/// A text, a file that is none, and one in a folder.
fn source(line_end: &str) -> std::path::PathBuf {
    let name = format!("oh-{}", uuid::Uuid::new_v4().simple());
    let root = std::env::temp_dir().join(name);
    fs::create_dir_all(root.join("src/inside")).unwrap();
    let lines = ["one", "두 번째", ""].join(line_end);
    fs::write(root.join("Cargo.lock"), &lines).unwrap();
    fs::write(root.join("src/b.rs"), &lines).unwrap();
    fs::write(root.join("src/inside/a.rs"), "a").unwrap();
    fs::write(root.join("src/picture.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    root
}

#[test]
fn it_is_the_same_in_every_folder_and_on_every_system() {
    // Written down, so that Linux, macOS and Windows compare with the same one.
    const KNOWN: &str = "e14fd1f0132df51b";
    for line_end in ["\n", "\r\n"] {
        let root = source(line_end);
        fs::write(root.join("src/.DS_Store"), "left by macOS").unwrap();
        fs::write(root.join("src/b.rs~"), "left by an editor").unwrap();
        assert_eq!(script::build(&root).unwrap(), KNOWN);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn every_change_of_the_source_changes_it() {
    let root = source("\n");
    let mut seen = vec![script::build(&root).unwrap()];
    let changes: [&dyn Fn(); 6] = [
        &|| fs::write(root.join("Cargo.lock"), "other").unwrap(),
        &|| fs::write(root.join("src/b.rs"), "other").unwrap(),
        &|| fs::write(root.join("src/picture.png"), b"\x89PNG\n\x1a\n").unwrap(),
        &|| fs::rename(root.join("src/b.rs"), root.join("src/c.rs")).unwrap(),
        &|| fs::rename(root.join("src/inside/a.rs"), root.join("src/a.rs")).unwrap(),
        &|| fs::write(root.join("src/new.rs"), "").unwrap(),
    ];
    for change in changes {
        change();
        let now = script::build(&root).unwrap();
        assert!(!seen.contains(&now));
        seen.push(now);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn it_is_in_the_version_that_a_command_sends() {
    let build = script::build(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let version = format!("{}-{build}", env!("CARGO_PKG_VERSION"));
    assert_eq!(wire::VERSION, version);
}
