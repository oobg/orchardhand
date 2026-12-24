//! Takes the secrets out of what a page sent and received. This happens as soon
//! as something arrives, so nothing after this has them.

use std::{collections::HashMap, fmt::Write};

use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use crate::check::is_hidden;

/// Characters of an address, a title or a reason that are shown.
const LONGEST: usize = 500;
const MOST_LABELS: usize = 20_000;
/// Query values, path parts and the like in one address.
const MOST_PARTS: usize = 40;
/// Lines about one body.
const MOST_LINES: usize = 200;
/// Items of a list in a body.
const FIRST: usize = 3;
const DEEPEST: usize = 8;

/// The part of an address after one of these is a secret, however short.
const BEFORE_SECRETS: [&str; 16] = [
    "token",
    "tokens",
    "reset",
    "verify",
    "confirm",
    "invite",
    "invitation",
    "key",
    "password",
    "secret",
    "session",
    "magic",
    "otp",
    "code",
    "activate",
    "unsubscribe",
];

/// Headers whose values are shown. They say how something is sent, not who sent
/// it or what is in it. Of every other header only the name is shown. The length
/// is not harmless when a short form is sent.
const HARMLESS: [&str; 23] = [
    "accept",
    "accept-encoding",
    "accept-language",
    "accept-ranges",
    "access-control-allow-credentials",
    "access-control-allow-headers",
    "access-control-allow-methods",
    "age",
    "allow",
    "cache-control",
    "connection",
    "content-encoding",
    "content-language",
    "content-type",
    "cross-origin-opener-policy",
    "cross-origin-resource-policy",
    "date",
    "expires",
    "pragma",
    "retry-after",
    "strict-transport-security",
    "transfer-encoding",
    "vary",
];
/// Their values are addresses.
const ADDRESSES: [&str; 5] = [
    "access-control-allow-origin",
    "content-location",
    "location",
    "origin",
    "referer",
];

/// Gives equal values the same number, so that a changed one can be noticed.
pub(super) struct Hider {
    salt: [u8; 32],
    seen: HashMap<[u8; 32], usize>,
}

impl Hider {
    pub fn new() -> Self {
        let mut salt = [0; 32];
        getrandom::fill(&mut salt).expect("the system has random numbers");
        Self {
            salt,
            seen: HashMap::new(),
        }
    }

    /// What is shown in place of a value.
    pub fn hide(&mut self, value: &str) -> String {
        // The exact length can tell what kind of secret it is.
        let length = match value.chars().take(128).count() {
            0 => return "[empty]".into(),
            1..=15 => "1 to 15",
            16..=31 => "16 to 31",
            32..=63 => "32 to 63",
            64..=127 => "64 to 127",
            _ => "128 or more",
        };
        // Not the value itself, so that it is in memory only once.
        let mut hash = Sha256::new();
        hash.update(self.salt);
        hash.update(value);
        let next = self.seen.len() + 1;
        let label = match self.seen.get(&<[u8; 32]>::from(hash.clone().finalize())) {
            Some(label) => *label,
            None if next > MOST_LABELS => return format!("[hidden, {length} characters]"),
            None => {
                self.seen.insert(hash.finalize().into(), next);
                next
            }
        };
        format!("[hidden {label}, {length} characters]")
    }

    /// A name that the page chose. Some pages use secrets as names.
    pub fn name(&mut self, name: &str) -> String {
        if looks_secret(name) {
            self.hide(name)
        } else {
            clean(name, 100)
        }
    }

    /// Keeps the server, the path and the names in the query.
    pub fn address(&mut self, text: &str) -> String {
        let Ok(url) = Url::parse(text) else {
            // Such as the address in a redirect to the same server.
            let here = Url::parse("http://here.invalid/").expect("a fixed address");
            return match here.join(text) {
                Ok(url) if url.origin() == here.origin() => clean(&self.path(&url), LONGEST),
                _ => self.hide(text),
            };
        };
        let scheme = url.scheme();
        if text == "about:blank" {
            return text.into();
        }
        if !matches!(scheme, "http" | "https" | "ws" | "wss") {
            let rest = self.hide(url.path());
            return format!("{}:{rest}", clean(scheme, 30));
        }
        let mut out = format!("{scheme}://");
        if !url.username().is_empty() || url.password().is_some() {
            out.push_str("[hidden]@");
        }
        out.push_str(url.host_str().unwrap_or_default());
        if let Some(port) = url.port() {
            let _ = write!(out, ":{port}");
        }
        out.push_str(&self.path(&url));
        clean(&out, LONGEST)
    }

