//! The report as a file for people: text, a table and a bug report. None of them has
//! names from the screen.

use std::fmt::Write;

use super::{Language, Report, english};

/// How a report is written into a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// For [`super::compare::read`].
    Json,
    Text,
    /// A table with headings for its rows and columns, so that a screen reader can say
    /// where it is.
    Html,
    /// A bug report in Markdown.
    Bug,
}

impl Format {
    /// By how the name of the file ends.
    pub fn of(ending: Option<&str>) -> Self {
        match ending.map(str::to_ascii_lowercase).as_deref() {
            Some("txt") => Self::Text,
            Some("html" | "htm") => Self::Html,
            Some("md") => Self::Bug,
            _ => Self::Json,
        }
    }
}

/// One or more findings that are explained in the same words.
pub(super) struct Entry {
    pub title: String,
    /// Each with its heading.
    pub parts: Vec<(&'static str, String)>,
    /// The name and the address.
    pub rule: (&'static str, String),
}

/// All words of a file.
pub(super) struct Page {
    pub title: &'static str,
    /// Each with its heading. Only these can have text from outside.
    pub facts: Vec<(&'static str, String)>,
    pub summary: String,
    pub entries: Vec<Entry>,
    pub rule: &'static str,
    pub limits: Vec<String>,
    /// To repeat it.
    pub steps: &'static [&'static str],
    pub headings: Headings,
}

pub(super) struct Headings {
    pub found: &'static str,
    /// Of the table.
    pub order: &'static str,
    pub limits: &'static str,
    pub steps: &'static str,
}

impl Report {
    /// The names on the screen are left out, also when this report has them.
    pub fn file(&self, format: Format, language: Language) -> String {
        let report = self.clone().without_names();
        let page = || match language {
            Language::English => english::page(&report),
        };
        match format {
            Format::Json => report.json(),
            Format::Text => text(&page()),
            Format::Html => html(&page()),
            Format::Bug => bug(&page()),
        }
    }
}

fn text(page: &Page) -> String {
    let mut out = format!("{}\n\n", page.title);
    for (name, value) in &page.facts {
        let _ = writeln!(out, "{name}: {value}");
    }
    let _ = writeln!(out, "\n{}", page.summary);
    for entry in &page.entries {
        let _ = writeln!(out, "\n{}", entry.title);
        for (name, value) in &entry.parts {
            let _ = writeln!(out, "{name}: {value}");
        }
        let (name, address) = &entry.rule;
        let _ = writeln!(out, "{}: {name}, {address}", page.rule);
    }
    let _ = writeln!(out, "\n{}", page.headings.limits);
    for line in &page.limits {
        let _ = writeln!(out, "{line}");
    }
    out
}

fn html(page: &Page) -> String {
    let title = escaped(page.title);
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>{title}</title>\n</head>\n<body>\n<h1>{title}</h1>\n"
    );
    for (name, value) in &page.facts {
        let _ = writeln!(out, "<p>{}: {}</p>", escaped(name), escaped(value));
    }
    let _ = writeln!(out, "<p>{}</p>", escaped(&page.summary));
    if let Some(first) = page.entries.first() {
        let found = escaped(page.headings.found);
        let _ = write!(
            out,
            "<h2>{found}</h2>\n<table>\n<caption>{}</caption>\n<thead>\n<tr>\
             <th scope=\"col\">{found}</th>",
            escaped(page.headings.order)
        );
        let names = first.parts.iter().map(|(name, _)| *name);
        for name in names.chain([page.rule]) {
            let _ = write!(out, "<th scope=\"col\">{}</th>", escaped(name));
        }
        out += "</tr>\n</thead>\n<tbody>\n";
        for entry in &page.entries {
            let _ = write!(out, "<tr><th scope=\"row\">{}</th>", escaped(&entry.title));
            for (_, value) in &entry.parts {
                let _ = write!(out, "<td>{}</td>", escaped(value));
            }
            let (name, address) = &entry.rule;
            let _ = writeln!(
                out,
                "<td><a href=\"{}\">{}</a></td></tr>",
                escaped(address),
                escaped(name)
            );
        }
        out += "</tbody>\n</table>\n";
    }
    let _ = writeln!(out, "<h2>{}</h2>\n<ul>", escaped(page.headings.limits));
    for line in &page.limits {
        let _ = writeln!(out, "<li>{}</li>", escaped(line));
    }
    out + "</ul>\n</body>\n</html>\n"
}

fn bug(page: &Page) -> String {
    let mut out = format!("# {}\n\n", page.title);
    for (name, value) in &page.facts {
        // A bug tracker would turn some of it into links, or tell a person called like it.
        let _ = writeln!(out, "- {name}: `{}`", value.replace('`', "'"));
    }
    let _ = writeln!(out, "\n{}\n\n## {}\n", page.summary, page.headings.steps);
    for (number, step) in (1..).zip(page.steps) {
        let _ = writeln!(out, "{number}. {step}");
    }
    if !page.entries.is_empty() {
        let _ = writeln!(out, "\n## {}", page.headings.found);
    }
    for entry in &page.entries {
        let _ = writeln!(out, "\n### {}\n", entry.title);
        for (name, value) in &entry.parts {
            let _ = writeln!(out, "- **{name}:** {value}");
        }
        let (name, address) = &entry.rule;
        let _ = writeln!(out, "- **{}:** [{name}]({address})", page.rule);
    }
    let _ = writeln!(out, "\n## {}\n", page.headings.limits);
    for line in &page.limits {
        let _ = writeln!(out, "- {line}");
    }
    out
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
