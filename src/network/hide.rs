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

/// What comes in a path after a part with one of these is a secret, however short,
/// unless it is one of [`COMMON`].
const BEFORE_SECRETS: [&str; 13] = [
    "reset",
    "verif",
    "confirm",
    "invit",
    "password",
    "passwd",
    "passcode",
    "activat",
    "credential",
    "unsubscrib",
    "인증",
    "비밀번호",
    "초대",
];
/// The same, but only as words of their own: `apiKey`, not `monkey`.
const WORDS_BEFORE_SECRETS: [&str; 51] = [
    "accesskey",
    "accesskeys",
    "apikey",
    "apikeys",
    "auth",
    "authcode",
    "autologin",
    "bearer",
    "code",
    "jwt",
    "jwts",
    "key",
    "keys",
    "login",
    "magic",
    "magiclink",
    "magiclinks",
    "mfa",
    "otp",
    "otps",
    "passkey",
    "passkeys",
    "pin",
    "pins",
    "pw",
    "pwd",
    "recover",
    "recovery",
    "secret",
    "secrets",
    "sessid",
    "session",
    "sessionid",
    "sessionkey",
    "sessions",
    "share",
    "shared",
    "shares",
    "sid",
    "sig",
    "signature",
    "signatures",
    "signin",
    "sigs",
    "sso",
    "ticket",
    "tickets",
    "token",
    "tokens",
    "webhook",
    "webhooks",
];
/// Parts of a path that are shown also after those. Only exactly these.
const COMMON: [&str; 58] = [
    "account",
    "accounts",
    "add",
    "api",
    "apple",
    "authorize",
    "callback",
    "cancel",
    "check",
    "complete",
    "config",
    "count",
    "create",
    "current",
    "delete",
    "done",
    "edit",
    "email",
    "error",
    "extend",
    "facebook",
    "google",
    "history",
    "info",
    "init",
    "items",
    "kakao",
    "list",
    "logout",
    "me",
    "naver",
    "new",
    "oauth",
    "oauth2",
    "order",
    "orders",
    "phone",
    "profile",
    "refresh",
    "register",
    "remove",
    "renew",
    "request",
    "resend",
    "revoke",
    "search",
    "send",
    "settings",
    "start",
    "status",
    "success",
    "update",
    "user",
    "users",
    "v1",
    "v2",
    "v3",
    "validate",
];

/// Also shown behind a word like those within one part, as in `password-reset`.
const ALSO_COMMON: [&str; 18] = [
    "activate",
    "activation",
    "confirm",
    "confirmation",
    "credential",
    "credentials",
    "invitation",
    "invite",
    "link",
    "passcode",
    "password",
    "reset",
    "unsubscribe",
    "verification",
    "verify",
    "인증",
    "비밀번호",
    "초대",
];
/// The same, at the end and behind a dot.
const FILES: [&str; 14] = [
    "asp", "aspx", "css", "do", "gif", "htm", "html", "jpg", "js", "json", "jsp", "php", "png",
    "svg",
];

