//! Which links an agent may have opened, and in which app.
//!
//! The command line, the MCP server and their batches all ask [`check`], so the rules are
//! the same everywhere. The app is always named: iOS is never left to choose one.
//!
//! A link can hold something private, so neither an error nor `Debug` has more of it than
//! the scheme.

use std::{collections::BTreeSet, fmt};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{network::hide::decoded, serve::state::is_bundle_id, vault::is_browser};

pub mod saved;

const LONGEST: usize = 2000;
const LONGEST_SCHEME: usize = 40;
const MAPS: &str = "com.apple.Maps";

/// These start something by themselves: a call, a message, a payment, a shortcut, an
/// installation, a sign-in or a change of a setting. Not even the owner can allow them here.
const NEVER: &[&str] = &[
    // Calls and messages
    "tel",
    "telprompt",
    "facetime",
    "facetime-audio",
    "facetime-group",
    "sms",
    "mms",
    "im",
    "imessage",
    "messages",
    "mailto",
    "message",
    "callto",
    "sip",
    "sips",
    "skype",
    // Money and passes
    "wallet",
    "shoebox",
    "alipay",
    "alipays",
    "bitcoin",
    "bitcoincash",
    "cashapp",
    "ethereum",
    "gpay",
    "kakaopay",
    "lightning",
    "litecoin",
    "monero",
    "paypal",
    "phonepe",
    "supertoss",
    "upi",
    "venmo",
    // Subscribing to a calendar
    "webcal",
    "webcals",
    // Shortcuts
    "shortcuts",
    "shortcuts-production",
    "workflow",
    // Settings
    "prefs",
    "app-prefs",
    "app-settings",
    "settings-navigation",
    // Installing
    "itms",
    "itmss",
    "itms-apps",
    "itms-appss",
    "itms-beta",
    "itms-services",
    "itms-appinstaller",
    "macappstore",
    "macappstores",
    // Signing in
    "otpauth",
    "otpauth-migration",
    "apple-otpauth",
    "fido",
    "fbauth",
    "fbauth2",
    "kakaokompassauth",
    // What a file or a script could do is not decided by its scheme
    "ws",
    "wss",
    "file",
    "data",
    "blob",
    "about",
    "javascript",
];

/// Every scheme that begins like this. They call, install or run a shortcut.
const NEVER_STARTS: &[&str] = &["facetime", "itms", "macappstore", "shortcuts"];

/// Web addresses, and what has a browser open one.
const WEB: &[&str] = &[
    "http",
    "https",
    "brave",
    "ddgquicklink",
    "firefox",
    "firefox-focus",
    "googlechrome",
    "googlechromes",
    "googlechrome-x-callback",
    "microsoft-edge",
    "microsoft-edge-http",
    "microsoft-edge-https",
    "opera-http",
    "opera-https",
    "touch-http",
    "touch-https",
    "x-safari-http",
    "x-safari-https",
    "x-web-search",
];

/// Whatever the scheme is, links do not go to these apps.
const NEVER_TO: &[&str] = &[
    "com.apple.mobilephone",
    "com.apple.facetime",
    "com.apple.MobileSMS",
    "com.apple.mobilemail",
    "com.apple.Passbook",
    "com.apple.shortcuts",
    "com.apple.Preferences",
    "com.apple.AppStore",
    "com.apple.Passwords",
    "com.apple.TestFlight",
];

/// What an answer to a sign-in carries, without `-` and `_`. No list has them all.
const SIGN_IN: &[&str] = &[
    "apikey",
    "auth",
    "credential",
    "credentials",
    "pass",
    "pin",
    "pwd",
    "session",
    "sid",
    "signature",
    "code",
    "authcode",
    "authorizationcode",
    "logincode",
    "verificationcode",
    "jwt",
    "assertion",
    "otp",
    "password",
    "passwd",
    "secret",
    "clientsecret",
    "sessionid",
    "samlresponse",
    "ticket",
    "oauthverifier",
    // These name another link, which the app opens when it is done.
    "xsuccess",
    "xerror",
    "xcancel",
];

/// Parts of a path that something to sign in with follows.
const SIGN_IN_PATHS: &[&str] = &["auth", "login", "magic", "magiclink", "signin", "verify"];

