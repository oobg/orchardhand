//! `ohand invite`, and HTTPS with the certificate that ohand makes.

use super::*;
use crate::cli::saved::Address;
use crate::notices::Kind as Notable;
use crate::serve::{
    begin::{Running, is_ready, running},
    invite::{self, invite, note},
    login::{INVITATION, INVITED},
};

/// What `ohand serve` leaves for the commands.
fn serving(server: &Server, trust: Trust) -> handover::Running {
    let serving = handover::serve(&server.store).unwrap();
    server.store.update(|s| s.serves("one")).unwrap();
    note(
        &server.store,
        std::slice::from_ref(&server.site),
        trust,
        "one",
        Err("none".into()),
        Err("none".into()),
    )
    .unwrap();
    serving
}

#[tokio::test]
async fn an_invitation_is_for_the_iphone_that_the_owner_meant() {
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    let invite = |iphone| {
        let made = invite::invite_to(&server.store, Some(iphone), "Cloud", Rights::ALL);
        made.map(|_| ()).map_err(|why| why.to_string())
    };
    assert!(invite("two").unwrap_err().contains("another iPhone"));
    assert_eq!(invite("one"), Ok(()));
    // Another server noted its iPhone after this one was read.
    server.store.update(|s| s.serves("two")).unwrap();
    let before = server.store.read().unwrap();
    assert!(invite("one").unwrap_err().contains("another iPhone"));
    let begun = handover::take_to_invite(&server.store, "one", "Cloud".into(), Rights::ALL, false);
    assert!(begun.is_err());
    assert!(server.store.read().unwrap() == before, "nothing changed");
}

