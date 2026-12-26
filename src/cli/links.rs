//! Presets that open an app with an address: a page in Safari or a search in Maps. They
//! press nothing, so there is no place to measure and no button to know.
//!
//! What they are given can be private, so no error repeats it.

use url::Url;

use super::answer::Request;
use crate::phone::{Error, Result};

/// Longer ones are no address that somebody types.
const LONGEST: usize = 2000;
/// The same with every letter written as `%EA%B0%95`.
const MOST: usize = 3 * LONGEST + 100;
const SEARCH: &str = "https://maps.apple.com/";

type Make = fn(&str) -> Result<Url>;
/// Whether an address is one that this preset makes.
type IsOurs = fn(&Url) -> bool;

pub struct Link {
    pub name: &'static str,
    pub about: &'static str,
    app: &'static str,
    /// What it is given, and how that becomes an address.
    value: Option<(&'static str, Make, IsOurs)>,
}

pub const ALL: [Link; 3] = [
    Link {
        name: "web",
        about: "Open a web page in Safari, such as example.com",
        app: "com.apple.mobilesafari",
        value: Some(("address", page, is_web)),
    },
    Link {
        name: "maps",
        about: "Search in Apple Maps, such as \"coffee\" or a street",
        app: "com.apple.Maps",
        value: Some(("search", search, is_search)),
    },
    Link {
        name: "weather",
        about: "Open the Weather app",
        app: "com.apple.weather",
        value: None,
    },
];

pub fn find(name: &str) -> Option<&'static Link> {
    let name = super::alias::plain(name);
    ALL.iter().find(|link| link.name == name)
}

fn invalid<T>(why: &str) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

fn page(text: &str) -> Result<Url> {
    const WRONG: &str = "give the address of a web page, such as example.com";
    let text = text.trim();
    if text.len() > LONGEST || text.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return invalid(WRONG);
    }
    let is_whole = text.contains("://");
    let whole = match is_whole {
        true => text.to_owned(),
        false => format!("https://{text}"),
    };
    let Some(url) = Url::parse(&whole).ok().filter(is_web) else {
        return invalid(WRONG);
    };
    // One word is more likely something to search for.
    if !is_whole && !url.host_str().is_some_and(|host| host.contains('.')) {
        return invalid(WRONG);
    }
    checked(url)
}

fn checked(url: Url) -> Result<Url> {
    if !url.username().is_empty() || url.password().is_some() {
        return invalid("an address with a user name or password is not opened");
    }
    Ok(url)
}

/// The same rules for an app and an address that come with a request, whoever wrote that.
pub fn read(app: &str, text: &str) -> Result<Url> {
    let of_app = ALL.iter().filter(|link| link.app.eq_ignore_ascii_case(app));
    let Some((.., is_ours)) = of_app.filter_map(|link| link.value).next() else {
        return invalid("no preset gives this app an address");
    };
    match Url::parse(text).ok().filter(is_web).filter(is_ours) {
        Some(url) if text.len() <= MOST => checked(url),
        _ => invalid("no preset gives this app such an address"),
    }
}

fn search(text: &str) -> Result<Url> {
    let text = text.trim();
    if text.is_empty() || text.len() > LONGEST || text.contains(char::is_control) {
        return invalid("give what to search for in Maps, on one line");
    }
    Url::parse_with_params(SEARCH, [("q", text)]).map_err(|e| Error::Invalid(e.to_string()))
}

fn is_search(url: &Url) -> bool {
    let wanted = url.query_pairs().next();
    wanted.is_some_and(|(_, wanted)| search(&wanted).is_ok_and(|made| made == *url))
}

/// Other kinds of address can start something in an app.
pub fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.has_host()
}

impl Link {
    pub fn request(&self, values: &[String], show: bool) -> Result<Request> {
        let app = self.app.to_owned();
        match (self.value, values) {
            (None, []) => Ok(Request::Open { app, show }),
            (Some((_, make, _)), [value]) => Ok(Request::Link {
                app,
                url: make(value)?.into(),
                show,
            }),
            (None, _) => invalid("this preset takes no values"),
            (Some((name, ..)), _) => Err(Error::Invalid(format!("this preset needs: {name}"))),
        }
    }

