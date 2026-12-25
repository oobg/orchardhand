//! The apps that ask for access: how they say who they are, and where they may
//! be sent back to. Everything here comes from strangers.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::cli::setup::words::Language;

/// The largest document the draft recommends to accept.
const MAX_DOCUMENT: usize = 5 * 1024;
const MAX_NAME: usize = 60;
const MAX_REDIRECTS: usize = 10;
const MAX_URI: usize = 1024;
/// For all redirect URIs of a registration together, because they are kept.
const MAX_REGISTRATION: usize = 2048;

#[derive(Debug, Clone, PartialEq)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
}

/// What an app says about itself, in a hosted document or when registering.
#[derive(Debug, Deserialize)]
pub struct Metadata {
    client_id: Option<String>,
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: Option<String>,
    client_secret: Option<serde_json::Value>,
    grant_types: Option<Vec<String>>,
    response_types: Option<Vec<String>>,
}

impl Metadata {
    fn check_grants(&self) -> Result<(), String> {
        let has = |list: &Option<Vec<String>>, word: &str| {
            list.as_ref().is_none_or(|l| l.iter().any(|w| w == word))
        };
        if has(&self.grant_types, "authorization_code") && has(&self.response_types, "code") {
            Ok(())
        } else {
            Err("only the authorization code grant is supported".into())
        }
    }

    /// For dynamic registration (RFC 7591): the name and the redirect URIs.
    /// Every client is registered as a public one, whatever it asked for.
    pub fn into_registration(self) -> Result<(String, Vec<String>), RegistrationError> {
        check_redirects(&self.redirect_uris).map_err(RegistrationError::Redirect)?;
        if self.redirect_uris.iter().map(String::len).sum::<usize>() > MAX_REGISTRATION {
            let why = "the redirect URIs are too long";
            return Err(RegistrationError::Redirect(why.into()));
        }
        self.check_grants().map_err(RegistrationError::Metadata)?;
        Ok((
            clean_name(self.client_name.as_deref().unwrap_or_default()),
            self.redirect_uris,
        ))
    }
}

pub enum RegistrationError {
    Redirect(String),
    Metadata(String),
}

/// Whether this client ID is the address of a Client ID Metadata Document.
pub fn is_document_url(client_id: &str) -> bool {
    client_id.starts_with("https://")
}

/// The rules of draft-ietf-oauth-client-id-metadata-document, section 3.
fn check_document_url(client_id: &str) -> Result<Url, String> {
    let url = Url::parse(client_id).map_err(|_| "the client ID is not a valid URL")?;
    let path = &client_id["https://".len()..];
    let path = path.find('/').map_or("", |start| &path[start..]);
    let dots = path.split(['/', '?']).any(|part| {
        matches!(
            part.to_ascii_lowercase().replace("%2e", ".").as_str(),
            "." | ".."
        )
    });
    if client_id.len() > MAX_URI
        || !is_plain(client_id)
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.path() == "/"
        || dots
    {
        return Err("the client ID is not an acceptable URL".into());
    }
    // Names go through `PublicOnly`; addresses would bypass it.
    if !matches!(url.host(), Some(url::Host::Domain(_))) {
        return Err("the client ID must use a domain name".into());
    }
    Ok(url)
}

/// Reads an app's document. Anyone can make this server send such a request, so
/// it goes to public addresses only, is small and short, and follows nothing.
pub async fn fetch(client_id: &str) -> Result<Client, String> {
    let url = check_document_url(client_id)?;
    let failed = |_| "could not read the app's client metadata document".to_owned();
    let http = reqwest::Client::builder()
        .https_only(true)
        .no_proxy() // a proxy would look the name up itself
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PublicOnly))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(failed)?;
    let request = http.get(url).header("Accept", "application/json");
    let mut response = request.send().await.map_err(failed)?;
    let kind = response.headers().get("Content-Type");
    let kind = kind.and_then(|v| v.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let json =
        kind == "application/json" || kind.starts_with("application/") && kind.ends_with("+json");
    if response.status() != 200 || !json {
        return Err("the app's client ID does not lead to a metadata document".into());
    }
    let mut document = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        document.extend_from_slice(&chunk);
        if document.len() > MAX_DOCUMENT {
            return Err("the app's client metadata document is too large".into());
        }
    }
    parse_document(client_id, &document)
}