#[tokio::test]
async fn says_that_a_server_of_another_version_runs() {
    let server = start(Fake::default()).await;
    let running = serving(&server, Trust::Nothing);
    let file = server.store.dir().join("serving.json");
    std::fs::write(&file, r#"{"addresses":["http://100.64.0.1:7717/mcp"]}"#).unwrap();
    let why = || {
        let made = invite(&server.store, "Cloud", Rights::ALL);
        made.err().unwrap().to_string()
    };
    assert!(why().contains("another version"), "{}", why());
    std::fs::remove_file(file).unwrap();
    assert!(why().contains("still starting"), "{}", why());
    drop(running);
    assert!(why().contains("not running"), "{}", why());
}

/// A program that the server is starting has the lock open too, for a moment.
#[cfg(unix)]
#[test]
fn a_server_that_ended_is_gone_at_once() {
    let store = temporary();
    let running = handover::serve(&store).unwrap();
    let other = running.shared();
    assert!(handover::is_served(&store));
    drop(running);
    assert!(!handover::is_served(&store));
    drop(other);
}

#[tokio::test]
async fn nobody_is_invited_to_the_address_of_an_earlier_server() {
    let server = start(Fake::default()).await;
    let is_invited = || invite(&server.store, "Cloud", Rights::ALL).is_ok();
    let first = serving(&server, Trust::Nothing);
    assert!(is_invited());
    drop(first);
    assert!(!is_invited(), "it ended");
    let _second = handover::serve(&server.store).unwrap();
    assert!(!is_invited(), "it did not say its address yet");
    note(
        &server.store,
        std::slice::from_ref(&server.site),
        Trust::Nothing,
        "one",
        Err("none".into()),
        Err("none".into()),
    )
    .unwrap();
    assert!(is_invited());
}

/// The secret in the text of a new invitation.
fn code(server: &Server, rights: Rights) -> String {
    let text = invite(&server.store, "Cloud", rights).unwrap().text;
    let (_, after) = text.split_once("pre-authorized_code=").unwrap();
    after.lines().next().unwrap().to_owned()
}

fn with_code(code: &str) -> [(&'static str, &str); 3] {
    [
        ("grant_type", INVITATION),
        ("client_id", INVITED),
        ("pre-authorized_code", code),
    ]
}

fn logged(store: &Store) -> Vec<(String, String, String)> {
    let all = journal::read(store, 100).unwrap().into_iter();
    all.map(|e| (e.app, e.action, e.result)).collect()
}

/// For [`crate::aloud`].
pub(crate) async fn a_used_invitation_comes_back() {
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    let code = code(&server, Rights::ALL);
    assert_eq!(server.token(&with_code(&code)).await.0, 200);
    assert_eq!(server.token(&with_code(&code)).await.0, 400);
}

#[tokio::test]
async fn an_invitation_lets_one_agent_in_without_an_approval() {
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    let mut told = server.feed.listen();
    let code = code(&server, Rights::ALL);
    let (status, tokens) = server.token(&with_code(&code)).await;
    assert_eq!(status, 200, "{tokens}");
    assert_eq!(tokens["scope"], "iphone.read iphone.control");
    let access = tokens["access_token"].as_str().unwrap();
    result(server.call_as(Some(access), "iphone_open_app", open_app())).await;
    let refresh = [
        ("grant_type", "refresh_token"),
        ("client_id", INVITED),
        ("refresh_token", tokens["refresh_token"].as_str().unwrap()),
    ];
    assert_eq!(server.token(&refresh).await.0, 200);

    let connected = || {
        let connections = server.store.read().unwrap().connections;
        connections.into_values().find(|c| c.name == "Cloud")
    };
    let connection = connected().unwrap();
    assert_eq!(connection.device, Some(server.address.ip()));
    assert!(connection.invitation.is_some());
    assert_eq!(told.try_recv().unwrap().kind, Notable::Invited);

    // Long after it would have ended.
    server.store.wait(2 * state::INVITATION_LIFE);
    let (status, again) = server.token(&with_code(&code)).await;
    assert_eq!((status, &again["error"]), (400, &json!("invalid_grant")));
    let why = again["error_description"].as_str().unwrap();
    assert!(why.contains("was used before"), "{why}");
    assert!(connected().is_none(), "what it gave has ended");
    assert_eq!(server.refusal(Some(access), "iphone_tap").await.0, 401);
    assert_eq!(told.try_recv().unwrap().kind, Notable::Reused);
    assert!(told.try_recv().is_err());

    let entry = |app: &str, action: &str, result: &str| {
        logged(&server.store).contains(&(app.into(), action.into(), result.into()))
    };
    assert!(entry("owner", "invitation", "made"));
    assert!(entry("Cloud", "invitation", "connected"));
    assert!(entry("Cloud", "invitation", "disconnected"));
    for file in std::fs::read_dir(server.store.dir()).unwrap() {
        let file = file.unwrap().path();
        // On Windows, nobody can read the locks while they are held.
        if file.extension().is_none_or(|end| end != "lock") {
            let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
            assert!(!text.contains(&code), "{}", file.display());
        }
    }
}

#[tokio::test]
async fn two_agents_at_once_cannot_share_an_invitation() {
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    for _ in 0..5 {
        let code = code(&server, Rights::ALL);
        let fields = with_code(&code);
        let all = tokio::join!(
            server.token(&fields),
            server.token(&fields),
            server.token(&fields),
            server.token(&fields)
        );
        let all = [all.0, all.1, all.2, all.3];
        let let_in = all.iter().filter(|(status, _)| *status == 200).count();
        assert_eq!(let_in, 1, "{:?}", all.map(|a| a.0));
    }
}

#[tokio::test]
async fn an_invitation_ends_and_gives_no_more_than_the_owner_chose() {
    let server = start(Fake::default()).await;
    let why = invite(&server.store, "Cloud", Rights::ALL).err().unwrap();
    assert!(why.to_string().contains("not running"), "{why}");
    let _serving = serving(&server, Trust::Nothing);
    let see = Rights::parse(Rights::READ).unwrap();

    let only = code(&server, see);
    // Asking for something else does not use it up.
    let more = [&with_code(&only)[..], &[("scope", Rights::CONTROL)]].concat();
    assert_eq!(server.token_error(&more).await, "invalid_grant");
    let unknown = [&with_code(&only)[..], &[("scope", "iphone.admin")]].concat();
    assert_eq!(server.token_error(&unknown).await, "invalid_scope");
    let (status, tokens) = server.token(&with_code(&only)).await;
    assert_eq!((status, &tokens["scope"]), (200, &json!(Rights::READ)));
    let access = tokens["access_token"].as_str();
    assert_eq!(server.refusal(access, "iphone_tap").await.0, 403);

    let late = code(&server, Rights::ALL);
    server.store.wait(state::INVITATION_LIFE);
    assert_eq!(server.token_error(&with_code(&late)).await, "invalid_grant");
    let ended = code(&server, Rights::ALL);
    server.store.update(state::State::disconnect_all).unwrap();
    for wrong in [&*ended, "", "x", &state::hash(&ended)] {
        assert_eq!(server.token_error(&with_code(wrong)).await, "invalid_grant");
    }
    let good = code(&server, Rights::ALL);
    for client in ["", "a b", "a\u{e9}", &"x".repeat(201)] {
        let fields = with(&with_code(&good), "client_id", Some(client));
        assert_eq!(server.token_error(&fields).await, "invalid_request");
    }
    assert_eq!(server.token(&with_code(&good)).await.0, 200);
}

#[tokio::test]
async fn an_app_with_its_own_login_takes_an_invitation_on_its_page() {
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    let client = server.register("Agent").await;
    let (page, _) = server.page(&client, &[]).await;
    let address = server.url("/authorize/invitation");
    let form = http().get(&address).query(&[("page", &page)]).send();
    let form = form.await.unwrap();
    assert_eq!(form.status(), 200);
    let policy = form.headers()["Content-Security-Policy"].to_str().unwrap();
    assert!(
        policy.contains("form-action 'self' http://127.0.0.1"),
        "{policy}"
    );
    let form = form.text().await.unwrap();
    assert!(!form.contains("refresh"), "it would empty the field");
    for shown in [
        "127.0.0.1",
        "tap, scroll, type",
        "opened this page yourself",
    ] {
        assert!(form.contains(shown), "{shown}: {form}");
    }
    let send = async |page: &str, code: &str| {
        let fields = [("page", page), ("invitation", code)];
        let request = http().post(&address).form(&fields);
        let request = request.header("Origin", &server.site.0);
        request.send().await.unwrap()
    };
    let wrong = send(&page, "wrong").await;
    assert_eq!(wrong.status(), 400);
    assert!(wrong.text().await.unwrap().contains("Not accepted"));

    let see = Rights::parse(Rights::READ).unwrap();
    let code = code(&server, see);
    assert_eq!(send("other", &code).await.status(), 400);
    let good = send(&page, &format!(" {code}\n")).await;
    assert_eq!(good.status(), 303);
    let next = good.headers()["Location"].to_str().unwrap();
    assert_eq!(next, format!("/authorize/wait?page={page}"));
    let back = returned(&server.wait(&page).await);
    let (status, tokens) = server.token(&exchange(&client, &back["code"])).await;
    assert_eq!((status, &tokens["scope"]), (200, &json!(Rights::READ)));

    let names = || {
        let connections = server.store.read().unwrap().connections;
        connections
            .into_values()
            .map(|c| c.name)
            .collect::<Vec<_>>()
    };
    assert!(names().contains(&"Cloud".into()), "{:?}", names());

    // It was used, whichever way comes next.
    assert_eq!(server.token_error(&with_code(&code)).await, "invalid_grant");
    assert!(!names().contains(&"Cloud".into()), "{:?}", names());
    let (page, _) = server.page(&client, &[]).await;
    assert_eq!(send(&page, &code).await.status(), 400);
    assert_eq!(server.wait(&page).await.status(), 200, "still asks");
    let log = logged(&server.store);
    assert!(log.contains(&("Cloud".into(), "invitation".into(), "used".into())));
}

#[tokio::test]
async fn the_setup_invites_to_a_server_that_runs_already() {
    let server = start(Fake::default()).await;
    let store = &server.store;
    let pairing = crate::identity::tests::pairing();
    let file = store.dir().join("iphone.plist");
    crate::cli::saved::write_private(&file, &pairing.to_bytes()).unwrap();
    let iphone = Address::new("100.64.0.1".parse().unwrap(), 1, &file).unwrap();
    iphone.save(store.dir()).unwrap();

    let _serving = serving(&server, Trust::Nothing);
    let store = &server.store;
    assert!(matches!(running(store).unwrap(), Running::ForAnother));
    let sites = std::slice::from_ref(&server.site);
    let (place, none) = (Err("none".into()), Err("none".into()));
    store.update(|s| s.serves(&pairing.iphone())).unwrap();
    note(store, sites, Trust::Nothing, &pairing.iphone(), place, none).unwrap();
    assert!(matches!(running(store).unwrap(), Running::Yes));
    is_ready(store).await.unwrap();
}

/// The app has not picked up its tokens yet.
#[tokio::test]
async fn an_invitation_that_comes_back_ends_a_login_that_is_going_on() {
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    let client = server.register("Agent").await;
    let (page, _) = server.page(&client, &[]).await;
    let code = code(&server, Rights::ALL);
    let fields = [("page", &page), ("invitation", &code)];
    let sent = http().post(server.url("/authorize/invitation"));
    let sent = sent.header("Origin", &server.site.0).form(&fields).send();
    assert_eq!(sent.await.unwrap().status(), 303);
    let back = returned(&server.wait(&page).await);
    assert_eq!(server.token_error(&with_code(&code)).await, "invalid_grant");
    let exchange = exchange(&client, &back["code"]);
    assert_eq!(server.token_error(&exchange).await, "invalid_grant");
}

#[tokio::test]
async fn an_invitation_that_comes_back_many_times_is_told_once() {
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    let code = code(&server, Rights::ALL);
    assert_eq!(server.token(&with_code(&code)).await.0, 200);
    let mut told = server.feed.listen();
    for _ in 0..4 {
        assert_eq!(server.token(&with_code(&code)).await.0, 400);
    }
    assert_eq!(told.try_recv().unwrap().kind, Notable::Reused);
    assert!(told.try_recv().is_err());
    let log = logged(&server.store);
    let times = |result: &str| log.iter().filter(|(_, _, r)| r == result).count();
    assert_eq!((times("disconnected"), times("came_again")), (1, 1));
}

/// Its output goes to a pipe that nobody reads any more.
#[cfg(unix)]
#[tokio::test]
#[ignore = "the next one runs it as a program"]
async fn is_a_server_without_a_reader() {
    use std::os::fd::AsRawFd;
    let server = start(Fake::default()).await;
    let _serving = serving(&server, Trust::Nothing);
    let code = code(&server, Rights::ALL);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    for output in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: both are open, and nothing else owns the standard ones.
        unsafe { libc::dup2(writer.as_raw_fd(), output) };
    }
    let first = server.token(&with_code(&code)).await;
    let second = server.token(&with_code(&code)).await;
    // The test itself could not say how it went.
    std::process::exit(if (first.0, second.0) == (200, 400) {
        42
    } else {
        1
    });
}

#[cfg(unix)]
#[test]
fn agents_get_in_when_nobody_reads_what_the_server_says() {
    let ended = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["serve::tests::invite::is_a_server_without_a_reader"])
        .args(["--exact", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    assert_eq!(ended.status.code(), Some(42), "{ended:?}");
}

/// The names of the server that runs, whatever the owner says or the file still has.
#[test]
fn a_new_certificate_keeps_the_names_of_the_running_server() {
    let own = "my-mac.example.com";
    let store = temporary();
    certificate::replace(&store, vec![own.into()]).unwrap();
    let sites = sites(
        "100.64.0.1:7717".parse().unwrap(),
        &[own.into()],
        Trust::Own,
    )
    .unwrap();
    let running = handover::serve(&store).unwrap();
    note(
        &store,
        &sites,
        Trust::Own,
        "one",
        Err("none".into()),
        Err("none".into()),
    )
    .unwrap();
    let before = certificate::public(&store).unwrap().pem;
    let refused = certificate::replace(&store, vec!["other.example.com".into()]).unwrap_err();
    assert!(refused.to_string().contains(own), "{refused}");
    assert_eq!(certificate::public(&store).unwrap().pem, before);

    std::fs::write(store.dir().join("certificate.json"), "damaged").unwrap();
    certificate::replace(&store, Vec::new()).unwrap();
    let ip = "100.64.0.1".parse().unwrap();
    certificate::config(&store, ip, vec![own.into()]).unwrap();

    // Another address that the owner added is one of them, unlike the server's own.
    let address = "100.64.0.1:7717".parse().unwrap();
    let with = super::sites(address, &["100.64.0.7".into()], Trust::Own).unwrap();
    let none = "none".to_owned();
    note(
        &store,
        &with,
        Trust::Own,
        "one",
        Err(none.clone()),
        Err(none),
    )
    .unwrap();
    let refused = certificate::replace(&store, vec![own.into()]).unwrap_err();
    assert!(refused.to_string().contains("100.64.0.7"), "{refused}");
    drop(running);
    certificate::replace(&store, vec!["other.example.com".into()]).unwrap();
}

// --- HTTPS -------------------------------------------------------------------

/// Like the real server: an own certificate for its address and a name.
async fn start_own() -> Server {
    let phone = Fake::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let store = temporary();
    let sites = sites(address, &[NAME.into()], Trust::Own).unwrap();
    let tls = certificate::config(&store, address.ip(), vec![NAME.into()]).unwrap();
    let site = sites[0].clone();
    assert_eq!(site.0, format!("https://{address}"));
    let (id, tokens) = connect(&store, Rights::ALL, &site.resource());
    let desk = desk_for(&phone, store.clone());
    let stop = CancellationToken::new();
    let feed = Feed::new(store.dir(), stop.clone()).that_knows_all();
    let voice = Voice::new(store.clone(), None, feed.clone(), stop.clone());
    let (runs, asked) = (store.dir().into(), voice.clone());
    let app = app(sites, desk, store.clone(), feed.clone(), runs, asked);
    let allow = tailnet::allow;
    let listener = TailnetOnly {
        listener,
        allow,
        only: None,
    };
    let done = connections::serve(listener, Some(tls), app, stop.clone());
    Server {
        site,
        address,
        phone,
        store,
        feed,
        voice,
        id,
        tokens,
        stop,
        done: tokio::spawn(done),
    }
}

/// An agent that trusts this certificate and nothing else.
fn trusting(pem: Option<&str>, address: SocketAddr) -> reqwest::Client {
    agent(pem, address).build().unwrap()
}

fn agent(pem: Option<&str>, address: SocketAddr) -> reqwest::ClientBuilder {
    let mut client = reqwest::Client::builder()
        .no_proxy()
        .tls_built_in_root_certs(false)
        .resolve(NAME, address);
    if let Some(pem) = pem {
        client =
            client.add_root_certificate(reqwest::Certificate::from_pem(pem.as_bytes()).unwrap());
    }
    client
}

/// The same invitation works behind CONNECT. A client without the private
/// certificate cannot send its code, so the invitation is still good afterwards.
#[tokio::test]
async fn behind_an_http_proxy_the_agent_still_needs_the_certificate() {
    let server = start_own().await;
    let _serving = serving(&server, Trust::Own);
    let code = code(&server, Rights::ALL);
    let pem = certificate::public(&server.store).unwrap().pem;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let address = server.address;
    let tunnel = async || {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            assert!(header.len() < 8192);
            header.push(client.read_u8().await.unwrap());
        }
        let header = String::from_utf8(header).unwrap();
        assert!(header.starts_with(&format!("CONNECT {address} HTTP/1.1\r\n")));
        assert!(!header.contains(&code) && !header.to_ascii_lowercase().contains("authorization"));
        let mut host = TcpStream::connect(address).await.unwrap();
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut client, &mut host).await;
    };
    let login = async |trust| {
        let client = agent(trust, address)
            .proxy(reqwest::Proxy::https(&proxy).unwrap())
            .build()
            .unwrap();
        let reply = client
            .post(server.url("/token"))
            .form(&with_code(&code))
            .send()
            .await?;
        Ok::<_, reqwest::Error>(reply.status())
    };
    let run = async {
        let ((), refused) = tokio::join!(tunnel(), login(None));
        assert!(refused.unwrap_err().is_connect());
        let ((), accepted) = tokio::join!(tunnel(), login(Some(&pem)));
        assert_eq!(accepted.unwrap(), 200);
    };
    timeout(Duration::from_secs(10), run).await.unwrap();
    server.stop.cancel();
    server.done.await.unwrap();
}

