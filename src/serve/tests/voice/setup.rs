//! The iPhone-only page, with a simulated owner and no system clipboard.

use base64::{Engine, prelude::BASE64_STANDARD};
use sha2::{Digest, Sha256};

use super::*;
use crate::serve::welcome::shortcut::link;

struct Page {
    server: Server,
    site: String,
    elsewhere: String,
}

impl Page {
    async fn new() -> Self {
        let server = start(Fake::default()).await;
        let me = server.address.ip();
        let mut door = Door::at(SocketAddr::new(me, 0), me, &[]).await.unwrap();
        let site = door.pages()[0].clone();
        let elsewhere = door.asking();
        door.voice = Some(server.voice.clone());
        tokio::spawn(door.serve(server.store.clone(), server.stop.clone()));
        server
            .store
            .update(|s| {
                s.serves("one");
                s.protect(shortcut::APP.into());
            })
            .unwrap();
        Self {
            server,
            site,
            elsewhere,
        }
    }

    /// Only the server answers. An answer from here could be replaced by its late one to
    /// an earlier take.
    async fn take(&self) {
        let store = &self.server.store;
        let count = handover::take(store).unwrap().count;
        timeout(Duration::from_secs(8), async {
            while handover::released(store, count) != Some(true) {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the server did not confirm that all input has stopped");
    }

    fn code(&self) -> String {
        let url = link(&self.server.store, "one", &self.site).unwrap();
        let url = Url::parse(&url).unwrap();
        assert_eq!(url.path(), "/ask-setup");
        assert!(url.query().is_none());
        let code = url.fragment().unwrap().to_owned();
        self.not_saved(&code);
        code
    }

    fn not_saved(&self, secret: &str) {
        for file in std::fs::read_dir(self.server.store.dir())
            .unwrap()
            .flatten()
        {
            let data = std::fs::read(file.path()).unwrap_or_default();
            assert!(!String::from_utf8_lossy(&data).contains(secret));
        }
    }

    async fn post(&self, step: &str, body: &str) -> reqwest::Response {
        http()
            .post(format!("{}/ask-setup/{step}", self.site))
            .header("Origin", &self.site)
            .body(body.to_owned())
            .send()
            .await
            .unwrap()
    }

    async fn prepare(&self, code: &str) -> String {
        let reply = self.post("prepare", code).await;
        assert_eq!(reply.status(), 200);
        assert_eq!(reply.headers()["Cache-Control"], "no-store");
        let key = reply.text().await.unwrap();
        self.not_saved(&key);
        key
    }
}

#[tokio::test]
async fn the_copy_button_is_labelled_and_uses_only_the_exact_scripts_and_styles() {
    let page = Page::new().await;
    page.take().await;
    let code = page.code();
    let key = page.prepare(&code).await;
    for (lang, label, done) in [
        ("en", "Copy shortcut address", "Address copied"),
        ("ko", "단축어 주소 복사하기", "주소를 복사했어요"),
    ] {
        let reply = http()
            .get(format!("{}/ask-setup", page.site))
            .header("Accept-Language", lang)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), 200);
        for (name, expected) in [
            ("Cache-Control", "no-store"),
            ("X-Frame-Options", "DENY"),
            ("X-Content-Type-Options", "nosniff"),
            ("Referrer-Policy", "same-origin"),
            ("Cross-Origin-Resource-Policy", "same-origin"),
        ] {
            assert_eq!(reply.headers()[name], expected);
        }
        let policy = reply.headers()["Content-Security-Policy"]
            .to_str()
            .unwrap()
            .to_owned();
        let html = reply.text().await.unwrap();
        let digest = |tag: &str| {
            let (_, body) = html.split_once(&format!("<{tag}>")).unwrap();
            let (body, _) = body.split_once(&format!("</{tag}>")).unwrap();
            BASE64_STANDARD.encode(Sha256::digest(body.replace("\r\n", "\n")))
        };
        assert_eq!(
            policy,
            format!(
                "default-src 'none'; style-src 'sha256-{}'; script-src 'sha256-{}'; connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
                digest("style"),
                digest("script")
            )
        );
        assert_eq!(html.matches("<button").count(), 1);
        assert!(html.contains(&format!("lang=\"{lang}\"")));
        assert!(html.contains(&format!("aria-label=\"{label}\"")));
        for part in [
            "role=\"status\"",
            "aria-live=\"polite\"",
            "aria-atomic=\"true\"",
            done,
            "data-retry=",
            "data-failed=",
            "history.replaceState",
            "document.execCommand(\"copy\")",
            "clipboardData.setData",
            "navigator.clipboard.writeText",
        ] {
            assert!(html.contains(part), "{part}");
        }
        for private in [&code, &key, &page.server.tokens.access, &page.site] {
            assert!(!html.contains(private) && !policy.contains(private));
        }
        for unsafe_part in [
            "<input",
            "<textarea",
            "innerHTML",
            "localStorage",
            "location.search",
            "console.",
        ] {
            assert!(!html.contains(unsafe_part));
        }
    }
}

#[tokio::test]
async fn only_the_iphone_and_its_own_page_can_use_the_one_time_setup() {
    let page = Page::new().await;
    let store = &page.server.store;
    assert!(link(store, "one", &page.site).is_err());
    page.take().await;
    let old = voice::turn_on(store).unwrap();
    let code = page.code();
    for path in ["/ask-setup", "/ask-setup/prepare", "/ask-setup/enable"] {
        for site in [&page.elsewhere, &page.server.site.0] {
            let response = http().get(format!("{site}{path}")).send().await.unwrap();
            assert_eq!(response.status(), 404);
        }
    }
    let mut other = Door::at(
        SocketAddr::new(page.server.address.ip(), 0),
        "100.64.0.9".parse().unwrap(),
        &[],
    )
    .await
    .unwrap();
    let other_url = format!("{}/ask-setup", other.pages()[0]);
    other.voice = Some(page.server.voice.clone());
    tokio::spawn(other.serve(store.clone(), page.server.stop.clone()));
    assert!(http().get(other_url).send().await.is_err());
    for step in ["prepare", "enable"] {
        let url = format!("{}/ask-setup/{step}", page.site);
        for header in [
            None,
            Some(("Origin", "null")),
            Some(("Origin", "http://foreign.example")),
            Some(("Host", "foreign.example")),
        ] {
            let mut req = http().post(&url).body(code.clone());
            if let Some((name, value)) = header {
                req = req.header(name, value);
            }
            assert_eq!(req.send().await.unwrap().status(), 403);
        }
    }
    assert_eq!(page.post("prepare", &old).await.status(), 403);
    let long = page.post("prepare", &"a".repeat(44)).await;
    assert_eq!(long.status(), 413);
    assert!(long.text().await.unwrap().is_empty());
    assert_eq!(page.post("enable", &code).await.status(), 403);
    let key = page.prepare(&code).await;
    assert_eq!(page.post("prepare", &code).await.status(), 403);
    assert!(!shortcut::is_key(store, voice::FILE, &key));
    assert!(shortcut::is_key(store, voice::FILE, &old));
    assert_eq!(page.post("enable", &code).await.status(), 403);
    let (a, b) = tokio::join!(page.post("enable", &key), page.post("enable", &key));
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [204, 403]);
    assert!(shortcut::is_key(store, voice::FILE, &key));
    assert!(!shortcut::is_key(store, voice::FILE, &old));
    assert!(store.read().unwrap().is_taken());
    handover::give(store).unwrap();
    let reply = http()
        .post(voice::address(&page.site, &key))
        .json(&json!({"text":"status"}))
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), 200);
    assert_eq!(reply.text().await.unwrap(), "Nothing is running.");
    for secret in [&key, &code, &old] {
        page.not_saved(secret);
    }
}

#[tokio::test]
async fn a_stale_copy_page_cannot_replace_or_revive_a_key() {
    let page = Page::new().await;
    let store = &page.server.store;
    page.take().await;
    for cause in [
        "timeout",
        "give",
        "take",
        "unprotected",
        "off",
        "on",
        "another phone",
    ] {
        let code = page.code();
        let key = page.prepare(&code).await;
        match cause {
            "timeout" => store.wait(121),
            "give" => {
                handover::give(store).unwrap();
            }
            "take" => page.take().await,
            "unprotected" => {
                store.update(|s| s.unprotect(shortcut::APP)).unwrap();
            }
            "off" => {
                voice::turn_off(store).unwrap();
            }
            "on" => {
                voice::turn_on(store).unwrap();
            }
            _ => {
                store.update(|s| s.serves("two")).unwrap();
            }
        }
        assert_eq!(page.post("enable", &key).await.status(), 403, "{cause}");
        assert!(!shortcut::is_key(store, voice::FILE, &key));
        store.update(|s| s.protect(shortcut::APP.into())).unwrap();
        page.take().await;
    }
}
