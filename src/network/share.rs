//! What is saved in files that people pass on. All formats are made from
//! [`Report::to_share`], so there is one place that takes things out.

use std::fmt::Write;

use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    hide::{ADDRESSES, clean, is_known_word, looks_secret, words},
    report::{Body, FORMAT, Header, Report, Request, VERSION, brief, time as in_words},
};

const HIDDEN: &str = "[hidden]";
const LONGEST: usize = 500;

/// Whether each word in this part of a path is a known one. A random token looks like any
/// other unknown word, so nothing else is certain.
fn is_plain(part: &str) -> bool {
    let words = words(part);
    let is_number = |word: &str| word.bytes().all(|b| b.is_ascii_digit());
    !words.is_empty()
        && part
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.~".contains(c))
        && words.iter().enumerate().all(|(at, word)| {
            // Such as `v2`.
            let is_version = || at > 0 && words[at - 1] == "v" && word.len() <= 2;
            is_known_word(word)
                || word == "v" && words.get(at + 1).is_some_and(|next| is_number(next))
                || is_number(word) && is_version()
        })
}

/// An address that was hidden as usual, and now also without unknown parts of its path.
fn address(text: &str) -> String {
    let text = brief(text);
    let (start, rest) = match text.split_once("://") {
        // A redirect can have another address inside its path.
        _ if text.starts_with('/') => (String::new(), &text[..]),
        Some((scheme @ ("http" | "https" | "ws" | "wss"), rest)) => {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            // `@` stands behind a name and a password.
            let server = rest[..end].rsplit('@').next().unwrap_or_default();
            // Brackets would make an address that no program can read.
            let part = |part| if looks_secret(part) { "hidden" } else { part };
            let server: Vec<_> = server.split('.').map(part).collect();
            (format!("{scheme}://{}", server.join(".")), &rest[end..])
        }
        // Something like `data:`.
        _ => {
            return match text.split_once(':') {
                Some((scheme, _)) if scheme.bytes().all(|b| b.is_ascii_alphabetic()) => {
                    format!("{}:{HIDDEN}", clean(scheme, 30))
                }
                _ => HIDDEN.into(),
            };
        }
    };
    let (path, end) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
    // Decoding a path can introduce '?' or '#'. A slash after it means we
    // cannot tell a hidden query from more path components.
    let end = if end.contains('/') { "" } else { end };
    let part = |part| match part {
        "" | "…" => part,
        part if is_plain(part) => part,
        _ => HIDDEN,
    };
    let path: Vec<_> = path.split('/').map(part).collect();
    clean(&format!("{start}{}{end}", path.join("/")), LONGEST)
}

/// Text that may have an address in it.
fn sentence(text: &str) -> String {
    let word = |word: &str| match word.contains('/') {
        true => HIDDEN.to_owned(),
        false => word.to_owned(),
    };
    let text = brief(text);
    let words: Vec<_> = text.split_whitespace().map(word).collect();
    clean(&words.join(" "), LONGEST)
}

/// Outside address headers, a slash can also separate a media type and subtype.
fn has_path(header: &Header) -> bool {
    const MEDIA: &[&str] = &[
        "application",
        "audio",
        "font",
        "image",
        "message",
        "model",
        "multipart",
        "text",
        "video",
        "*",
    ];
    if !header.name.eq_ignore_ascii_case("content-type")
        && !header.name.eq_ignore_ascii_case("accept")
    {
        return header.value.contains('/');
    }
    header.value.split(',').any(|part| {
        let Some((kind, rest)) = part.trim().split_once('/') else {
            return false;
        };
        rest.contains('/') || !MEDIA.iter().any(|name| kind.eq_ignore_ascii_case(name))
    })
}