#[tokio::test]
async fn only_an_agent_with_the_certificate_connects_and_a_new_one_needs_a_new_invitation() {
    let server = start_own().await;
    let before = certificate::public(&server.store).unwrap().pem;
    let known = trusting(Some(&before), server.address);
    let metadata = "/.well-known/oauth-authorization-server";
    let named = format!("https://{NAME}:{}{metadata}", server.address.port());
    for url in [&server.url(metadata), &named] {
        assert_eq!(known.get(url).send().await.unwrap().status(), 200, "{url}");
        let stranger = trusting(None, server.address).get(url).send().await;
        assert!(stranger.unwrap_err().is_connect());
    }
    let elsewhere = temporary();
    certificate::replace(&elsewhere, Vec::new()).unwrap();
    let other = certificate::public(&elsewhere).unwrap().pem;
    let other = trusting(Some(&other), server.address);
    assert!(other.get(server.url(metadata)).send().await.is_err());

    certificate::replace(&server.store, Vec::new()).unwrap();
    // A new connection, as after a while without requests.
    let known = trusting(Some(&before), server.address);
    let refused = known.get(server.url(metadata)).send().await;
    assert!(refused.unwrap_err().is_connect());
    let after = certificate::public(&server.store).unwrap().pem;
    let again = trusting(Some(&after), server.address);
    let looked = again.post(server.site.resource());
    let looked = looked.bearer_auth(&server.tokens.access).send().await;
    assert_eq!(looked.unwrap().status(), 401, "every login ended");
    server.stop.cancel();
    server.done.await.unwrap();
}

