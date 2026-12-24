//! `ohand` with a pretend SOCKS5 proxy, as on a computer where Tailscale runs
//! without root. CI also runs this where there is no `usbmuxd`.

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::Command,
    thread,
};

use idevice::remote_pairing::RpPairingFile;

struct PairingFile(PathBuf);

impl PairingFile {
    fn new() -> Self {
        let name = format!("ohand-proxy-{}.plist", uuid::Uuid::new_v4());
        let file = std::env::temp_dir().join(name);
        let pairing = RpPairingFile::generate("test").to_bytes();
        orchardhand::cli::saved::write_new(&file, &pairing).unwrap();
        Self(file)
    }
}

impl Drop for PairingFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// So that the iPhone of whoever runs the tests is never used.
fn nothing_saved() -> PathBuf {
    std::env::temp_dir().join(format!("oh-none-{}", uuid::Uuid::new_v4()))
}

/// Returns what `ohand status` says when it fails.
fn status(host: &str, proxy: &str) -> String {
    let pairing = PairingFile::new();
    let state = nothing_saved();
    let output = Command::new(env!("CARGO_BIN_EXE_ohand"))
        .args(["--host", host, "--proxy", proxy])
        .arg("--pairing-file")
        .arg(&pairing.0)
        .arg("status")
        .env("OHAND_STATE_DIR", &state)
        .env_remove("OHAND_RUNNER")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(state);
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn reaches_the_iphone_through_the_proxy() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let proxy = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.read_exact(&mut [0; 3]).unwrap();
        stream.write_all(&[5, 0]).unwrap();
        let mut request = [0; 10];
        stream.read_exact(&mut request).unwrap();
        stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        // The first thing that a computer says to an iPhone.
        let mut hello = [0; 9];
        stream.read_exact(&mut hello).unwrap();
        (request, hello)
    });
    let error = status("100.64.0.1", &address.to_string());
    assert!(error.contains("cannot reach the iPhone"), "{error}");
    assert!(!error.contains("usbmuxd"), "{error}");
    let (request, hello) = proxy.join().unwrap();
    assert_eq!(request, [5, 1, 0, 1, 100, 64, 0, 1, 0xC0, 0x00]);
    assert_eq!(&hello, b"RPPairing");
}

#[test]
fn reaches_the_iphone_through_an_http_proxy() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let proxy = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.extend(byte);
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
        let mut hello = [0; 9];
        stream.read_exact(&mut hello).unwrap();
        (String::from_utf8(request).unwrap(), hello)
    });
    let error = status("100.64.0.1", &format!("http://{address}"));
    assert!(error.contains("cannot reach the iPhone"), "{error}");
    let (request, hello) = proxy.join().unwrap();
    assert!(request.starts_with("CONNECT 100.64.0.1:49152 HTTP/1.1\r\n"));
    assert_eq!(&hello, b"RPPairing");
}

#[test]
fn says_that_the_proxy_failed() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let error = status("100.64.0.1", &address.to_string());
    assert!(error.contains("the proxy did not connect"), "{error}");
    assert!(!error.contains("127.0.0.1"), "{error}");
}

#[test]
fn a_proxy_on_another_computer_needs_the_users_word() {
    let ohand = |arguments: &[&str], environment: Option<&str>| {
        let pairing = PairingFile::new();
        let mut ohand = Command::new(env!("CARGO_BIN_EXE_ohand"));
        ohand
            .arg("--pairing-file")
            .arg(&pairing.0)
            .args(arguments)
            .arg("status")
            .env_remove("OHAND_RUNNER")
            .env_remove("OHAND_PROXY")
            .env("OHAND_PROXY_TRUSTED", "true");
        if let Some(proxy) = environment {
            ohand.env("OHAND_PROXY", proxy);
        }
        let output = ohand.output().unwrap();
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    let near = "http://198.18.0.1:1";
    let host = ["--host", "100.64.0.1"];
    let given = [&host[..], &["--proxy", near]].concat();
    for error in [ohand(&given, None), ohand(&host, Some(near))] {
        assert!(error.contains("not on this computer"), "{error}");
    }
    // The word counts for the command line only.
    let word = [&host[..], &["--proxy-trusted"]].concat();
    let error = ohand(&word, Some(near));
    assert!(error.contains("not with OHAND_PROXY"), "{error}");
    let public = [&word[..], &["--proxy", "http://192.0.2.1:1"]].concat();
    let error = ohand(&public, None);
    assert!(error.contains("must be on this computer"), "{error}");
    // Allowed now. The iPhone's address is refused before anything is sent.
    let elsewhere = ["--host", "192.0.2.1", "--proxy", near, "--proxy-trusted"];
    let error = ohand(&elsewhere, None);
    assert!(error.contains("Tailscale IPv4 address"), "{error}");
}

#[test]
fn refuses_other_networks() {
    let error = status("192.0.2.1", "127.0.0.1:1");
    assert!(error.contains("Tailscale IPv4 address"), "{error}");
    let error = status("100.64.0.1", "192.0.2.1:1055");
    assert!(error.contains("on this computer"), "{error}");
}

#[test]
fn without_a_proxy_only_tailscale_is_used_too() {
    let state = nothing_saved();
    let pairing = PairingFile::new();
    let output = Command::new(env!("CARGO_BIN_EXE_ohand"))
        .args(["--host", "192.0.2.1", "status", "--pairing-file"])
        .arg(&pairing.0)
        .env("OHAND_STATE_DIR", &state)
        .env_remove("OHAND_RUNNER")
        .env_remove("OHAND_PROXY")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(state);
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("Tailscale IPv4 address"), "{error}");
}

#[test]
fn a_proxy_is_never_left_out_without_a_word() {
    for arguments in [
        &["--proxy", "127.0.0.1:1"][..],
        &["--proxy", "127.0.0.1:1", "--runner", "http://127.0.0.1:1"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ohand"))
            .args(arguments)
            .arg("status")
            .env("OHAND_STATE_DIR", nothing_saved())
            .env_remove("OHAND_HOST")
            .env_remove("OHAND_RUNNER")
            .output()
            .unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success());
        assert!(error.contains("a proxy also needs --host or"), "{error}");
    }
}

#[test]
fn commands_without_a_proxy_refuse_one() {
    let file = std::env::temp_dir().join(format!("ohand-{}.plist", uuid::Uuid::new_v4()));
    let file = file.to_str().unwrap();
    for command in [
        &["pair", file][..],
        &["start", "com.example.runner"],
        &["activity"],
        &["serve", "--fake"],
        &["stop"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ohand"))
            .args(command)
            .args(["--proxy", "127.0.0.1:1"])
            .env("OHAND_STATE_DIR", nothing_saved())
            .env_remove("OHAND_HOST")
            .output()
            .unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success());
        assert!(
            error.contains("does not use a proxy"),
            "{command:?}: {error}"
        );
    }
}