    /// Everything after the server.
    fn path(&mut self, url: &Url) -> String {
        let mut out = String::new();
        let mut parts = url.path().split('/').skip(1);
        let mut after_secret = false;
        for part in parts.by_ref().take(MOST_PARTS) {
            let part = decoded(part);
            // Some servers put a session behind a semicolon.
            let (part, more) = part.split_once(';').unwrap_or((&part, ""));
            out.push('/');
            if part.is_empty() {
            } else if after_secret || looks_secret(part) {
                out.push_str(&self.hide(part));
            } else {
                out.push_str(part);
            }
            if !more.is_empty() {
                let _ = write!(out, ";{}", self.hide(more));
            }
            let mut words = part.split(['-', '_', '.']);
            after_secret = words.any(|w| BEFORE_SECRETS.iter().any(|s| w.eq_ignore_ascii_case(s)));
        }
        if parts.next().is_some() {
            out.push_str("/…");
        }
        if let Some(query) = url.query().filter(|query| !query.is_empty()) {
            out.push('?');
            out.push_str(&self.form(query).join("&"));
        }
        if let Some(fragment) = url.fragment().filter(|f| !f.is_empty()) {
            let _ = write!(out, "#{}", self.hide(fragment));
        }
        out
    }

    /// `name=value` pairs as in an address or a form.
    fn form(&mut self, text: &str) -> Vec<String> {
        let mut pairs = text.split('&').filter(|pair| !pair.is_empty());
        let mut out = Vec::new();
        for pair in pairs.by_ref().take(MOST_PARTS) {
            let pair = pair.replace('+', " ");
            out.push(match pair.split_once('=') {
                Some((name, value)) => {
                    let name = self.name(&decoded(name));
                    format!("{name}={}", self.hide(&decoded(value)))
                }
                // It may be a name or a value.
                None => self.hide(&decoded(&pair)),
            });
        }
        if pairs.next().is_some() {
            out.push("…".into());
        }
        out
    }

    /// The value of a header.
    pub fn header(&mut self, name: &str, value: &str) -> String {
        let is_in = |list: &[&str]| list.iter().any(|known| known.eq_ignore_ascii_case(name));
        if is_in(&ADDRESSES) && value != "*" {
            self.address(value)
        } else if is_in(&HARMLESS) || is_in(&ADDRESSES) {
            if name.eq_ignore_ascii_case("date") || name.eq_ignore_ascii_case("expires") {
                return clean(value, 40);
            }
            self.sentence(value)
        } else {
            self.hide(value)
        }
    }

    /// Text such as the reason of a failure, without addresses and secrets.
    pub fn sentence(&mut self, text: &str) -> String {
        self.words(text, looks_secret)
    }

    /// The title of a tab. The owner has to recognize it, so only what is
    /// clearly private is taken out.
    pub fn title(&mut self, text: &str) -> String {
        self.words(text, |word| word.contains('@'))
    }

    fn words(&mut self, text: &str, is_secret: fn(&str) -> bool) -> String {
        let mut out = Vec::new();
        let text: String = text.chars().take(LONGEST).collect();
        for word in text.split_whitespace() {
            let word = clean(word, LONGEST);
            out.push(if word.contains("://") {
                let start = word.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(0);
                self.address(word[start..].trim_end_matches(['.', ',', ')', '"', '\'', '>', ';']))
            } else if is_secret(&word) {
                self.hide(&word)
            } else {
                word
            });
        }
        out.join(" ")
    }

    /// The names in a body and the kinds of their values, one per line.
    /// `None` when it has no names that can be read.
    pub fn body(&mut self, text: &str, kind: &str) -> Option<Vec<String>> {
        if kind.contains("x-www-form-urlencoded") {
            return Some(self.form(text));
        }
        let value: Value = serde_json::from_str(text).ok()?;
        let mut lines = Vec::new();
        self.shape("", &value, 0, &mut lines);
        if lines.len() > MOST_LINES {
            lines.truncate(MOST_LINES);
            lines.push("… and more".into());
        }
        Some(lines)
    }