#[cfg(unix)]
fn is_there(program: &str) -> bool {
    std::process::Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs what an agent would, in its own folder.
#[cfg(unix)]
async fn run(folder: &std::path::Path, program: &str, script: &str) -> (bool, String) {
    let mut command = std::process::Command::new(program);
    command
        .args(["-c", script])
        .current_dir(folder)
        .env("NO_PROXY", "*")
        .env("TMPDIR", folder);
    let done = tokio::task::spawn_blocking(move || command.output());
    let done = done.await.unwrap().unwrap();
    let said = [done.stdout, done.stderr].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    (done.status.success(), said)
}

/// Exactly what the text says, with curl.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_gets_in_with_nothing_but_the_text() {
    if !is_there("curl") {
        return;
    }
    let server = start_own().await;
    let _serving = serving(&server, Trust::Own);
    let text = invite(&server.store, "Cloud", Rights::ALL).unwrap().text;
    let folder = temporary();
    let folder = folder.dir();
    let pem = text.find("-----BEGIN CERTIFICATE").unwrap();
    std::fs::write(folder.join("ohand-ca.pem"), &text[pem..]).unwrap();
    let from = text.find("(umask").unwrap();
    let login = &text[from..from + text[from..].find("\n)").unwrap() + 2];
    let (_, said) = run(folder, "sh", login).await;
    let file = said.trim().strip_prefix("200 ").expect(&said);
    let login = std::fs::read(file).unwrap();
    std::fs::remove_dir_all(std::path::Path::new(file).parent().unwrap()).unwrap();
    let login: Value = serde_json::from_slice(&login).unwrap();
    let access = login["access_token"].as_str();
    let trusted = trusting(Some(&text[pem..]), server.address);
    let looked = trusted.post(server.site.resource());
    let looked = looked.bearer_auth(access.unwrap()).send().await;
    assert_ne!(looked.unwrap().status(), 401);

    // Without the certificate, curl sends nothing.
    let bare = format!("curl -sS {}/token", server.site.0);
    let (went_well, said) = run(folder, "sh", &bare).await;
    assert!(!went_well && said.contains("certificate"), "{said}");
}

/// Newer versions of Python turn on the strict checks by themselves.
#[cfg(unix)]
#[tokio::test]
async fn python_accepts_the_certificate_with_its_strictest_checks() {
    if !is_there("python3") {
        return;
    }
    let server = start_own().await;
    let folder = temporary();
    let pem = certificate::public(&server.store).unwrap().pem;
    std::fs::write(folder.dir().join("ohand-ca.pem"), pem).unwrap();
    let look = |trust: &str| {
        format!(
            "import ssl, urllib.request as r\n\
             c = ssl.create_default_context({trust})\n\
             c.verify_flags |= ssl.VERIFY_X509_STRICT\n\
             o = r.build_opener(r.ProxyHandler({{}}), r.HTTPSHandler(context=c))\n\
             print(o.open('{}').status)",
            server.url("/.well-known/oauth-authorization-server")
        )
    };
    let (_, said) = run(folder.dir(), "python3", &look("cafile='ohand-ca.pem'")).await;
    assert_eq!(said.trim(), "200");
    let (went_well, said) = run(folder.dir(), "python3", &look("")).await;
    assert!(
        !went_well && said.contains("CERTIFICATE_VERIFY_FAILED"),
        "{said}"
    );
}