/// These name what is opened when the app is done, also without `x-`.
const NEXT_LINK: &[&str] = &[
    "callback",
    "callbackurl",
    "cancel",
    "error",
    "redirect",
    "redirecturi",
    "redirecturl",
    "success",
];

/// An app and a scheme that the owner allows for it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allowed {
    pub app: String,
    pub scheme: String,
}

impl Allowed {
    /// Refuses what may not be allowed at all.
    pub fn new(app: &str, scheme: &str) -> Result<Self, Refused> {
        if !is_bundle_id(app) {
            return Err(Refused::App);
        }
        let scheme = scheme.trim_end_matches("://").trim_end_matches(':');
        let scheme = scheme.to_ascii_lowercase();
        let is_scheme = scheme.len() <= LONGEST_SCHEME
            && scheme.starts_with(|c: char| c.is_ascii_lowercase())
            && scheme.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.')
            });
        if !is_scheme {
            return Err(Refused::Scheme);
        }
        refuse_always(app, &scheme)?;
        Ok(Self {
            app: app.into(),
            scheme,
        })
    }

    /// Whether both allow the same. Capital letters make no other app.
    fn is(&self, other: &Self) -> bool {
        other.covers(&self.app, &self.scheme)
    }

    fn covers(&self, app: &str, scheme: &str) -> bool {
        self.app.eq_ignore_ascii_case(app) && self.scheme == scheme
    }
}

/// Why a link is not opened. It has no more of the link than the scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The app is not named by its bundle ID.
    App,
    /// It is not a link, or too long, or has characters that no link has.
    Link,
    /// That is no scheme.
    Scheme,
    /// It has a name or password, or looks like the answer to a sign-in.
    SignIn,
    /// It may start something by itself.
    Never(String),
    /// It is a web address, or for a browser.
    Web,
    /// The list of the owner cannot be read.
    Damaged,
    /// The owner has not allowed it for this app.
    NotAllowed { app: String, scheme: String },
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::App => f.write_str("a link needs the app's bundle ID, such as com.apple.Maps"),
            Self::Link => write!(
                f,
                "this is not a whole link, or it is longer than {LONGEST} bytes. Spaces have \
                 to be written as %20"
            ),
            Self::Scheme => write!(
                f,
                "a scheme is what is before the colon. It has at most {LONGEST_SCHEME} characters: \
                 letters, digits, and + - ."
            ),
            Self::SignIn => {
                f.write_str("a link that signs in, or has a user name or password, is never opened")
            }
            Self::Web => f.write_str(
                "addresses of web pages are never opened this way, and browsers get no link. \
                 Only a search in Maps works: https://maps.apple.com/?q=coffee",
            ),
            Self::Damaged => write!(
                f,
                "the list of allowed links is damaged or from another version, so no link is \
                 opened. The owner has to repair or delete {}",
                saved::FILE
            ),
            Self::Never(scheme) => write!(
                f,
                "{scheme} links are never opened in this app. They can start something by \
                 themselves"
            ),
            Self::NotAllowed { app, scheme } => write!(
                f,
                "{scheme} links are not allowed for {app}. Only the owner allows them, and answers \
                 a question at a terminal: ohand links allow {app} {scheme}"
            ),
        }
    }
}

impl std::error::Error for Refused {}

/// A link as an agent gave it. It is shown nowhere.
#[derive(Clone, PartialEq, Eq)]
pub struct Given(pub String);

impl fmt::Debug for Given {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a link")
    }
}

/// A link that may be opened in its app.
#[derive(Clone, PartialEq, Eq)]
pub struct Checked {
    link: String,
    scheme: String,
}

impl Checked {
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// The link itself, for the iPhone and nobody else.
    pub fn into_link(self) -> String {
        self.link
    }
}

impl fmt::Debug for Checked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Checked")
            .field("scheme", &self.scheme)
            .finish_non_exhaustive()
    }
}