    fn shape(&mut self, at: &str, value: &Value, depth: usize, lines: &mut Vec<String>) {
        if lines.len() > MOST_LINES {
            return;
        }
        let kind = match value {
            Value::Null => "nothing".into(),
            Value::Bool(_) => "true or false, hidden".into(),
            Value::Number(n) => format!("number {}", self.hide(&n.to_string())),
            Value::String(text) => format!("text {}", self.hide(text)),
            Value::Array(items) => format!("list of {}", items.len()),
            Value::Object(fields) => format!("object with {} fields", fields.len()),
        };
        let is_field = matches!(value, Value::Object(fields) if !fields.is_empty());
        if !is_field || depth >= DEEPEST {
            let name = if at.is_empty() { "the whole body" } else { at };
            lines.push(format!("{name}: {kind}"));
        }
        if depth >= DEEPEST {
            return;
        }
        match value {
            Value::Array(items) => {
                for (n, item) in items.iter().take(FIRST).enumerate() {
                    self.shape(&format!("{at}[{}]", n + 1), item, depth + 1, lines);
                }
            }
            Value::Object(fields) => {
                for (name, field) in fields.iter().take(MOST_LINES) {
                    let name = self.name(name);
                    let dot = if at.is_empty() { "" } else { "." };
                    self.shape(&format!("{at}{dot}{name}"), field, depth + 1, lines);
                }
            }
            _ => {}
        }
    }
}

/// Whether something that is usually a plain word could be a password, a number
/// that belongs to a person, or a token. Hides too much rather than too little.
fn looks_secret(text: &str) -> bool {
    let digits = text.chars().filter(|c| c.is_numeric()).count();
    let long = |part: &str| {
        let length = part.chars().count();
        let ascii = part.chars().all(|c| c.is_ascii_alphanumeric());
        let mixed = part.contains(|c: char| c.is_ascii_digit())
            && part.contains(|c: char| c.is_ascii_alphabetic());
        ascii && (length >= 20 || (length >= 10 && mixed))
    };
    text.contains('@')
        || digits >= 6
        || text.chars().count() > 40
        || text.split(|c: char| !c.is_alphanumeric()).any(long)
}