/// Usual words in the paths of servers. What is saved shows only these and the ones above.
const USUAL: [&str; 251] = [
    "about",
    "action",
    "actions",
    "activity",
    "address",
    "addresses",
    "admin",
    "agent",
    "all",
    "analytics",
    "app",
    "apps",
    "archive",
    "article",
    "articles",
    "asset",
    "assets",
    "async",
    "avatar",
    "banner",
    "banners",
    "batch",
    "blog",
    "book",
    "booking",
    "bookings",
    "brand",
    "brands",
    "browse",
    "bundle",
    "buy",
    "calendar",
    "campaign",
    "card",
    "cards",
    "cart",
    "carts",
    "catalog",
    "categories",
    "category",
    "channel",
    "channels",
    "chat",
    "checkout",
    "client",
    "clients",
    "cn",
    "collect",
    "collection",
    "collections",
    "comment",
    "comments",
    "common",
    "contact",
    "content",
    "contents",
    "core",
    "coupon",
    "coupons",
    "customer",
    "customers",
    "dashboard",
    "data",
    "default",
    "delivery",
    "detail",
    "details",
    "device",
    "devices",
    "docs",
    "download",
    "en",
    "event",
    "events",
    "export",
    "favorites",
    "feature",
    "features",
    "feed",
    "feedback",
    "file",
    "files",
    "filter",
    "fonts",
    "form",
    "forms",
    "friends",
    "front",
    "get",
    "graphql",
    "group",
    "groups",
    "health",
    "help",
    "home",
    "icon",
    "icons",
    "image",
    "images",
    "img",
    "import",
    "inbox",
    "index",
    "inventory",
    "item",
    "ja",
    "join",
    "jp",
    "ko",
    "kr",
    "language",
    "languages",
    "latest",
    "library",
    "like",
    "likes",
    "load",
    "locale",
    "location",
    "log",
    "logs",
    "main",
    "map",
    "media",
    "member",
    "members",
    "menu",
    "message",
    "messages",
    "metrics",
    "mobile",
    "model",
    "news",
    "next",
    "note",
    "notes",
    "notice",
    "notification",
    "notifications",
    "offer",
    "offers",
    "options",
    "page",
    "pages",
    "paid",
    "pay",
    "payment",
    "payments",
    "photo",
    "photos",
    "ping",
    "place",
    "plan",
    "plans",
    "policy",
    "popular",
    "post",
    "posts",
    "preview",
    "price",
    "prices",
    "privacy",
    "product",
    "products",
    "promotion",
    "public",
    "purchase",
    "query",
    "queue",
    "rating",
    "receipt",
    "recent",
    "recommend",
    "recommendations",
    "region",
    "report",
    "reports",
    "resource",
    "resources",
    "rest",
    "result",
    "results",
    "return",
    "review",
    "reviews",
    "rpc",
    "sale",
    "sales",
    "save",
    "schedule",
    "script",
    "scripts",
    "sdk",
    "section",
    "service",
    "services",
    "shipping",
    "shop",
    "shops",
    "site",
    "stat",
    "state",
    "static",
    "stats",
    "stock",
    "store",
    "stores",
    "stream",
    "style",
    "styles",
    "subscribe",
    "subscription",
    "summary",
    "support",
    "sync",
    "tag",
    "tags",
    "task",
    "tasks",
    "team",
    "terms",
    "test",
    "text",
    "theme",
    "thumbnail",
    "time",
    "top",
    "track",
    "tracking",
    "transaction",
    "transactions",
    "translations",
    "upload",
    "uploads",
    "us",
    "version",
    "video",
    "videos",
    "view",
    "views",
    "wallet",
    "web",
    "wish",
    "wishlist",
    "www",
    "zh",
    "검색",
    "결제",
    "상품",
    "장바구니",
    "주문",
];

/// Whether this word, in small letters, is one that can stand in the path of any server.
pub(super) fn is_known_word(word: &str) -> bool {
    [
        &COMMON[..],
        &ALSO_COMMON,
        &FILES,
        &BEFORE_SECRETS,
        &WORDS_BEFORE_SECRETS,
        &USUAL,
    ]
    .iter()
    .any(|list| list.contains(&word))
}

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
pub(super) const ADDRESSES: [&str; 5] = [
    "access-control-allow-origin",
    "content-location",
    "location",
    "origin",
    "referer",
];

/// Gives equal values of one page the same number, so that a changed one can be
/// noticed. Another page must not find out a value by sending guesses, so its
/// equal values get other numbers, also when the same page is opened again.
pub(super) struct Hider {
    /// Whose values come next, from [`site`].
    pub site: String,
    salt: [u8; 32],
    seen: HashMap<[u8; 32], usize>,
}