fn parse_document(client_id: &str, document: &[u8]) -> Result<Client, String> {
    let metadata: Metadata = serde_json::from_slice(document)
        .map_err(|_| "the app's client metadata document is not valid")?;
    if metadata.client_id.as_deref() != Some(client_id) {
        return Err("the app's client metadata document belongs to another app".into());
    }
    let method = metadata.token_endpoint_auth_method.as_deref();
    if method.is_some_and(|method| method != "none") || metadata.client_secret.is_some() {
        return Err("only public clients (token_endpoint_auth_method none) are supported".into());
    }
    let Some(name) = &metadata.client_name else {
        return Err("the app's client metadata document has no name".into());
    };
    check_redirects(&metadata.redirect_uris)?;
    metadata.check_grants()?;
    Ok(Client {
        id: client_id.to_owned(),
        name: clean_name(name),
        redirect_uris: metadata.redirect_uris,
    })
}

/// Looks names up and refuses those that lead into a private network.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if found.is_empty() || !found.iter().all(|a| is_public(a.ip())) {
                return Err("not a public address".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Without the special-use ranges of
/// <https://www.iana.org/assignments/iana-ipv4-special-registry> and its IPv6
/// counterpart.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let special = match ip.octets() {
        [0 | 10 | 127, ..] | [224..=255, ..] => true,
        [100, b, ..] => (64..128).contains(&b),
        [169, 254, ..] | [192, 168, ..] => true,
        [172, b, ..] => (16..32).contains(&b),
        [192, 0, 0 | 2, _] | [192, 88, 99, _] => true,
        [198, 18 | 19, ..] | [198, 51, 100, _] | [203, 0, 113, _] => true,
        _ => false,
    };
    !special
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    let global = a & 0xe000 == 0x2000;
    let special = a == 0x2001 && (b < 0x200 || b == 0xdb8) // protocols, documentation
        || a == 0x2002 // 6to4 can wrap a private IPv4 address
        || a == 0x3fff && b < 0x1000;
    global && !special
}

fn check_redirects(uris: &[String]) -> Result<(), String> {
    if uris.is_empty() || uris.len() > MAX_REDIRECTS {
        return Err("between 1 and 10 redirect URIs are needed".into());
    }
    for uri in uris {
        parse_redirect(uri).ok_or(
            "every redirect URI must be https://, or http:// on this device (localhost, \
             127.0.0.1 or [::1]), without a fragment",
        )?;
    }
    Ok(())
}

/// MCP allows HTTPS and loopback redirects only.
fn parse_redirect(uri: &str) -> Option<Url> {
    let url = Url::parse(uri).ok()?;
    let acceptable = uri.len() <= MAX_URI
        && is_plain(uri)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && match url.scheme() {
            "https" => url.host().is_some(),
            "http" => is_loopback(&url),
            _ => false,
        };
    acceptable.then_some(url)
}

pub fn is_loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// No spaces, quotes or anything else that software reads in different ways.
fn is_plain(uri: &str) -> bool {
    uri.bytes().all(|b| {
        b.is_ascii_graphic() && !matches!(b, b'\\' | b'"' | b'\'' | b'<' | b'>' | b';' | b',')
    })
}

impl Client {
    /// The redirect URI must be exactly a registered one. Only on loopback may
    /// the port differ, because apps on this device get a free port each time
    /// (RFC 8252, section 7.3). That rule names IP addresses; `localhost` is
    /// included because current MCP clients register it without a port.
    pub fn redirect(&self, requested: &str) -> Option<Url> {
        let url = parse_redirect(requested)?;
        let without_port = |url: &Url| {
            let mut url = url.clone();
            is_loopback(&url).then(|| {
                let _ = url.set_port(None);
                url
            })
        };
        let registered = self.redirect_uris.iter().any(|uri| {
            uri == requested
                || Url::parse(uri).is_ok_and(|uri| {
                    uri.scheme() == "http"
                        && without_port(&uri).is_some()
                        && without_port(&uri) == without_port(&url)
                })
        });
        registered.then_some(url)
    }
}

/// What the owner should know before approving an app.
pub enum Warning {
    Unchecked,
    /// The access goes to a program on the device that opened the page.
    ToThatDevice,
    /// The app says it is from another website than this one, which gets the access.
    OtherSite(String),
}