/// Whether this link may be opened in this app. Protected apps are for the caller to refuse.
pub fn check(app: &str, link: &str, allowed: &BTreeSet<Allowed>) -> Result<Checked, Refused> {
    if !is_bundle_id(app) {
        return Err(Refused::App);
    }
    // The parser would quietly drop some of these, and what is sent would not be what
    // was checked.
    let is_odd = |c: char| c.is_whitespace() || c.is_control();
    if link.len() > LONGEST || link.contains(is_odd) {
        return Err(Refused::Link);
    }
    let url = Url::parse(link).map_err(|_| Refused::Link)?;
    // What goes out can be longer than what came.
    if url.as_str().len() > LONGEST {
        return Err(Refused::Link);
    }
    let scheme = url.scheme().to_owned();
    if scheme.len() > LONGEST_SCHEME {
        return Err(Refused::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refused::SignIn);
    }
    if !is_maps_search(app, &url) {
        refuse_always(app, &scheme)?;
        if signs_in(&url) {
            return Err(Refused::SignIn);
        }
        if !allowed.iter().any(|one| one.covers(app, &scheme)) {
            return Err(Refused::NotAllowed {
                app: app.into(),
                scheme,
            });
        }
    }
    Ok(Checked {
        link: url.into(),
        scheme,
    })
}

fn has(list: &[&str], text: &str) -> bool {
    list.iter().any(|one| one.eq_ignore_ascii_case(text))
}

/// What not even the owner can allow.
fn refuse_always(app: &str, scheme: &str) -> Result<(), Refused> {
    let starts = |start: &&str| {
        let begins = scheme.get(..start.len());
        begins.is_some_and(|begins| begins.eq_ignore_ascii_case(start))
    };
    if has(NEVER, scheme) || has(NEVER_TO, app) || NEVER_STARTS.iter().any(starts) {
        return Err(Refused::Never(scheme.into()));
    }
    if has(WEB, scheme) || is_browser(app) {
        return Err(Refused::Web);
    }
    Ok(())
}

/// The one kind that is allowed from the start. A route would be `daddr`, so only `q` is.
fn is_maps_search(app: &str, url: &Url) -> bool {
    app.eq_ignore_ascii_case(MAPS)
        && url.scheme() == "https"
        && url.host_str() == Some("maps.apple.com")
        && url.port().is_none()
        && url.path() == "/"
        && url.fragment().is_none()
        && matches!(
            url.query_pairs().collect::<Vec<_>>().as_slice(),
            [(name, value)] if name == "q" && !value.trim().is_empty()
        )
}

/// Whether it looks like the answer to a sign-in. Everything after the scheme counts, also
/// where a link does not usually have names, and also when it is written with `%`.
fn signs_in(url: &Url) -> bool {
    let link = url.as_str();
    let mut text = link[url.scheme().len() + 1..].to_ascii_lowercase();
    // Something decoded can be encoded once more, as a link inside a link is.
    for _ in 0..3 {
        if has_sign_in(&text) {
            return true;
        }
        let next = decoded(&text).to_ascii_lowercase();
        if next == text {
            return false;
        }
        text = next;
    }
    true
}

fn has_sign_in(text: &str) -> bool {
    let where_to = text.split(['?', '#']).next().unwrap_or_default();
    let places: Vec<_> = where_to.split(['/', '\\', ':']).collect();
    let leads = |two: &[&str]| {
        let (place, next) = (plain(two[0]), two[1]);
        let has_digit = next.contains(|c: char| c.is_ascii_digit());
        (has(SIGN_IN_PATHS, &place) && !next.is_empty()) || (place == "code" && has_digit)
    };
    // The second one tells an app to open another link when it is done.
    where_to.contains("oauth")
        || where_to.contains("x-callback-url")
        || places
            .iter()
            .any(|p| matches!(*p, "sso" | "saml" | "saml2"))
        || places.windows(2).any(leads)
        || text
            .split(['?', '#', '&', ';', '/', ',', '|', '{', '}'])
            .any(names_sign_in)
}

/// Whether this is a name with a value, as in `name=1`, `a[name]=1`, `a.name=1` or
/// `"name":1`, and the name or the value belongs to a sign-in.
fn names_sign_in(part: &str) -> bool {
    let is_quoted = |name: &str| name.trim_end().ends_with(['"', '\'']);
    let (names, value) = match (part.split_once('='), part.split_once(':')) {
        (_, Some((name, value))) if is_quoted(name) => (name, value),
        (Some(pair), _) => pair,
        _ => return false,
    };
    names.split(['[', ']', '.', '"', '\'']).any(|name| {
        let name = plain(name);
        let opens_next = has(NEXT_LINK, &name) && begins_a_link(value);
        opens_next || has(SIGN_IN, &name) || name.contains("token")
    })
}

/// A name as the lists here have it.
fn plain(name: &str) -> String {
    name.trim().replace(['-', '_', '+'], "")
}

