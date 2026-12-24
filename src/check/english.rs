//! Every English word of the plain text.

use super::{
    Finding, Kind, Level, MINIMUM, NotJudged, RECOMMENDED, Refusal, Report, Rule, Unchecked, Why,
    is_blank, quoted,
};

/// Of the elements in one line.
const MOST_LISTED: usize = 5;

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
    let groups = groups(&report.findings, report.names_left_out);
    let mut lines = vec![summary(report, &groups)];
    lines.extend(
        groups
            .iter()
            .enumerate()
            .map(|(i, group)| format!("{}. {}", i + 1, finding(group, report.names_left_out))),
    );
    lines.extend(report.not_judged.iter().map(not_judged));
    let unchecked: Vec<_> = report
        .not_checked
        .iter()
        .map(|part| match part {
            Unchecked::Contrast => "contrast",
            Unchecked::CutOffText => "cut-off text",
            Unchecked::PicturesWithoutDescription => "pictures without a description",
            Unchecked::MeaningOfNames => "whether the names make sense",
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

/// Someone who only hears this line has to know what was not judged too.
fn summary(report: &Report, groups: &[Vec<&Finding>]) -> String {
    let app = report.app.name.as_deref().map_or("App".into(), quoted);
    let elements = count(report.elements, "element", "elements");
    if !report.complete {
        return format!("{app}, {elements}. Nothing was judged.");
    }
    if report.findings.is_empty() {
        return format!("{app}, {elements}. {}.", nothing_found(report));
    }
    let found = [
        (Level::Problem, "possible problem", "possible problems"),
        (Level::Confirm, "to confirm", "to confirm"),
        (Level::Advice, "recommendation", "recommendations"),
    ]
    .into_iter()
    .filter_map(|(level, one, many)| {
        let n = report.count(level);
        let lines = groups.iter().filter(|g| g[0].level == level).count();
        let found = count(n, one, many);
        match n {
            0 => None,
            _ if lines < n => Some(format!("{found} in {}", count(lines, "line", "lines"))),
            _ => Some(found),
        }
    });
    let open = report.not_fully_judged();
    let open = (open > 0).then(|| format!("{open} not fully judged"));
    let found: Vec<_> = found.chain(open).collect();
    format!("{app}, {elements}. {}.", found.join(", "))
}

/// It must not sound as if all is well when little or nothing was judged.
fn nothing_found(report: &Report) -> String {
    let (all, open) = (report.elements, report.not_fully_judged());
    let were = if open == 1 { "was" } else { "were" };
    let some = count(open, "element", "elements");
    if open == all {
        let fully = match report.not_judged_at_all() {
            n if n == all => "",
            _ => "fully ",
        };
        return match all {
            1 => format!("The only element was not {fully}judged"),
            _ => format!("None of the {all} elements was {fully}judged"),
        };
    }
    match (report.controls, open) {
        (0, 0) => "No buttons or fields found, so nothing was checked".into(),
        (0, _) => format!("No buttons or fields found, and {some} {were} not judged"),
        (_, 0) => "Nothing found by the checks that ran".into(),
        _ => format!("Nothing found by the checks that ran, but {some} {were} not fully judged"),
    }
}

/// Findings that would sound the same, one after the other. With names they differ.
fn groups(findings: &[Finding], names_left_out: bool) -> Vec<Vec<&Finding>> {
    let mut groups: Vec<Vec<&Finding>> = Vec::new();
    for finding in findings {
        let sounds = |f: &Finding| {
            let size = f.elements.first().map(|e| (e.kind, e.size));
            let size = size.map(|(kind, size)| (kind, size.filter(|_| f.rule != Rule::NoName)));
            (f.level, f.rule, size)
        };
        let is_alone = finding.rule == Rule::SameName || !names_left_out;
        let same = groups
            .iter_mut()
            .find(|group| !is_alone && sounds(group[0]) == sounds(finding));
        match same {
            Some(group) => group.push(finding),
            None => groups.push(vec![finding]),
        }
    }
    groups
}

/// With `places`, it says where each element is.
fn finding(group: &[&Finding], places: bool) -> String {
    let finding = group[0];
    let level = match finding.level {
        Level::Problem => "Possible problem",
        Level::Confirm => "To confirm",
        Level::Advice => "Recommendation",
    };
    let elements: Vec<_> = group.iter().flat_map(|f| &f.elements).collect();
    let refs = elements
        .iter()
        .map(|e| match e.at.filter(|_| places) {
            // Like the place in `ohand screen`.
            Some(at) => format!("{} @{:.0},{:.0}", e.id, at.x, at.y),
            None => e.id.clone(),
        })
        .collect();
    let refs = some(refs);
    let Some(first) = elements.first() else {
        return level.into();
    };
    let named = first.name.as_deref().filter(|n| !is_blank(n));
    let what = match (named, group.len()) {
        (Some(name), _) => format!("{} {}", kind(first.kind), quoted(name)),
        // It has none, or it was left out of the report.
        (None, 1) => kind(first.kind).into(),
        (None, n) => format!("{n} {}", kinds(first.kind)),
    };
    match finding.rule {
        Rule::NoName => format!(
            "{level}. {what} without a name, {refs}. Give {} that says what it does. WCAG 4.1.2.",
            if group.len() == 1 {
                "it a name"
            } else {
                "each a name"
            }
        ),
        Rule::SmallTarget => {
            let is_under = |least: f64| {
                let size = first.size.map(|s| s.width.min(s.height));
                size.is_some_and(|side| side < least)
            };
            let size = first
                .size
                .map(|s| format!("{} by {} points", s.width, s.height))
                .unwrap_or_default();
            let limit = if is_under(MINIMUM) {
                format!("Apple's minimum is {MINIMUM} by {MINIMUM}")
            } else {
                format!("Apple recommends {RECOMMENDED} by {RECOMMENDED}")
            };
            let but = match finding.level {
                Level::Confirm => " A link inside of a text may be smaller.",
                _ => "",
            };
            format!("{level}. {what}, {refs}. Small, {size}. {limit}.{but}")
        }
        Rule::SameName => {
            let n = elements.len();
            let same = named.map_or("have the same name".into(), |name| {
                format!("are called {}", quoted(name.trim()))
            });
            format!("{level}. {n} elements {same}, {refs}. Can they be told apart by ear?")
        }
    }
}

fn not_judged(open: &NotJudged) -> String {
    let number = count(open.elements.len(), "element", "elements");
    let (what, why) = match open.why {
        Why::ScreenIncomplete => {
            return "Not judged: part of the screen did not arrive. Read it again.".into();
        }
        // Which ones does not matter to anybody.
        Why::KeySize => {
            let keys = count(open.elements.len(), "key", "keys");
            return format!("Not judged: the size of {keys}, because keys are not measured.");
        }
        Why::TypeUnknown => (number, "the iPhone did not say what kind of element it is"),
        Why::NameUnknown => (
            format!("the name of {number}"),
            "none arrived, or it was left out because it may be secret. Check it by ear",
        ),
        Why::SizeUnknown => (format!("the size of {number}"), "none arrived"),
    };
    let which = some(open.elements.clone());
    format!("Not judged: {what}, because {why}. Which: {which}.")
}

/// The first few, because more are hard to follow by ear. The JSON has all of them.
fn some(mut parts: Vec<String>) -> String {
    let more = parts.len().saturating_sub(MOST_LISTED);
    if more > 0 {
        parts.truncate(MOST_LISTED);
        parts.push(format!("and {more} more"));
    }
    parts.join(", ")
}

fn kinds(of: Kind) -> &'static str {
    match of {
        Kind::Switch => "switches",
        Kind::SearchField => "search fields",
        Kind::Link => "links",
        Kind::Key => "keys",
        Kind::Button => "buttons",
        Kind::Heading => "headings",
        Kind::Text => "texts",
        Kind::TextField => "text fields",
        Kind::PasswordField => "password fields",
        Kind::Image => "pictures",
        Kind::Slider => "sliders",
        Kind::Tab => "tabs",
        Kind::Unknown => "elements",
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