fn headers(headers: &[Header]) -> Vec<Header> {
    let shown = |header: &Header| {
        let is_address = ADDRESSES
            .iter()
            .any(|a| header.name.eq_ignore_ascii_case(a));
        let is_any = header.value == "*";
        Header {
            name: brief(&header.name),
            value: match &header.value {
                value if is_address && !is_any => address(value),
                // One in a place where none belongs.
                _ if has_path(header) => HIDDEN.into(),
                value => brief(value),
            },
        }
    };
    headers.iter().map(shown).collect()
}

fn body(body: &Option<Body>) -> Option<Body> {
    body.as_ref().map(|body| Body {
        fields: body.fields.iter().map(|line| brief(line)).collect(),
        missing: body.missing.clone(),
    })
}

impl Report {
    /// Without the title of the page, the cookies, the numbers and lengths of hidden
    /// values, and every part of a path that is no known word.
    pub fn to_share(&self) -> Self {
        let mut report = self.clone();
        report.tab.address = address(&self.tab.address);
        report.tab.title = server(&report.tab.address).to_owned();
        report.cookies = None;
        report.unfamiliar = Vec::new();
        for request in &mut report.requests {
            // Only for the one who listened.
            request.site = String::new();
            request.cause_ms = None;
            request.address = address(&request.address);
            request.reason = request.reason.as_deref().map(sentence);
            request.mime = request.mime.as_deref().map(brief);
            request.request_headers = headers(&request.request_headers);
            request.response_headers = headers(&request.response_headers);
            request.request_body = body(&request.request_body);
            request.response_body = body(&request.response_body);
        }
        report
    }

    /// What [`Report::to_share`] or `ohand net listen --json` gave as JSON.
    pub fn read(text: &[u8]) -> Result<Self, String> {
        let value: Value = serde_json::from_slice(text).map_err(|_| "it is no JSON")?;
        if value["format"] != FORMAT || !value["requests"].is_array() {
            return Err("it is no recording of `ohand net`".into());
        }
        if value["version"] != VERSION {
            return Err("another version of ohand made it".into());
        }
        serde_json::from_value(value).map_err(|_| "it is not complete".into())
    }

    /// A bug report for a Markdown reader. Call it on [`Report::to_share`].
    pub fn markdown(&self) -> String {
        // Indent every line from the page, even when it contains Markdown fences.
        fn literal(out: &mut String, text: &str) {
            for line in text.lines() {
                let _ = writeln!(out, "    {line}");
            }
        }

        let mut out = String::from("# Safari network report\n\n## Summary\n\n");
        literal(&mut out, &self.summary());
        for note in &self.notes {
            literal(&mut out, &format!("Note: {note}"));
        }

        out.push_str("\n## Failed requests\n\n");
        let mut failed = self.requests.iter().filter(|r| r.has_failed()).peekable();
        if failed.peek().is_none() {
            out.push_str("No failures recorded.\n");
        }
        for request in failed {
            literal(&mut out, &request.to_string());
        }

        out.push_str("\n## Steps to repeat\n\nOpen this page in Safari on the iPhone. Fill in hidden parts privately.\n\n");
        literal(&mut out, &self.tab.address);
        if self.taps.is_empty() {
            out.push_str("\nNo taps by ohand were recorded. Add the steps you took.\n");
        } else {
            out.push_str(
                "\nRepeat these taps in order. Add any actions by hand and any missing names.\n\n",
            );
            for tap in &self.taps {
                literal(&mut out, &self.about(tap));
            }
            out.push_str(
                "\nTiming alone links a request to a tap. The page may have sent it anyway.\n",
            );
        }

        out.push_str("\n## Details\n");
        if self.requests.is_empty() {
            out.push_str("\nNo requests recorded.\n");
        }
        for request in &self.requests {
            let _ = writeln!(out, "\n### Request {}\n", request.number);
            literal(&mut out, &request.details(self.requests.len()));
        }
        out
    }

    fn start(&self) -> Option<OffsetDateTime> {
        let ms = i128::from(self.started?);
        OffsetDateTime::from_unix_timestamp_nanos(ms * 1_000_000).ok()
    }