impl Warning {
    pub fn told_in(&self, language: Language) -> String {
        match (self, language) {
            (Self::Unchecked, Language::English) => {
                "Nobody has checked the app's name. Any app can call itself this.".into()
            }
            (Self::Unchecked, Language::Korean) => {
                "앱 이름은 아무도 확인하지 않았습니다. 어떤 앱이든 이 이름을 쓸 수 있습니다.".into()
            }
            (Self::ToThatDevice, Language::English) => {
                "This gives access to a program on the device that opened the page. Continue only \
                 if you just started connecting there."
                    .into()
            }
            (Self::ToThatDevice, Language::Korean) => {
                "이 페이지를 연 기기에 있는 프로그램이 접근 권한을 받습니다. 방금 그 기기에서 직접 연결을 \
                 시작했을 때만 계속하세요."
                    .into()
            }
            (Self::OtherSite(site), Language::English) => {
                format!("The app's ID is on another website than {site}, which gets the access.")
            }
            (Self::OtherSite(site), Language::Korean) => format!(
                "접근 권한은 웹사이트 {site}에서 받지만, 앱 ID는 다른 웹사이트에 있습니다."
            ),
        }
    }
}

pub fn warnings(client_id: &str, redirect: &Url) -> Vec<Warning> {
    let mut warnings = vec![Warning::Unchecked];
    let returns_to = redirect.host_str().unwrap_or_default();
    if is_loopback(redirect) {
        warnings.push(Warning::ToThatDevice);
    } else {
        let described_at = Url::parse(client_id).ok();
        let described_at = described_at.as_ref().and_then(Url::host_str);
        if described_at.is_some_and(|host| host != returns_to) {
            warnings.push(Warning::OtherSite(returns_to.into()));
        }
    }
    warnings
}

/// Names are shown to the owner on a page and in a terminal. So nothing may stay
/// that moves the cursor or turns text around, and letters of scripts that look
/// like Latin ones become visible.
pub fn clean_name(name: &str) -> String {
    let invisible = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let known = |c: char| {
        matches!(c, ' '..='~')
            || matches!(c, '\u{c0}'..='\u{ff}') && c.is_alphabetic()
            || matches!(c, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fc}') // kana
            || matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}') // Han, Hangul
    };
    let name: String = name
        .chars()
        .filter(|c| !invisible(*c))
        .map(|c| if known(c) { c } else { '\u{fffd}' })
        .take(MAX_NAME)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "Unnamed app".into()
    } else if is_like_commands(name) {
        format!("Agent {name}")
    } else {
        name.into()
    }
}

