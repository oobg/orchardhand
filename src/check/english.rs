//! Every English word of the plain text.

use super::{
    Finding, Kind, Level, MINIMUM, RECOMMENDED, Refusal, Report, Rule, Unchecked, Why, is_blank,
    quoted,
};

pub(super) fn refusal(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Protected => "Not checked. The owner protects this app.".into(),
        Refusal::BadProtectedList => {
            "Not checked. The list of protected apps has an entry that is not a bundle ID.".into()
        }
        Refusal::AppUnknown => {
            "Not checked. It is not known which app this is, so it could be a protected one.".into()
        }
        Refusal::NotRead(code) => {
            format!(
                "Not checked. The screen could not be read: {}.",
                quoted(code)
            )
        }
        Refusal::UnknownFormat => "Not checked. This is not a screen tree that ohand knows.".into(),
        Refusal::BadTree => "Not checked. The screen tree is broken.".into(),
    }
}

pub(super) fn report(report: &Report) -> String {
    let mut lines = vec![summary(report)];
    lines.extend(
        report
            .findings
            .iter()
            .enumerate()
            .map(|(i, f)| format!("{}. {}", i + 1, finding(f, report.names_left_out))),
    );
    lines.extend(report.not_judged.iter().map(|open| {
        let why = match open.why {
            Why::ScreenIncomplete => {
                return "Not judged: part of the screen did not arrive. Read it again.".to_owned();
            }
            Why::TypeUnknown => "the iPhone did not say what kind of element it is",
            Why::NameUnknown => {
                "no name arrived, or it was left out because it may be secret. Check it by ear"
            }
            Why::SizeUnknown => "no size arrived",
            Why::KeySize => "keys are not measured",
        };
        format!("Not judged: {}, because {why}.", open.elements.join(", "))
    }));
    let unchecked: Vec<_> = report
        .not_checked
        .iter()
        .map(|part| match part {
            Unchecked::Contrast => "contrast",
            Unchecked::CutOffText => "cut-off text",
            Unchecked::PicturesWithoutDescription => "pictures without a description",
            Unchecked::ElementsMissingFromTree => "elements that a screen reader does not get",
        })
        .collect();
    lines.push(format!("Not checked: {}.", unchecked.join(", ")));
    if report.names_left_out && !report.findings.is_empty() {
        lines.push("Names are left out, because they can be private.".into());
    }
    lines.extend(report.warnings.iter().map(|w| match w.as_str() {
        "cleanup_unconfirmed" => {
            "Warning: the iPhone did not confirm that reading ended. It may become slow.".to_owned()
        }
        other => format!("Warning: {}.", quoted(other)),
    }));
    lines.join("\n") + "\n"
}

fn summary(report: &Report) -> String {
    let app = report.app.name.as_deref().map_or("App".into(), quoted);
    let elements = count(report.elements, "element", "elements");
    if !report.complete {
        return format!("{app}, {elements}. Nothing was judged.");
    }
    if report.findings.is_empty() {
        return format!("{app}, {elements}. Nothing found by the checks that ran.");
    }
    let found: Vec<_> = [
        (Level::Problem, "possible problem", "possible problems"),
        (Level::Confirm, "to confirm", "to confirm"),
        (Level::Advice, "recommendation", "recommendations"),
    ]
    .into_iter()
    .map(|(level, one, many)| (report.count(level), one, many))
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| count(n, one, many))
    .collect();
    format!("{app}, {elements}. {}.", found.join(", "))
}

/// With `places`, it says where each element is.
fn finding(finding: &Finding, places: bool) -> String {
    let level = match finding.level {
        Level::Problem => "Possible problem",
        Level::Confirm => "To confirm",
        Level::Advice => "Recommendation",
    };
    let refs: Vec<_> = finding
        .elements
        .iter()
        .map(|e| match e.at.filter(|_| places) {
            // Like the place in `ohand screen`.
            Some(at) => format!("{} @{:.0},{:.0}", e.id, at.x, at.y),
            None => e.id.clone(),
        })
        .collect();
    let refs = refs.join(", ");
    let Some(first) = finding.elements.first() else {
        return level.into();
    };
    let named = first.name.as_deref().filter(|n| !is_blank(n));
    let what = match named {
        Some(name) => format!("{} {}", kind(first.kind), quoted(name)),
        None if finding.rule == Rule::NoName => format!("{} without a name", kind(first.kind)),
        // It has none, or it was left out of the report.
        None => kind(first.kind).into(),
    };
    match finding.rule {
        Rule::NoName => {
            format!("{level}. {what}, {refs}. Give it a name that says what it does. WCAG 4.1.2.")
        }
        Rule::SmallTarget => {
            let size = first
                .size
                .map(|s| format!("{} by {} points", s.width, s.height))
                .unwrap_or_default();
            let limit = match finding.level {
                Level::Problem => format!("Apple's minimum is {MINIMUM} by {MINIMUM}"),
                _ => format!("Apple recommends {RECOMMENDED} by {RECOMMENDED}"),
            };
            format!("{level}. {what}, {refs}. Small, {size}. {limit}.")
        }
        Rule::SameName => {
            let n = finding.elements.len();
            let same = named.map_or("have the same name".into(), |name| {
                format!("are called {}", quoted(name.trim()))
            });
            format!("{level}. {n} elements {same}, {refs}. Can they be told apart by ear?")
        }
    }
}

fn kind(kind: Kind) -> &'static str {
    match kind {
        Kind::Switch => "Switch",
        Kind::SearchField => "Search field",
        Kind::Link => "Link",
        Kind::Key => "Key",
        Kind::Button => "Button",
        Kind::Heading => "Heading",
        Kind::Text => "Text",
        Kind::TextField => "Text field",
        Kind::PasswordField => "Password field",
        Kind::Image => "Picture",
        Kind::Slider => "Slider",
        Kind::Tab => "Tab",
        Kind::Unknown => "Element",
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