fn begins_a_link(text: &str) -> bool {
    let scheme = text.split_once(':').map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| {
        let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
        scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(is_part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTES: &str = "com.example.notes";

    fn owner_allows(all: &[(&str, &str)]) -> BTreeSet<Allowed> {
        let all = all.iter().map(|(app, scheme)| Allowed::new(app, scheme));
        all.map(Result::unwrap).collect()
    }

    #[test]
    fn only_a_search_in_maps_is_allowed_from_the_start() {
        let none = BTreeSet::new();
        let maps = |link| check(MAPS, link, &none);
        let link = "https://maps.apple.com/?q=coffee%20shop";
        assert_eq!(maps(link).unwrap().into_link(), link);
        assert!(check("com.apple.maps", link, &none).is_ok());
        // Any words can be looked for.
        for words in [
            "code=1",
            "auth/1;pin=2",
            "callback=tel:1",
            "x-callback-url",
            "{\"code\":1}",
        ] {
            let link = Url::parse_with_params("https://maps.apple.com/", [("q", words)]).unwrap();
            assert!(check(MAPS, link.as_str(), &none).is_ok(), "{words}");
        }
        for other in [
            "https://maps.apple.com/?daddr=home",
            "https://maps.apple.com/?q=coffee&daddr=home",
            "https://maps.apple.com/?q=",
            "https://maps.apple.com/?q=a&q=b",
            "https://maps.apple.com/place?q=coffee",
            "https://maps.apple.com/?q=coffee#x",
            "https://maps.apple.com:444/?q=coffee",
            "https://maps.apple.com.example.com/?q=coffee",
            "http://maps.apple.com/?q=coffee",
        ] {
            assert_eq!(maps(other), Err(Refused::Web), "{other}");
        }
        assert_eq!(
            check("com.apple.mobilesafari", link, &none),
            Err(Refused::Web)
        );
        assert!(matches!(
            check(NOTES, "notes-example://new", &none),
            Err(Refused::NotAllowed { .. })
        ));
    }

    #[test]
    fn the_owner_allows_one_scheme_for_one_app() {
        let allowed = owner_allows(&[(NOTES, "Notes-Example://")]);
        let may = |app, link| check(app, link, &allowed).is_ok();
        assert!(may(NOTES, "notes-example://open?name=list"));
        assert!(may("com.example.Notes", "NOTES-EXAMPLE://open"));
        assert!(!may(NOTES, "other-example://open"));
        assert!(!may("com.example.other", "notes-example://open"));
        assert!(!may("Notes", "notes-example://open"));
    }

    #[test]
    fn what_starts_something_cannot_even_be_allowed() {
        let more = ["facetime-prompt", "itms-watch", "itms-books"];
        for scheme in NEVER.iter().chain(NEVER_STARTS).chain(WEB).chain(&more) {
            assert!(Allowed::new(NOTES, scheme).is_err(), "{scheme}");
            assert!(Allowed::new(NOTES, &scheme.to_uppercase()).is_err());
        }
        let browsers = ["com.apple.mobilesafari", "com.google.Chrome.ios"];
        for app in NEVER_TO.iter().chain(&browsers) {
            assert!(Allowed::new(app, "notes-example").is_err(), "{app}");
        }
        for wrong in ["", ":", "a b", "1a", "a/b", "한글", &"a".repeat(41)] {
            assert_eq!(Allowed::new(NOTES, wrong), Err(Refused::Scheme), "{wrong}");
        }
        // A rules file that somebody wrote by hand allows no more than that.
        let by_hand = BTreeSet::from([Allowed {
            app: NOTES.into(),
            scheme: "tel".into(),
        }]);
        assert!(check(NOTES, "tel:123", &by_hand).is_err());
    }

    #[test]
    fn a_link_that_signs_in_is_refused() {
        let allowed = owner_allows(&[(NOTES, "notes-example")]);
        for link in [
            "notes-example://back?code=1",
            "notes-example://back?Access_Token=1",
            "notes-example://back#access_token=1&x=2",
            "notes-example://back#/x?id_token=1",
            "notes-example://oauth2/back",
            "notes-example:/oauth/back",
            "notes-example://x-callback-url/new",
            "notes-example://me:secret@open",
            "notes-example://back#access_token=1&x=?",
            "notes-example://back#x=?&access_token=1",
            "notes-example://back?a=1;code=2",
            "notes-example://back?auth_code=1",
            "notes-example://back?authCode=1",
            "notes-example://back?jwt=1",
            "notes-example://back/code=1",
            "notes-example:back?code=1",
            "notes-example://back?acc%65ss_token=1",
            "notes-example://back?next=x%3Fcode%3D1",
            "notes-example://back?next=x%253Fcode%253D1",
            "notes-example://back?next=x%252525253Fcode%252525253D1",
            "notes-example://o%61uth/back",
            "notes-example://x-callback%2Durl/new",
            "notes-example://open?x-success=other-example:1",
            "notes-example://back?session=1",
            "notes-example://back?api-key=1",
            "notes-example://back?signature=1",
            "notes-example://back?auth[code]=1",
            "notes-example://back?user.code=1",
            "notes-example://back?data={\"a\":1,\"code\":\"1\"}",
            "notes-example://back?data=%7B%22code%22%3A%221%22%7D",
            "notes-example://back?a=1,code=2",
            "notes-example://back?a=1|code=2",
            "notes-example://auth/1",
            "notes-example://open/login/1",
            "notes-example://magic-link/1",
            "notes-example://verify/1",
            "notes-example://code/123456",
            "notes-example://open?callback=other-example:1",
            "notes-example://open?redirect_uri=https%3A%2F%2Fexample.com",
            "notes-example://open?success=tel:1",
            "notes-example://x-callback-url./new",
            "notes-example://a/x-callback-url%20/new",
        ] {
            assert_eq!(check(NOTES, link, &allowed), Err(Refused::SignIn), "{link}");
        }
        for link in [
            "notes-example://open?name=code",
            "notes-example://open?text=100%25",
            "notes-example://open/barcode?zip-code=1#top",
            "notes-example://login",
            "notes-example://code/new",
            "notes-example://open?time=10:30,11:00&success=1",
            "notes-example://open?url=https%3A%2F%2Fexample.com%2Fa",
            "notes-example://open?title=Orchard:%20pin%20the%20list",
        ] {
            assert!(check(NOTES, link, &allowed).is_ok(), "{link}");
        }
    }

    #[test]
    fn what_goes_out_is_what_was_checked() {
        let none = BTreeSet::new();
        let clean = "https://maps.apple.com/?q=coffee";
        for link in [
            "https://maps.apple.com/place/..?q=coffee",
            "https://maps.apple.com:443/?q=coffee",
            "https://@maps.apple.com/?q=coffee",
            "https:maps.apple.com?q=coffee",
            "HTTPS:\\\\MAPS.apple.com\\?q=coffee",
        ] {
            let checked = check(MAPS, link, &none).unwrap().into_link();
            assert_eq!(checked, clean, "{link}");
            // It is checked again right before it goes out.
            assert_eq!(check(MAPS, &checked, &none).unwrap().into_link(), clean);
        }
        // It would be longer than a link may be.
        let long = format!("{clean}{}", "가".repeat(LONGEST / 6));
        assert_eq!(check(MAPS, &long, &none), Err(Refused::Link));
    }

    #[test]
    fn a_refusal_repeats_no_long_scheme() {
        let link = format!("{}://open", "a".repeat(41));
        let refused = check(NOTES, &link, &BTreeSet::new()).unwrap_err();
        assert_eq!(refused, Refused::Scheme);
        assert!(!refused.to_string().contains("aaa"));
    }

    #[test]
    fn what_is_no_link_is_refused_and_not_repeated() {
        let allowed = owner_allows(&[(NOTES, "notes-example")]);
        let long = format!("notes-example://secret{}", "a".repeat(LONGEST));
        for link in [
            "",
            "secret",
            "notes-example://secret\n",
            "notes-example://sec\tret",
            "notes-example://a secret",
            "notes-example://secret\u{85}",
            &long,
        ] {
            let why = check(NOTES, link, &allowed).unwrap_err();
            assert_eq!(why, Refused::Link);
            assert!(!format!("{why} {why:?}").contains("secret"));
        }
        for link in [
            "notes-example://secret",
            "other-example://secret",
            "tel:secret",
        ] {
            let told = format!("{:?}", check(NOTES, link, &allowed));
            assert!(!told.contains("secret"), "{told}");
        }
    }
}