/// The activity log calls the commands of the owner `commands`.
fn is_like_commands(name: &str) -> bool {
    let letters: String = name
        .to_lowercase()
        .chars()
        .nfd()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let letters = letters.replace('0', "o").replace("rn", "m");
    matches!(letters.as_str(), "command" | "commands")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(uris: &[&str]) -> Client {
        Client {
            id: "app".into(),
            name: "App".into(),
            redirect_uris: uris.iter().map(|u| (*u).into()).collect(),
        }
    }

    #[test]
    fn redirects_must_match_exactly() {
        let app = client(&["https://app.example/back?a=1"]);
        assert!(app.redirect("https://app.example/back?a=1").is_some());
        for wrong in [
            "https://app.example/back",
            "https://app.example/back?a=1&b=2",
            "https://app.example/back/?a=1",
            "https://app.example:443/back?a=1",
            "https://APP.example/back?a=1",
            "https://app.example:8443/back?a=1",
            "http://app.example/back?a=1",
            "https://app.example.evil.example/back?a=1",
            "https://app.example/back?a=1#x",
            "https://user@app.example/back?a=1",
            "",
        ] {
            assert!(app.redirect(wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn only_the_port_may_differ_on_loopback() {
        let app = client(&["http://127.0.0.1/back", "http://localhost/back"]);
        for ok in [
            "http://127.0.0.1/back",
            "http://127.0.0.1:50000/back",
            "http://localhost:50000/back",
        ] {
            assert!(app.redirect(ok).is_some(), "{ok}");
        }
        for wrong in [
            "http://127.0.0.1:50000/other",
            "http://127.0.0.1:50000/back?x=1",
            "http://[::1]:50000/back",
            "https://127.0.0.1:50000/back",
            "http://localhost.evil.example:50000/back",
            "http://127.0.0.2:50000/back",
        ] {
            assert!(app.redirect(wrong).is_none(), "{wrong}");
        }
        let web = client(&["https://localhost/back"]);
        assert!(web.redirect("https://localhost:50000/back").is_none());
    }

    #[test]
    fn unsafe_redirects_cannot_be_registered() {
        for uri in [
            "http://app.example/back",
            "http://192.168.0.2/back",
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "app.example:/back",
            "https://app.example/#x",
            "https://user:pass@app.example/",
            "https://app.example/\r\nX: y",
            "https://app.example/ ;",
            "/back",
        ] {
            assert!(check_redirects(&[uri.into()]).is_err(), "{uri}");
        }
        assert!(check_redirects(&[]).is_err());
        assert!(check_redirects(&vec!["https://a.example/".into(); 11]).is_err());
    }

    #[test]
    fn document_urls_are_strict() {
        assert!(check_document_url("https://app.example/client.json").is_ok());
        for url in [
            "https://app.example",
            "https://app.example/",
            "https://user@app.example/c",
            "https://app.example/c#x",
            "https://app.example/a/../c",
            "https://app.example/a/%2E%2e/c",
            "https://127.0.0.1/c",
            "https://2130706433/c",
            "https://[::1]/c",
            "https://100.64.0.1/c",
        ] {
            assert!(check_document_url(url).is_err(), "{url}");
        }
    }

    #[tokio::test]
    async fn documents_are_never_fetched_from_this_computer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("https://localhost:{port}/client.json");
        assert!(fetch(&url).await.is_err());
        let connected = tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
        assert!(connected.is_err());
    }

    #[test]
    fn private_addresses_are_recognized() {
        for ip in ["1.1.1.1", "100.63.0.1", "172.32.0.1", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.0.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001:db8::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_document_must_be_about_this_public_client() {
        const ID: &str = "https://app.example/client.json";
        let parse = |change: serde_json::Value| {
            let mut document = serde_json::json!({
                "client_id": ID,
                "client_name": "App",
                "redirect_uris": ["http://localhost/back"],
                "token_endpoint_auth_method": "none",
            });
            for (key, value) in change.as_object().unwrap() {
                document[key] = value.clone();
            }
            parse_document(ID, document.to_string().as_bytes())
        };
        assert_eq!(parse(serde_json::json!({})).unwrap().name, "App");
        for wrong in [
            serde_json::json!({ "client_id": "https://other.example/client.json" }),
            serde_json::json!({ "client_name": null }),
            serde_json::json!({ "redirect_uris": [] }),
            serde_json::json!({ "redirect_uris": ["http://app.example/"] }),
            serde_json::json!({ "token_endpoint_auth_method": "client_secret_basic" }),
            serde_json::json!({ "client_secret": "x" }),
            serde_json::json!({ "grant_types": ["client_credentials"] }),
        ] {
            assert!(parse(wrong.clone()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn names_cannot_play_tricks() {
        assert_eq!(clean_name("\u{1b}[2JGood\u{202e}\n app"), "[2JGood app");
        assert_eq!(clean_name("\u{200b} "), "Unnamed app");
        assert_eq!(clean_name(&"x".repeat(500)).len(), MAX_NAME);
        for name in ["Claude Code (v2)", "Café", "과수원 앱", "リンゴ", "苹果"] {
            assert_eq!(clean_name(name), name);
        }
        for name in [
            "commands",
            "Commands ",
            "c0mmand",
            "com-mands",
            "cömmands",
            "cornmands",
        ] {
            assert_eq!(clean_name(name), format!("Agent {}", name.trim()));
        }
        assert_eq!(clean_name("Command Center"), "Command Center");
        // Cyrillic а, Greek ο, a full-width letter and an unusual space.
        assert_eq!(clean_name("Cl\u{430}ude"), "Cl\u{fffd}ude");
        assert_eq!(clean_name("C\u{3bf}de"), "C\u{fffd}de");
        assert_eq!(clean_name("\u{ff21}pp\u{3000}x"), "\u{fffd}pp\u{fffd}x");
    }

    #[test]
    fn the_owner_is_warned_about_names_and_other_websites() {
        let warnings = |id: &str, to: &str| {
            let all = warnings(id, &Url::parse(to).unwrap());
            let told = all.iter().map(|w| w.told_in(Language::English));
            told.collect::<Vec<_>>()
        };
        let id = "https://app.example/client.json";
        assert_eq!(warnings(id, "https://app.example/back").len(), 1);
        assert_eq!(
            warnings("ohand-0123", "https://other.example/back").len(),
            1
        );
        let other = warnings(id, "https://other.example/back");
        assert!(other[0].contains("Nobody") && other[1].contains("another website"));
        let here = warnings(id, "http://127.0.0.1:50000/back");
        assert!(here[0].contains("Nobody") && here[1].contains("that opened the page"));
    }

    #[test]
    fn a_registration_has_a_size_limit() {
        let register = |count: usize| {
            let uri = format!("https://app.example/{}", "x".repeat(900));
            let json = serde_json::json!({ "redirect_uris": vec![uri; count] });
            serde_json::from_value::<Metadata>(json)
                .unwrap()
                .into_registration()
        };
        assert!(register(2).is_ok());
        assert!(register(3).is_err());
    }
}