    /// For developer tools. Call it on [`Report::to_share`].
    pub fn har(&self) -> String {
        let mut comment = "Made by ohand. Values, cookies and unknown parts of paths are hidden, \
                           and times are when ohand heard of a request."
            .to_owned();
        let start = self.start().unwrap_or_else(|| {
            comment += " When it was recorded is not known, so the date is wrong.";
            OffsetDateTime::UNIX_EPOCH
        });
        let entries: Vec<_> = self.requests.iter().map(|r| r.entry(start)).collect();
        let har = json!({"log": {
            "version": "1.2",
            "creator": {"name": "ohand", "version": env!("CARGO_PKG_VERSION")},
            "pages": [],
            "entries": entries,
            "comment": comment,
        }});
        crate::check::visible_json(&har) + "\n"
    }

    /// One table with headings for its rows and columns, so that a screen reader can say
    /// where it is. Call it on [`Report::to_share`].
    pub fn html(&self) -> String {
        let title = format!("Network activity of {}", self.tab.title);
        let title = escaped(&title);
        let mut out = format!(
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <title>{title}</title>\n</head>\n<body>\n<h1>{title}</h1>\n"
        );
        for line in self.summary().lines() {
            let _ = writeln!(out, "<p>{}</p>", escaped(line));
        }
        if !self.taps.is_empty() {
            out += "<h2>Taps</h2>\n<ul>\n";
            for tap in &self.taps {
                let _ = writeln!(out, "<li>{}</li>", escaped(&self.about(tap)));
            }
            out += "</ul>\n";
        }
        out += "<h2>Requests</h2>\n";
        if !self.requests.is_empty() {
            out += "<table>\n<caption>Requests in the order in which they were sent</caption>\n\
                    <thead>\n<tr>";
            for name in ["Request", "Result", "Time", "Received", "After"] {
                let _ = write!(out, "<th scope=\"col\">{name}</th>");
            }
            out += "</tr>\n</thead>\n<tbody>\n";
        }
        for request in &self.requests {
            let mut result = request.result();
            result.extend(request.reason.clone());
            let slow = if request.is_slow() { ", slow" } else { "" };
            let ms = request.ms.map(|ms| in_words(ms) + slow);
            let _ = write!(
                out,
                "<tr><th scope=\"row\">{}</th>",
                escaped(&request.what())
            );
            let unknown = || "not known".to_owned();
            for text in [
                result.join(", "),
                ms.unwrap_or_else(unknown),
                request.size().unwrap_or_else(unknown),
                request
                    .after_tap
                    .map_or("no tap".into(), |tap| format!("tap {tap}")),
            ] {
                let _ = write!(out, "<td>{}</td>", escaped(&text));
            }
            out += "</tr>\n";
        }
        if !self.requests.is_empty() {
            out += "</tbody>\n</table>\n";
        }
        for note in &self.notes {
            let _ = writeln!(out, "<p>Note: {}</p>", escaped(note));
        }
        out + "</body>\n</html>\n"
    }
}

fn server(address: &str) -> &str {
    let rest = address.split_once("://").map_or("", |(_, rest)| rest);
    match rest.split(['/', '?', '#']).next() {
        None | Some("") => "a page",
        Some(server) => server,
    }
}

fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            c => out.push(c),
        }
    }
    out
}

impl Request {
    /// Such as `3. POST shop.example/api/cart`.
    fn what(&self) -> String {
        format!("{}. {}", self.number, self.name())
    }

