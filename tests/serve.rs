//! Runs the real `ohand serve` and checks that it refuses to start anywhere but
//! on Tailscale.

use std::process::Command;

fn refuses(args: &[&str]) -> String {
    let state = std::env::temp_dir().join(format!("ohand-serve-{}", uuid::Uuid::new_v4()));
    let output = Command::new(env!("CARGO_BIN_EXE_ohand"))
        .env("OHAND_STATE_DIR", state)
        .env_remove("OHAND_HOST")
        .arg("serve")
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{args:?} started");
    assert!(output.stdout.is_empty(), "{args:?} printed an address");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn does_not_start_on_other_networks() {
    for address in ["0.0.0.0", "::", "127.0.0.1", "::1", "192.168.0.2"] {
        let reason = refuses(&["--fake", "--address", address]);
        assert!(reason.contains("Tailscale addresses"), "{reason}");
    }
}

/// Elsewhere Tailscale may be on, and the server would really start.
#[test]
fn says_why_it_does_not_start_without_tailscale() {
    let on = orchardhand::serve::tailnet::local_addresses()
        .is_ok_and(|all| orchardhand::serve::tailnet::choose(&all, None).is_ok());
    if on {
        assert!(std::env::var_os("CI").is_none());
        return;
    }
    let reason = refuses(&["--fake"]);
    assert!(reason.contains("Tailscale is not connected"), "{reason}");
}

/// The cable and the runner cannot keep a connection open or say what is in front.
#[test]
fn needs_an_iphone_on_the_tailnet() {
    for args in [&[][..], &["--runner", "http://127.0.0.1:9"]] {
        let reason = refuses(args);
        assert!(reason.contains("--host"), "{reason}");
    }
}

#[test]
fn plain_http_is_only_served_when_asked_for_and_with_a_warning() {
    let phone = ["--host", "127.0.0.1", "--pairing-file", "missing.plist"];
    for iphone in [&phone[..], &["--fake"]] {
        let elsewhere = [iphone, &["--address", "127.0.0.1"]].concat();
        let reason = refuses(&elsewhere);
        assert!(reason.contains("Tailscale addresses"), "{reason}");
        assert!(!reason.contains("plain HTTP"), "{reason}");
        let reason = refuses(&[&elsewhere[..], &["--insecure-http"]].concat());
        assert!(reason.contains("warning: this is plain HTTP"), "{reason}");
        assert!(reason.contains("Tailscale addresses"), "{reason}");
    }
}