impl Hider {
    pub fn new() -> Self {
        let mut salt = [0; 32];
        getrandom::fill(&mut salt).expect("the system has random numbers");
        Self {
            site: String::new(),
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
        hash.update(&self.site);
        hash.update([0]);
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
        // The number of a website in Google Analytics, which everyone may know.
        let analytics = |id: &str| {
            id.len() <= 12
                && id
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        };
        if name.strip_prefix("_ga_").is_some_and(analytics) {
            return name.into();
        }
        let plain = fully_decoded(name);
        let is_secret = |text| secret_unless(text, is_many_words);
        if is_secret(name) || is_secret(&plain) || plain.contains(['=', '%']) {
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
        // A part can hide more parts.
        let mut parts = url.path().split('/').skip(1).flat_map(|part| {
            let part = fully_decoded(part);
            let parts = part.split(['/', '\\']).take(MOST_PARTS + 1);
            parts.map(str::to_owned).collect::<Vec<_>>()
        });
        let mut after_secret = false;
        for part in parts.by_ref().take(MOST_PARTS) {
            out.push('/');
            let before_secret = is_before_secret(&part);
            if part.is_empty() {
            } else if after_secret && COMMON.contains(&part.as_str()) {
                out.push_str(&part);
            } else if after_secret || part.contains('%') {
                out.push_str(&self.hide(&part));
            } else {
                // Such as `token=…`, or a session behind a semicolon.
                let ends = |c| "=?#&;".contains(c) || (before_secret && ":,".contains(c));
                let (name, rest) = part.split_at(part.find(ends).unwrap_or(part.len()));
                if looks_secret(name) {
                    out.push_str(&self.hide(name));
                } else {
                    let (shown, value) = name.split_at(end_of_shown(name));
                    out.push_str(shown);
                    if !value.is_empty() {
                        out.push_str(&self.hide(value));
                    }
                }
                let mut value = rest.chars();
                out.extend(value.next());
                if !value.as_str().is_empty() {
                    out.push_str(&self.hide(value.as_str()));
                }
            }
            after_secret |= before_secret;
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
                    let name = self.name(&fully_decoded(name));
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
                // Written again, so that nothing else can be in it.
                return match httpdate::parse_http_date(value) {
                    Ok(date) => httpdate::fmt_http_date(date),
                    Err(_) => self.hide(value),
                };
            }
            self.sentence(value)
        } else {
            self.hide(value)
        }
    }

    /// Text such as a harmless header, without addresses and secrets.
    pub fn sentence(&mut self, text: &str) -> String {
        self.words(text, looks_secret, None)
    }

    /// Why something failed. Unlike in a header, `name=value` is not usual here.
    pub fn reason(&mut self, text: &str) -> String {
        self.words(text, looks_secret, Some(looks_secret))
    }

    /// The title of a tab. The owner has to recognize it, so its words are shown.
    /// Addresses, codes and tokens in it are not.
    pub fn title(&mut self, text: &str) -> String {
        self.words(text, |word| word.contains('@'), Some(may_be_code))
    }

    /// With `other`, it also looks for addresses without `https://`. `other` tells
    /// whether a word that is none is a secret.
    fn words(
        &mut self,
        text: &str,
        is_secret: fn(&str) -> bool,
        other: Option<fn(&str) -> bool>,
    ) -> String {
        let mut out = Vec::new();
        let text: String = text.chars().take(LONGEST).collect();
        for word in text.split_whitespace() {
            let word = clean(word, LONGEST);
            let plain = fully_decoded(&word);
            out.push(if word.contains("://") {
                let start = word.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(0);
                self.address(word[start..].trim_end_matches(['.', ',', ')', '"', '\'', '>', ';']))
            } else if is_secret(&word) || is_secret(&plain) {
                self.hide(&word)
            } else if let Some(other) = other {
                self.short_address(word, &plain, other)
            } else {
                word
            });
        }
        out.join(" ")
    }

    /// A word that may be an address without `https://`. `plain` is the same word
    /// without `%20` and the like.
    fn short_address(&mut self, word: String, plain: &str, is_secret: fn(&str) -> bool) -> String {
        let trimmed = |text: &str| {
            let end = |c: char| c.is_ascii_punctuation() && !"/=&#".contains(c);
            text.trim_end_matches(end).len()
        };
        let (start, end) = (word.find(char::is_alphanumeric), trimmed(&word));
        if let Some(address) = start.and_then(|start| word.get(start..end)) {
            let server = address.find(['/', '?', '#']).map(|at| &address[..at]);
            if let Some(server) = server.filter(|server| is_server(server))
                && let Ok(url) = Url::parse(&format!("https://{address}"))
            {
                return clean(&format!("{server}{}", self.path(&url)), LONGEST);
            }
        }
        // Such as `[::1]/reset/…`.
        let parts: Vec<_> = plain.split('/').collect();
        if let [_, before @ .., _] = &parts[..]
            && before.iter().any(|part| is_before_secret(part))
        {
            return match Url::parse(&format!("https://here.invalid/{word}")) {
                Ok(url) => clean(self.path(&url).trim_start_matches('/'), LONGEST),
                Err(_) => self.hide(&word),
            };
        }
        let has_value = plain[..trimmed(plain)].contains(['?', '=']);
        if has_value
            || (plain != word && plain.contains('%'))
            || is_secret(&word)
            || is_secret(plain)
        {
            self.hide(&word)
        } else {
            word
        }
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

/// Values are compared only when the same page sent them to the same server. `load`
/// is another one each time a page is opened.
pub(super) fn site(load: &str, page: &str, address: &str) -> String {
    let server = |text| {
        let url = Url::parse(text).ok();
        let server = url.as_ref().and_then(Url::host_str);
        server.unwrap_or_default().to_owned()
    };
    format!("{} {} {load}", server(page), server(address))
}

/// Whether this can be a server, such as `shop.example:8443`.
fn is_server(text: &str) -> bool {
    let (name, port) = text.split_once(':').unwrap_or((text, ""));
    let last = name.rsplit_once('.').map_or("", |(_, last)| last);
    let is_name = name
        .chars()
        .all(|c| c.is_alphanumeric() || "-.".contains(c))
        && !last.is_empty()
        && last.chars().all(char::is_alphabetic);
    let is_known = name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok();
    port.bytes().all(|b| b.is_ascii_digit()) && (is_name || is_known)
}

/// The words in a name such as `accessToken` or `access-token`, in small letters.
pub(super) fn words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = vec![String::new()];
    for (n, c) in chars.iter().enumerate() {
        let before = n.checked_sub(1).map(|n| chars[n]);
        let next_is_small = chars.get(n + 1).is_some_and(|c| c.is_lowercase());
        let begins = before.is_some_and(|before| {
            before.is_numeric() != c.is_numeric()
                || c.is_uppercase() && (before.is_lowercase() || next_is_small)
        });
        if begins || !c.is_alphanumeric() {
            words.push(String::new());
        }
        if let (true, Some(word)) = (c.is_alphanumeric(), words.last_mut()) {
            word.extend(c.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Whether what follows this part of a path is a secret.
fn is_before_secret(part: &str) -> bool {
    let small = part.to_lowercase();
    // Such as `web-hook` and `webHook`.
    let joined: String = small.chars().filter(|c| c.is_alphanumeric()).collect();
    let mut pieces = small.split(|c: char| !c.is_alphanumeric());
    let is_one = |word: &String| {
        // Such as `accesstoken`, but not `tokenizer`.
        let ends = |end: &str| word.ends_with(end);
        WORDS_BEFORE_SECRETS.contains(&word.as_str()) || ends("token") || ends("tokens")
    };
    BEFORE_SECRETS.iter().any(|word| small.contains(word))
        || small == "codes"
        || WORDS_BEFORE_SECRETS.contains(&joined.as_str())
        || pieces.any(|word| {
            word.starts_with("2fa") || word.ends_with("2fa") || WORDS_BEFORE_SECRETS.contains(&word)
        })
        || words(part).iter().any(is_one)
}

/// How much of one part of a path is shown. Behind a word that comes before a
/// secret, only common words are, and nothing after the first other one.
fn end_of_shown(part: &str) -> usize {
    let is_end = |c| "-._~".contains(c);
    let mut after_secret = false;
    let mut from = 0;
    for piece in part.split_inclusive(is_end) {
        let word = piece.trim_end_matches(is_end);
        let is_file = from + piece.len() == part.len()
            && part[..from].ends_with('.')
            && FILES.contains(&word.to_lowercase().as_str());
        let is_common = word.is_empty()
            || COMMON.contains(&word)
            || ALSO_COMMON.contains(&word)
            || WORDS_BEFORE_SECRETS.contains(&word);
        if after_secret && !is_common && !is_file {
            return from;
        }
        from += piece.len();
        after_secret = after_secret || is_before_secret(&part[..from]);
    }
    part.len()
}

/// Whether a word in a title could be a code or a token. A whole date is none, and
/// neither is the port of a server.
fn may_be_code(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    let word = match word.split_once(':') {
        Some((name, _)) if is_server(word) => name,
        _ => word,
    };
    let mut numbers = word.split(|c: char| !c.is_numeric());
    !is_date(word) && (looks_secret(word) || numbers.any(|n| n.chars().count() >= 4))
}

/// Such as `2026-12-24` or `24/12/2026`.
fn is_date(text: &str) -> bool {
    let parts: Vec<_> = text.split(['-', '/', '.']).collect();
    let is = |text: &str,
              length: std::ops::RangeInclusive<usize>,
              value: std::ops::RangeInclusive<u16>| {
        length.contains(&text.len())
            && text.bytes().all(|b| b.is_ascii_digit())
            && text.parse().is_ok_and(|n| value.contains(&n))
    };
    let year = |text| is(text, 4..=4, 1900..=2100);
    let short = |text| is(text, 1..=2, 1..=31);
    matches!(parts[..], [a, b, c] if short(b) && (year(a) && short(c) || short(a) && year(c)))
}

/// Whether something that is usually a plain word could be a password, a number
/// that belongs to a person, or a token. Hides too much rather than too little.
pub(super) fn looks_secret(text: &str) -> bool {
    secret_unless(text, |_| false)
}

/// `may_be_long`: a part without digits that is no token, although it is long.
fn secret_unless(text: &str, may_be_long: fn(&str) -> bool) -> bool {
    let digits = text.chars().filter(|c| c.is_numeric()).count();
    let long = |part: &str| {
        let length = part.chars().count();
        let ascii = part.chars().all(|c| c.is_ascii_alphanumeric());
        let mixed = part.contains(|c: char| c.is_ascii_digit())
            && part.contains(|c: char| c.is_ascii_alphabetic());
        ascii && ((length >= 20 && !may_be_long(part)) || (length >= 10 && mixed))
    };
    text.contains('@')
        || digits >= 6
        || text.chars().count() > 40
        || text.split(|c: char| !c.is_alphanumeric()).any(long)
}

/// Such as `accessTokenExpiresInSeconds`, for a name. In a random text the words
/// are mostly short, but not always, so this is not for values.
fn is_many_words(text: &str) -> bool {
    let words = words(text);
    words.iter().all(|word| (2..=14).contains(&word.len())) && text.len() >= words.len() * 4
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

/// Also what was encoded more than once. After a few times a `%` may be left.
fn fully_decoded(text: &str) -> String {
    let mut text = text.to_owned();
    for _ in 0..4 {
        let next = decoded(&text);
        if next == text {
            break;
        }
        text = next;
    }
    text
}

/// Reads `%20` and the like.
pub(crate) fn decoded(text: &str) -> String {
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
                 /[hidden 2, 1 to 15 characters]",
            ),
            (
                "https://a.example/list/x;jsessionid=1F",
                "https://a.example/list/x;[hidden 1, 1 to 15 characters]",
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
    fn short_secrets_in_paths_are_hidden() {
        for (path, shown) in [
            ("/resetPassword/ab1", "/resetPassword/#"),
            ("/reset/kim/ab1", "/reset/#/#"),
            ("/token=ab1/ab2", "/token=#/#"),
            ("/a%2Freset%2Fab1", "/a/reset/#"),
            ("/a%252Freset%252Fab1", "/a/reset/#"),
            ("/me%2540mail.example/x", "/#/x"),
            ("/me%25252525252540mail.example/x", "/#/x"),
            ("/x%3Fy%3Dab1/z", "/x?#/z"),
            ("/apiKey:ab1", "/apiKey:#"),
            ("/APIKey/ab1", "/APIKey/#"),
            (
                "/monkey/barcode/keyboard/pinned/red",
                "/monkey/barcode/keyboard/pinned/red",
            ),
            ("/wiki/Special:Search", "/wiki/Special:Search"),
            ("/api/keys/list", "/api/keys/list"),
            ("/api/session/refresh", "/api/session/refresh"),
            ("/confirm/order/status", "/confirm/order/status"),
            ("/reset/status/ab1", "/reset/status/#"),
            ("/reset/Status", "/reset/#"),
            ("/tokenizer/js/main.js", "/tokenizer/js/main.js"),
            ("/obsession/song", "/obsession/song"),
            ("/secretary/jobs", "/secretary/jobs"),
            ("/country-codes/kr/regions", "/country-codes/kr/regions"),
            ("/codes/ab1", "/codes/#"),
            ("/accesstoken/ab1", "/accesstoken/#"),
            ("/myToken2/ab1", "/myToken2/#"),
            ("/OTPCode/ab1", "/OTPCode/#"),
            ("/auth/ab1", "/auth/#"),
            ("/login/ab1", "/login/#"),
            ("/signin/ab1", "/signin/#"),
            ("/sign-in/ab1", "/sign-in/#"),
            ("/ticket/ab1", "/ticket/#"),
            ("/share/ab1", "/share/#"),
            ("/pw/ab1", "/pw/#"),
            ("/authors/kim", "/authors/kim"),
            ("/magiclink/ab1", "/magiclink/#"),
            ("/magic-link/ab1", "/magic-link/#"),
            ("/autologin/ab1", "/autologin/#"),
            ("/accesskey/ab1", "/accesskey/#"),
            ("/jwt/ab1", "/jwt/#"),
            ("/bearer/ab1", "/bearer/#"),
            ("/sid/ab1", "/sid/#"),
            ("/sig/ab1", "/sig/#"),
            ("/signature/ab1", "/signature/#"),
            ("/passkey/ab1", "/passkey/#"),
            ("/2fa/ab1", "/2fa/#"),
            ("/enable2FA/ab1", "/enable2FA/#"),
            ("/mfa/ab1", "/mfa/#"),
            ("/webhook/ab1", "/webhook/#"),
            ("/webHooks/ab1", "/webHooks/#"),
            ("/인증/ab1", "/인증/#"),
            ("/비밀번호-찾기/ab1", "/비밀번호-#/#"),
            ("/초대/ab1", "/초대/#"),
            ("/signal/inside/design", "/signal/inside/design"),
            ("/abcdefghijKlmnopqrstuv", "/#"),
            ("/accessTokenExpiresInSeconds", "/#"),
            ("/reset-ab1", "/reset-#"),
            ("/token.ab1.ab2", "/token.#"),
            ("/list/share_ab1/x", "/list/share_#/#"),
            ("/my~key~ab1", "/my~key~#"),
            ("/sign-in-ab1", "/sign-in-#"),
            ("/password-reset-ab1:x", "/password-reset-#:#"),
            ("/reset--ab1", "/reset--#"),
            ("/token-myreset9", "/token-#"),
            ("/login.html", "/login.html"),
            ("/verify-email.php", "/verify-email.php"),
            ("/red-shoes_big.v2", "/red-shoes_big.v2"),
        ] {
            let address = Hider::new().address(&format!("https://a.example{path}"));
            assert_eq!(
                without_labels(&address),
                format!("https://a.example{shown}")
            );
        }
    }

    /// `#` in place of what is hidden.
    fn without_labels(text: &str) -> String {
        let mut parts = text.split("[hidden");
        let mut out = parts.next().unwrap().to_owned();
        for part in parts {
            out.push('#');
            out.push_str(part.split_once(']').unwrap().1);
        }
        out
    }

    #[test]
    fn titles_lose_values_of_addresses() {
        for (title, shown) in [
            ("shop.example/cb?code=ab1", "shop.example/cb?code=#"),
            ("(shop.example:8443?code=ab1)", "shop.example:8443/?code=#"),
            (
                "shop.example/reset/ab1 - Shop",
                "shop.example/reset/# - Shop",
            ),
            ("shop.example/#ab1", "shop.example/##"),
            ("shop.example/cb%3Fcode%3Dab1", "shop.example/cb?#"),
            ("Shop code=ab1", "Shop #"),
            ("localhost/reset/ab1", "localhost/reset/#"),
            ("localhost:3000/reset/ab1", "localhost:3000/reset/#"),
            ("10.0.0.1/reset/ab1", "10.0.0.1/reset/#"),
            ("[::1]/reset/ab1", "[::1]/reset/#"),
            (
                "Login/Register/Help 24/12/2026",
                "Login/Register/Help 24/12/2026",
            ),
            ("Shop ?ab1", "Shop #"),
            ("Your code is 1234.", "Your code is #"),
            ("[123456] Shop", "# Shop"),
            ("Shop 12345678", "Shop #"),
            ("Code:4821", "#"),
            ("Shop 123 (7)", "Shop 123 (7)"),
            ("Order abcdefghijklmnopqrstuv", "Order #"),
            ("Order ab12cd34ef", "Order #"),
            ("Order/ab12cd34ef", "#"),
            ("localhost:3000", "localhost:3000"),
            ("News 2026.12.24", "News 2026.12.24"),
            ("Shop 2026-99-24", "Shop #"),
            ("Shop code%3Dab1", "Shop #"),
            ("me%2540mail.example", "#"),
            (
                "Really?! Yes and/or no, 50% off",
                "Really?! Yes and/or no, 50% off",
            ),
            ("Node.js/Express 1.5/2 = ?", "Node.js/Express 1.5/2 # ?"),
        ] {
            assert_eq!(without_labels(&Hider::new().title(title)), shown);
        }
        let reason = Hider::new().reason("No answer from shop.example/cb?code=ab1.");
        assert_eq!(
            without_labels(&reason),
            "No answer from shop.example/cb?code=#"
        );
    }

    #[test]
    fn names_that_look_private_are_hidden() {
        for (name, shown) in [
            ("session_id", "session_id"),
            ("kim@mail.example", "#"),
            ("kim%40mail.example", "#"),
            ("kim%2540mail.example", "#"),
            ("a=ab1", "#"),
            ("abcdefghijklmnopqrstuvwxyz", "#"),
            ("aBcDeFgHiJkLmNoPqRsTuVwX", "#"),
            ("accessTokenExpiresInSeconds", "accessTokenExpiresInSeconds"),
            ("_ga_AB12CD34EF", "_ga_AB12CD34EF"),
            ("_ga_ab12cd34ef", "#"),
        ] {
            assert_eq!(without_labels(&Hider::new().name(name)), shown);
        }
    }

    #[test]
    fn numbers_are_not_shared_between_sites() {
        let mut hider = Hider::new();
        let (shop, other) = ("https://shop.example/a", "https://other.example/b");
        let mut of = |load, page, address| {
            hider.site = site(load, page, address);
            hider.hide("1234")
        };
        let own = of("1", shop, shop);
        assert_eq!(own, of("1", shop, "https://shop.example/c?d"));
        for (page, address) in [(other, other), (other, shop), (shop, other), ("", shop)] {
            assert_ne!(own, of("1", page, address));
        }
        assert_ne!(own, of("2", shop, shop), "opened again");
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
            ("Expires", "ab1", "[hidden 5, 1 to 15 characters]"),
            (
                "date",
                "Thu, 24 Dec 2026 09:00:00 ab1",
                "[hidden 6, 16 to 31 characters]",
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