    fn entry(&self, start: OffsetDateTime) -> Value {
        let at = start + Duration::milliseconds(self.at_ms.unwrap_or(0) as i64);
        let at = at.format(&Rfc3339).unwrap_or_default();
        let list = |headers: &[Header]| -> Vec<_> {
            let one = |h: &Header| json!({"name": h.name, "value": h.value});
            headers.iter().map(one).collect()
        };
        let address = self.address.split('#').next().unwrap_or_default();
        let query = address.split_once('?').map_or("", |(_, query)| query);
        let query: Vec<_> = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                json!({"name": name, "value": value})
            })
            .collect();
        let find = |headers: &[Header], name: &str| {
            let found = headers.iter().find(|h| h.name.eq_ignore_ascii_case(name));
            found.map_or(String::new(), |h| h.value.clone())
        };
        let text = |body: &Body| match &body.missing {
            Some(why) => ("".into(), format!("Not shown, {why}.")),
            None => (
                body.fields.join("\n"),
                "Only names and kinds of values.".to_owned(),
            ),
        };
        // -1 is how HAR says that a size is not known.
        let received = self.bytes.map_or(-1, |n| n as i64);
        let mut request = json!({
            "method": self.method.as_deref().unwrap_or("GET"),
            "url": self.address,
            "httpVersion": "",
            "cookies": [],
            "headers": list(&self.request_headers),
            "queryString": query,
            "headersSize": -1,
            "bodySize": -1,
        });
        if self.method.is_none() {
            request["comment"] = "The method is not known.".into();
        }
        if let Some(body) = &self.request_body {
            let (text, comment) = text(body);
            let kind = find(&self.request_headers, "content-type");
            request["postData"] =
                json!({"mimeType": kind, "params": [], "text": text, "comment": comment});
        }
        let mut content = json!({
            "size": self.body_bytes.unwrap_or(0),
            "mimeType": self.mime.as_deref().unwrap_or("x-unknown"),
        });
        if let Some(body) = &self.response_body {
            let (text, comment) = text(body);
            content["text"] = text.into();
            content["comment"] = comment.into();
        } else if self.body_bytes.is_none() {
            content["comment"] = "The size is small or not known.".into();
        }
        let ms = self.ms.unwrap_or(0);
        let mut comment = vec![self.result().join(", ")];
        comment.extend(self.reason.clone());
        comment.extend(self.after_tap.map(|tap| format!("after tap {tap}")));
        json!({
            "startedDateTime": at,
            "time": ms,
            "request": request,
            "response": {
                "status": self.status.unwrap_or(0),
                "statusText": "",
                "httpVersion": "",
                "cookies": [],
                "headers": list(&self.response_headers),
                "content": content,
                "redirectURL": find(&self.response_headers, "location"),
                "headersSize": -1,
                "bodySize": received,
            },
            "cache": {},
            "timings": {"send": 0, "wait": ms, "receive": 0},
            "comment": comment.join(", "),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Cookie, State, hide::Hider, taps::tests::report};

    /// What is in the address, a header, a reason and the title.
    fn with(address: &str) -> Report {
        let mut hider = Hider::new();
        let mut report = report(&[5]);
        report.tab.title = "Mina Park".into();
        report.tab.address = hider.address(address);
        let request = &mut report.requests[0];
        request.address = hider.address(address);
        request.reason = Some(hider.reason(&format!("No answer from {address}")));
        let value = hider.header("Location", address);
        let name = "Location".into();
        request.response_headers = vec![Header { name, value }];
        let name = "Vary".into();
        let value = hider.header("Vary", address);
        request.request_headers = vec![Header { name, value }];
        report
    }

    fn formats(report: &Report) -> [String; 5] {
        let report = report.to_share();
        [
            report.plain(),
            report.html(),
            report.har(),
            report.json(),
            report.markdown(),
        ]
    }

    #[test]
    fn markdown_puts_failures_before_steps_and_keeps_details_in_order() {
        use crate::network::Input;

        let mut recording = report(&[200, 900]);
        recording.requests[0].status = Some(200);
        recording.requests[1].status = Some(500);
        recording.requests[1].response_body = Some(Body {
            fields: vec!["~~~".into(), "# Page text".into()],
            missing: None,
        });
        recording.tie(vec![
            Input::Tap {
                at_ms: 100,
                name: Some("Pay".into()),
            },
            Input::Tap {
                at_ms: 800,
                name: None,
            },
        ]);
        recording.notes.push("some taps may be missing.".into());
        let text = recording.to_share().markdown();
        let (summary, rest) = text.split_once("## Failed requests").unwrap();
        assert!(summary.contains("2 requests: 1 failed"));
        assert!(summary.contains("some taps may be missing"));
        let (failed, rest) = rest.split_once("## Steps to repeat").unwrap();
        assert!(failed.contains("500 server error") && !failed.contains("200 OK"));
        let (steps, details) = rest.split_once("## Details").unwrap();
        let (first, second) = steps.split_once("Tap 2, name not kept").unwrap();
        assert!(first.contains("Tap 1, \"Pay\"") && second.contains("1 request, and it failed"));
        let (first, second) = details.split_once("### Request 2").unwrap();
        assert!(first.contains("200 OK") && second.contains("After: tap 2"));
        assert!(second.contains("    ~~~\n    # Page text"));
    }

    #[test]
    fn markdown_does_not_infer_steps_or_success_from_silence() {
        let mut recording = report(&[]);
        recording.heard = false;
        let text = recording.to_share().markdown();
        assert!(text.contains("No network events received"));
        assert!(text.contains("No taps by ohand were recorded"));
        assert!(text.contains("No requests recorded"));
    }

    #[test]
    fn a_random_token_in_a_path_is_in_no_saved_format() {
        for token in [
            "xKjPqw",
            "qzkfjw",
            "k3J9x",
            "4821",
            "aB-cD",
            "7f3a.9b",
            "mina",
            "cart7x",
            "v2x9",
            "토큰값",
            "cart,k3J9x",
            "k3J9x.js",
            "sekret",
        ] {
            let address = format!("https://shop.example/api/v2/{token}/cart/list.json");
            for text in formats(&with(&address)) {
                assert!(!text.contains(token), "{token}: {text}");
                let path = "shop.example/api/v2/[hidden]/cart/list.json";
                assert!(text.contains(path), "{text}");
                assert!(!text.contains("Mina"), "{text}");
            }
        }
    }

    #[test]
    fn saved_paths_follow_the_same_rules_after_decoding() {
        for path in [
            "/orders/mina%3Fpark/hong-gildong",
            "/orders/mina%23park/hong-gildong",
            "/orders/hong-gildong/https://shop.example/cart",
        ] {
            for prefix in ["", "https://shop.example"] {
                for text in formats(&with(&format!("{prefix}{path}"))) {
                    assert!(!text.contains("hong-gildong"), "{text}");
                }
            }
        }
    }

    #[test]
    fn relative_paths_in_headers_are_hidden_in_every_format() {
        for path in [
            "../orders/hong-gildong",
            "./orders/hong-gildong",
            "orders/hong-gildong",
            "Accept, ../orders/hong-gildong",
        ] {
            let mut recording = with("https://shop.example/cart");
            let request = &mut recording.requests[0];
            request.request_headers[0].value = Hider::new().header("Vary", path);
            request.response_headers.push(Header {
                name: "Accept".into(),
                value: path.into(),
            });
            let shared = recording.to_share();
            for header in [
                &shared.requests[0].request_headers[0],
                &shared.requests[0].response_headers[1],
            ] {
                assert!(!header.value.contains("hong-gildong"), "{header:?}");
            }
            for text in formats(&recording) {
                assert!(!text.contains("hong-gildong"), "{text}");
            }
        }
        let types = [
            Header {
                name: "Content-Type".into(),
                value: "text/html; charset=utf-8".into(),
            },
            Header {
                name: "Accept".into(),
                value: "application/json, */*".into(),
            },
        ];
        assert_eq!(headers(&types), types);
    }

    #[test]
    fn known_words_stay_and_values_go() {
        for (from, to) in [
            ("https://shop.example/", "https://shop.example/"),
            (
                "https://a.example:8443/wp/app/orderItems?q=shoes&page=2#top",
                "https://a.example:8443/[hidden]/app/orderItems?q=[hidden]&page=[hidden]#[hidden]",
            ),
            (
                "https://me:pass@a.example/token/abc",
                "https://a.example/token/[hidden]",
            ),
            (
                "https://k3j9x7f3a1b2.cdn.example/a",
                "https://hidden.cdn.example/[hidden]",
            ),
            ("data:text/html,abc", "data:[hidden]"),
            ("/login?next=/a", "/login?next=[hidden]"),
        ] {
            let shown = address(&Hider::new().address(from));
            assert_eq!(shown, to);
            // Once more changes nothing.
            assert_eq!(address(&shown), to);
        }
    }

    #[test]
    fn cookies_and_the_numbers_of_values_are_left_out() {
        let mut report = with("https://shop.example/cart?id=5");
        report.cookies = Some(vec![Cookie {
            name: "visitor".into(),
            value: "[hidden 7, 1 to 15 characters]".into(),
            domain: None,
            path: Some("/k3J9x".into()),
            expires: None,
            session: None,
            http_only: None,
            secure: None,
            same_site: None,
        }]);
        for text in formats(&report) {
            for gone in ["visitor", "k3J9x", "characters", "[hidden 1"] {
                assert!(!text.contains(gone), "{gone}: {text}");
            }
        }
        let shared = report.to_share();
        assert_eq!(shared.to_share(), shared);
        assert_eq!(Report::read(shared.json().as_bytes()), Ok(shared));
        for other in [
            "",
            "[]",
            "{}",
            r#"{"format": "ohand.net", "version": 2, "requests": []}"#,
        ] {
            assert!(Report::read(other.as_bytes()).is_err());
        }
    }

    #[test]
    fn a_har_has_what_the_format_asks_for() {
        let mut report = report(&[1500]);
        report.started = Some(1_767_225_600_000);
        let request = &mut report.requests[0];
        request.address = "https://shop.example/pay?id=[hidden 1, 1 to 15 characters]&b=".into();
        (request.method, request.status) = (Some("POST".into()), Some(500));
        (request.state, request.ms) = (State::Finished, Some(210));
        request.request_body = Some(Body {
            fields: vec!["pin: text [hidden 2, 1 to 15 characters]".into()],
            missing: None,
        });
        let har: Value = serde_json::from_str(&report.to_share().har()).unwrap();
        assert_eq!(har["log"]["version"], "1.2");
        let entry = &har["log"]["entries"][0];
        assert_eq!(entry["startedDateTime"], "2026-01-01T00:00:01.5Z");
        assert_eq!(
            (&entry["time"], &entry["timings"]["wait"]),
            (&json!(210), &json!(210))
        );
        assert_eq!(entry["comment"], "500 server error");
        assert_eq!(entry["response"]["status"], 500);
        let request = &entry["request"];
        assert_eq!(request["url"], "https://shop.example/pay?id=[hidden]&b=");
        let query = json!([{"name": "id", "value": "[hidden]"}, {"name": "b", "value": ""}]);
        assert_eq!(request["queryString"], query);
        assert_eq!(request["postData"]["text"], "pin: text [hidden]");
        assert_eq!(
            (&request["cookies"], &request["bodySize"]),
            (&json!([]), &json!(-1))
        );
    }

    #[test]
    fn the_table_has_headings_and_no_code_of_the_page() {
        let mut report = report(&[5, 6]);
        report.requests[0].request_headers = Vec::new();
        report.requests[1].reason = Some("<script>&\"".into());
        let html = report.to_share().html();
        assert_eq!(html.matches("<th scope=\"col\">").count(), 5);
        assert_eq!(html.matches("<th scope=\"row\">").count(), 2);
        assert!(html.contains("<caption>") && html.contains("&lt;script&gt;&amp;&quot;"));
        assert!(!html.contains("<script"), "{html}");
    }
}