/// Text on one line, without characters that cannot be seen or that change what
/// a terminal shows.
pub(super) fn clean(text: &str, most: usize) -> String {
    let mut chars = text.chars().filter(|c| !is_hidden(*c));
    let mut out: String = chars.by_ref().take(most).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// Reads `%20` and the like.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let digit = |at: usize| char::from(*bytes.get(at)?).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], digit(at + 1), digit(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_keep_names_and_lose_values() {
        for (address, shown) in [
            (
                "https://shop.example/api/cart?id=12345&q=red+shoes&q=red%20shoes",
                "https://shop.example/api/cart?id=[hidden 1, 1 to 15 characters]\
                 &q=[hidden 2, 1 to 15 characters]&q=[hidden 2, 1 to 15 characters]",
            ),
            (
                "https://me:pass@shop.example:8443/a#access_token=abc",
                "https://[hidden]@shop.example:8443/a#[hidden 1, 16 to 31 characters]",
            ),
            (
                "https://a.example/users/me%40mail.example/orders/20261224001",
                "https://a.example/users/[hidden 1, 1 to 15 characters]/orders/[hidden 2, 1 to 15 characters]",
            ),
            (
                "https://a.example/password-reset/abc/x;jsessionid=1F",
                "https://a.example/password-reset/[hidden 1, 1 to 15 characters]\
                 /x;[hidden 2, 1 to 15 characters]",
            ),
            (
                "https://a.example/%EC%83%81%ED%92%88/red-shoes?abc",
                "https://a.example/상품/red-shoes?[hidden 1, 1 to 15 characters]",
            ),
            (
                "https://a.example/v1/eyJhbGciOiJIUzI1NiJ9/list",
                "https://a.example/v1/[hidden 1, 16 to 31 characters]/list",
            ),
            (
                "data:text/plain,secret",
                "data:[hidden 1, 16 to 31 characters]",
            ),
            ("about:blank", "about:blank"),
            (
                "/login?next=%2Fme",
                "/login?next=[hidden 1, 1 to 15 characters]",
            ),
            ("//other.example/x", "[hidden 1, 16 to 31 characters]"),
            ("", "/"),
        ] {
            assert_eq!(Hider::new().address(address), shown);
        }
    }

    #[test]
    fn lengths_are_only_a_range() {
        let mut hider = Hider::new();
        assert_eq!(hider.hide(""), "[empty]");
        for (from, to, shown) in [
            (1, 15, "1 to 15"),
            (16, 31, "16 to 31"),
            (32, 63, "32 to 63"),
            (64, 127, "64 to 127"),
            (128, 5000, "128 or more"),
        ] {
            for n in [from, to] {
                let hidden = hider.hide(&"가".repeat(n));
                assert!(
                    hidden.ends_with(&format!(", {shown} characters]")),
                    "{n}: {hidden}"
                );
            }
        }
    }

    #[test]
    fn a_long_address_stays_short() {
        let long = format!(
            "https://a.example{}?{}",
            "/a".repeat(100_000),
            "b=c&".repeat(100_000)
        );
        assert!(Hider::new().address(&long).chars().count() <= LONGEST + 1);
    }

    #[test]
    fn only_harmless_headers_keep_their_value() {
        let mut hider = Hider::new();
        for (name, value, shown) in [
            (
                "Content-Type",
                "text/html; charset=utf-8",
                "text/html; charset=utf-8",
            ),
            (
                "content-type",
                "multipart/form-data; boundary=x1234567890abc",
                "multipart/form-data; [hidden 1, 16 to 31 characters]",
            ),
            ("Content-Length", "", "[empty]"),
            (
                "Authorization",
                "Bearer abc",
                "[hidden 2, 1 to 15 characters]",
            ),
            (
                "authorization",
                "Bearer abc",
                "[hidden 2, 1 to 15 characters]",
            ),
            ("Cookie", "a=b", "[hidden 3, 1 to 15 characters]"),
            ("X-Unknown", "yes", "[hidden 4, 1 to 15 characters]"),
            (
                "Location",
                "/a?b=yes",
                "/a?b=[hidden 4, 1 to 15 characters]",
            ),
            ("Access-Control-Allow-Origin", "*", "*"),
            (
                "Date",
                "Thu, 24 Dec 2026 09:00:00 GMT",
                "Thu, 24 Dec 2026 09:00:00 GMT",
            ),
        ] {
            assert_eq!(hider.header(name, value), shown, "{name}");
        }
    }

    #[test]
    fn sentences_lose_addresses_and_tokens() {
        let mut hider = Hider::new();
        assert_eq!(
            hider.sentence("Could not\n\u{1b}[2J\u{202e}load (https://a.example/?t=1), sorry"),
            "Could not [2Jload https://a.example/?t=[hidden 1, 1 to 15 characters] sorry"
        );
        assert_eq!(
            hider.title("Inbox 2026-12-24 kim@mail.example"),
            "Inbox 2026-12-24 [hidden 2, 16 to 31 characters]"
        );
    }

    #[test]
    fn bodies_become_names_and_kinds() {
        let mut hider = Hider::new();
        let json = r#"{"user":{"name":"Kim","id":7,"vip":true,"note":null},
            "kim@mail.example":{}, "items":[{"p":"Kim"},{},{},{},"x"]}"#;
        assert_eq!(
            hider.body(json, "application/json").unwrap(),
            [
                "items: list of 5",
                "items[1].p: text [hidden 1, 1 to 15 characters]",
                "items[2]: object with 0 fields",
                "items[3]: object with 0 fields",
                "[hidden 2, 16 to 31 characters]: object with 0 fields",
                "user.id: number [hidden 3, 1 to 15 characters]",
                "user.name: text [hidden 1, 1 to 15 characters]",
                "user.note: nothing",
                "user.vip: true or false, hidden",
            ]
        );
        let form = "application/x-www-form-urlencoded";
        assert_eq!(
            hider.body("name=Kim&pin=7", form).unwrap(),
            [
                "name=[hidden 1, 1 to 15 characters]",
                "pin=[hidden 3, 1 to 15 characters]"
            ]
        );
        assert_eq!(hider.body("<p>Kim</p>", "text/html"), None);
        let deep = "[".repeat(100_000);
        assert_eq!(hider.body(&deep, "application/json"), None);
        let wide = format!("[{}]", ["[[1,2,3],[1,2,3],[1,2,3]]"; 9].join(","));
        assert!(hider.body(&wide, "").unwrap().len() <= MOST_LINES + 1);
    }
}
