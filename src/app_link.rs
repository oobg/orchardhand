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

use crate::serve::state::is_bundle_id;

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
    // Money and passes
    "wallet",
    "shoebox",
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
    // What a page or a file could do is not decided by its scheme
    "http",
    "https",
    "ws",
    "wss",
    "file",
    "data",
    "blob",
    "about",
    "javascript",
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

/// What an answer to a sign-in carries.
const SIGN_IN: &[&str] = &[
    "code",
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "oauth_token",
    "oauth_verifier",
    "samlresponse",
    "ticket",
];

/// An app and a scheme that the owner allows for it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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
        if is_never(app, &scheme) {
            return Err(Refused::Never(scheme));
        }
        Ok(Self {
            app: app.into(),
            scheme,
        })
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
            Self::Scheme => f.write_str("give the scheme, which is what is before the colon"),
            Self::SignIn => {
                f.write_str("a link that signs in, or has a user name or password, is never opened")
            }
            Self::Never(scheme) if matches!(scheme.as_str(), "http" | "https") => f.write_str(
                "addresses of web pages are never opened this way, except a search in Maps: \
                 https://maps.apple.com/?q=coffee",
            ),
            Self::Never(scheme) => write!(
                f,
                "{scheme} links are never opened in this app. They can start something by \
                 themselves"
            ),
            Self::NotAllowed { app, scheme } => write!(
                f,
                "{scheme} links are not allowed for {app}. Only the owner allows them, in the \
                 terminal: ohand links allow {app} {scheme}"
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
    let scheme = url.scheme().to_owned();
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refused::SignIn);
    }
    if !is_maps_search(app, &url) {
        if is_never(app, &scheme) {
            return Err(Refused::Never(scheme));
        }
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

fn is_never(app: &str, scheme: &str) -> bool {
    has(NEVER, scheme) || has(NEVER_TO, app)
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

fn signs_in(url: &Url) -> bool {
    let fragment = url.fragment().unwrap_or_default();
    let fragment = fragment.rsplit('?').next().unwrap_or_default();
    let mut names = url
        .query_pairs()
        .chain(url::form_urlencoded::parse(fragment.as_bytes()))
        .map(|(name, _)| name);
    let where_to = format!("{}{}", url.host_str().unwrap_or_default(), url.path());
    let mut parts = where_to.split('/');
    names.any(|name| has(SIGN_IN, &name))
        || parts.any(|part| {
            let part = part.to_ascii_lowercase();
            // The second one tells an app to open another link when it is done.
            part.contains("oauth") || matches!(part.as_str(), "x-callback-url" | "sso" | "saml")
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
            assert!(matches!(maps(other), Err(Refused::Never(_))), "{other}");
        }
        assert!(matches!(
            check("com.apple.mobilesafari", link, &none),
            Err(Refused::Never(_))
        ));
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
        for scheme in NEVER {
            assert!(Allowed::new(NOTES, scheme).is_err(), "{scheme}");
            assert!(Allowed::new(NOTES, &scheme.to_uppercase()).is_err());
        }
        for app in NEVER_TO {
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
        ] {
            assert_eq!(check(NOTES, link, &allowed), Err(Refused::SignIn), "{link}");
        }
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
