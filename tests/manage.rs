//! The commands for the owner, run as separate programs on one state folder.

use std::{path::PathBuf, process::Command};

use orchardhand::serve::state::{Rights, Store};

struct Owner(PathBuf);

impl Owner {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("ohand-manage-{}", uuid::Uuid::new_v4())))
    }

    fn run(&self, command: &str) -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_ohand"))
            .env("OHAND_STATE_DIR", &self.0)
            .args(command.split(' '))
            .output()
            .unwrap();
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(text).unwrap())
    }

    fn ok(&self, command: &str) -> String {
        let (ok, text) = self.run(command);
        assert!(ok, "{command}: {text}");
        text
    }

    fn refused(&self, command: &str) {
        let (ok, text) = self.run(command);
        assert!(!ok, "{command}: {text}");
    }

    fn connect(&self, name: &str) -> String {
        let store = Store::open(&self.0).unwrap();
        let connect = |s: &mut orchardhand::serve::state::State| {
            let resource = "http://100.64.0.1:7717/mcp".into();
            s.connect(
                store.now(),
                name.into(),
                "app".into(),
                Rights::ALL,
                resource,
            )
        };
        store.update(connect).unwrap().0
    }
}

#[test]
fn pausing_lasts_until_resuming() {
    let owner = Owner::new();
    owner.ok("pause");
    assert!(owner.ok("connections").contains("Paused"));
    owner.ok("resume");
    assert!(!owner.ok("connections").contains("Paused"));
}

#[test]
fn lists_and_ends_connections() {
    let owner = Owner::new();
    let ids = ["One", "Two", "Three"].map(|name| owner.connect(name));
    let list = owner.ok("connections");
    assert!(ids.iter().all(|id| list.contains(id)) && list.contains("Two"));
    owner.ok(&format!("disconnect {}", ids[1]));
    let list = owner.ok("connections");
    assert!(!list.contains("Two") && list.contains("Three"));
    owner.refused(&format!("disconnect {}", ids[1]));
    owner.refused("disconnect");
    owner.ok("disconnect --all");
    assert!(owner.ok("connections").contains("No agent"));
}

#[test]
fn changes_the_protected_apps() {
    let owner = Owner::new();
    assert!(owner.ok("protected list").contains("com.apple.Passwords"));
    owner.ok("protected add com.example.bank");
    owner.ok("protected remove com.apple.passwords");
    let list = owner.ok("protected list");
    assert!(list.contains("com.example.bank") && !list.contains("com.apple.Passwords"));
    owner.refused("protected remove com.apple.Passwords");
    owner.refused("protected add bank");
}

#[test]
fn shows_a_code_until_too_many_were_wrong() {
    let owner = Owner::new();
    let text = owner.ok("connect");
    let code: String = text.lines().next().unwrap().split(' ').collect();
    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
    let store = Store::open(&owner.0).unwrap();
    for _ in 0..3 {
        let _ = store.update(|s| s.use_code(store.now(), "wrong")).unwrap();
    }
    owner.refused("connect");
}