    pub fn describe(&self) -> String {
        let value = self.value.map_or(String::new(), |(name, ..)| {
            format!("value {name}: a text, given to the app as an address\n")
        });
        format!(
            "{}\napp: {}\n{value}It opens the app and presses nothing.",
            self.about, self.app
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(name: &str, value: &str) -> Result<String> {
        match find(name).unwrap().request(&[value.into()], false)? {
            Request::Link { url, .. } => Ok(url),
            _ => panic!("it opens no address"),
        }
    }

    #[test]
    fn opens_only_pages() {
        for (typed, opened) in [
            ("example.com", "https://example.com/"),
            (" example.com/a?b=c#d ", "https://example.com/a?b=c#d"),
            ("http://localhost:3000/x", "http://localhost:3000/x"),
            ("Example.com:8443", "https://example.com:8443/"),
        ] {
            assert_eq!(url("web", typed).unwrap(), opened);
        }
        for wrong in [
            "",
            "coffee",
            "two words.com",
            "a.com\nb.com",
            "javascript:alert(1)",
            "tel://123",
            "file:///etc/hosts",
            "shortcuts://run-shortcut?name=x",
            "https://",
            "https://secret:secret@example.com",
            "secret@example.com",
        ] {
            let why = url("web", wrong).unwrap_err().to_string();
            assert!(!why.contains("secret"), "{why}");
        }
        assert!(url("web", &format!("example.com/{}", "a".repeat(LONGEST))).is_err());
    }

    #[test]
    fn a_search_cannot_become_another_address() {
        assert_eq!(
            url("maps", "강남역 카페").unwrap(),
            "https://maps.apple.com/?q=%EA%B0%95%EB%82%A8%EC%97%AD+%EC%B9%B4%ED%8E%98"
        );
        let odd = Url::parse(&url("maps", "a&daddr=home#x/../y").unwrap()).unwrap();
        let pairs: Vec<_> = odd.query_pairs().collect();
        assert_eq!(pairs, [("q".into(), "a&daddr=home#x/../y".into())]);
        assert_eq!((odd.path(), odd.fragment()), ("/", None));
        assert!(url("maps", " ").is_err());
        assert!(url("maps", "a\nb").is_err());
    }

    #[test]
    fn checks_the_app_of_a_link_on_both_sides() {
        const SAFARI: &str = "com.apple.mobilesafari";
        const MAPS: &str = "com.apple.Maps";
        for (name, app, value) in [
            ("web", SAFARI, "example.com/a?b=c#d"),
            ("web", SAFARI, "http://localhost:3000/x"),
            ("maps", MAPS, "강남역 카페"),
            ("maps", MAPS, "a&daddr=home#x/../y"),
        ] {
            let made = url(name, value).unwrap();
            assert_eq!(read(app, &made).unwrap().as_str(), made);
        }
        let search = url("maps", "coffee").unwrap();
        for (app, address) in [
            ("com.example.notes", "https://example.com/"),
            ("com.apple.weather", "https://example.com/"),
            (MAPS, "https://example.com/?q=coffee"),
            (MAPS, "https://maps.apple.com/?daddr=home"),
            (MAPS, &format!("{search}&daddr=home")),
            (SAFARI, "tel://123"),
        ] {
            assert!(read(app, address).is_err(), "{app} {address}");
        }
    }

    #[test]
    fn says_what_it_needs() {
        let request = |name: &str, values: &[String]| {
            let made = find(name).unwrap().request(values, true);
            made.map(|_| ()).map_err(|e| e.to_string())
        };
        assert!(request("weather", &[]).is_ok());
        assert!(request("weather", &["x".into()]).is_err());
        assert!(request("web", &[]).unwrap_err().contains("address"));
        assert!(find("Web").is_some());
        assert!(find("calc").is_none());
    }
}
