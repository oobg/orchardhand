//! `ohand` with pretend SOCKS5 and HTTP proxies, as on a computer where Tailscale runs
//! without root. CI also runs this where there is no `usbmuxd`.

mod common;

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::Command,
    thread,
    time::Duration,
};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct PairingFile(PathBuf);

impl PairingFile {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("ohand-proxy-{}", uuid::Uuid::new_v4()));
        orchardhand::cli::saved::secure(&dir).unwrap();
        let file = dir.join("pairing.plist");
        common::pair(&file);
        Self(file)
    }
}

impl Drop for PairingFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir(self.0.parent().unwrap());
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
        // An explicit route wins over both the default and its exceptions.
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "*")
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

/// Do not contact a real tailnet on a developer's computer.
fn direct_route(host: &str, port: u16) -> bool {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect((host, port))?;
            socket.local_addr()
        })
        .is_ok_and(|ours| orchardhand::serve::tailnet::in_range(ours.ip()))
}

#[test]
fn devices_keeps_an_automatic_proxy_out_of_text_and_json() {
    let folder = common::Folder::new();
    common::save(&folder);
    let proxy = "http://127.0.0.1:17892";
    for args in [&["devices"][..], &["devices", "--json"]] {
        let out = common::ohand(&folder)
            .env_remove("REQUEST_METHOD")
            .env("HTTPS_PROXY", proxy)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
        for said in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(said);
            assert!(!text.contains("127.0.0.1") && !text.contains("17892"));
        }
        if args.contains(&"--json") {
            let devices: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(devices[0]["iphone"], "saved");
            assert!(devices[0]["proxy"].is_null());
            assert_eq!(devices[0]["proxy_trusted"], false);
        }
    }
}

#[test]
fn local_lists_do_not_need_a_usable_route_to_the_saved_iphone() {
    let folder = common::Folder::new();
    common::save(&folder);
    let run = |args: &[&str]| {
        common::ohand(&folder)
            .env_remove("REQUEST_METHOD")
            .env("HTTPS_PROXY", "http://198.18.0.1:3128")
            .args(args)
            .output()
            .unwrap()
    };
    for what in ["point", "zone"] {
        assert!(run(&[what, "list"]).status.success(), "{what}");
    }
    // Setting a point still asks for the screen, so an untrusted proxy must
    // stop it on a VM without a direct route.
    if !direct_route("100.64.0.0", 1) {
        let out = run(&["point", "set", "calc.7", "--name", "7"]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("--proxy-trusted"));
    }
}

#[tokio::test]
async fn the_environment_reaches_the_relay_and_the_saved_iphone_without_saving_the_proxy() {
    if direct_route("100.64.0.1", 7718) || direct_route("100.64.0.1", 49152) {
        return;
    }
    let folder = common::Folder::new();
    let pairing = PairingFile::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let command = |name| {
        let mut command = common::ohand(&folder);
        command.env_remove("REQUEST_METHOD").env(name, &proxy);
        tokio::process::Command::from(command)
    };
    let saved = command("HTTPS_PROXY")
        .args(["use", "100.64.0.1", "--pairing-file"])
        .arg(&pairing.0)
        .output()
        .await
        .unwrap();
    assert!(saved.status.success());
    let address = orchardhand::cli::saved::Address::load(&folder.0)
        .unwrap()
        .unwrap();
    assert!(address.proxy.is_none());

    let tunnel = async |port| {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request =
            format!("CONNECT 100.64.0.1:{port} HTTP/1.1\r\nHost: 100.64.0.1:{port}\r\n\r\n");
        let mut got = vec![0; request.len()];
        stream.read_exact(&mut got).await.unwrap();
        // No invitation, key or login goes into the HTTP request.
        assert!(got == request.as_bytes());
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        let mut start = [0; 9];
        stream.read_exact(&mut start).await.unwrap();
        start
    };
    let run = async {
        let secret = "s".repeat(43);
        let text = format!("100.64.0.1:7718/{}/{secret}", "A".repeat(43));
        let mut pair = command("HTTPS_PROXY");
        pair.arg("pair")
            .arg(folder.0.join("new.plist"))
            .args(["--through", &text]);
        let (start, out) = tokio::join!(tunnel(7718), pair.output());
        assert_eq!(start[0], 0x16, "TLS handshake");
        let out = out.unwrap();
        assert!(!out.status.success());
        assert!(!String::from_utf8_lossy(&out.stderr).contains(&secret));
        let mut status = command("http_proxy");
        status.args(["status", "--json"]);
        let (start, out) = tokio::join!(tunnel(49152), status.output());
        assert_eq!(&start, b"RPPairing");
        let out = out.unwrap();
        let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(said["way"], "proxy");
    };
    tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .unwrap();
}

#[test]
fn no_proxy_never_opens_a_direct_connection_outside_the_tailnet() {
    if direct_route("100.64.0.1", 7718) {
        return;
    }
    let folder = common::Folder::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let part = "A".repeat(43);
    for host in ["100.64.0.1", "127.0.0.1", "192.168.0.1"] {
        let text = format!("{host}:7718/{part}/{part}");
        let out = common::ohand(&folder)
            .env_remove("REQUEST_METHOD")
            .env("HTTPS_PROXY", &proxy)
            .env("NO_PROXY", "localhost,100.64.0.0/10")
            .arg("pair")
            .arg(folder.0.join("new.plist"))
            .args(["--through", &text])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("Tailscale"));
    }
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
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
