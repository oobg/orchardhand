//! Every English word of the plain text.

use super::{
    Finding, Found, Kind, Level, MINIMUM, NotJudged, RECOMMENDED, Refusal, Report, Rule, Size,
    Unchecked, Why,
    compare::{Comparison, Unlike},
    is_blank, quoted,
};

/// Of the elements in one line. More are hard to follow by ear.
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
    let mut lines = vec![summary(report)];
    lines.extend(
        report
            .findings
            .iter()
            .enumerate()
            .map(|(i, f)| format!("{}. {}", i + 1, finding(f, report.screen))),
    );
    lines.extend(limits(&report.not_judged, &report.not_checked));
    if report.names_left_out && !report.findings.is_empty() {
        lines.push("Names are left out, because they can be private.".into());
    }
    lines.extend(warnings(&report.warnings));
    lines.join("\n") + "\n"
}

/// What nobody should take for being fine.
fn limits(not_judged: &[NotJudged], not_checked: &[Unchecked]) -> Vec<String> {
    let mut lines: Vec<_> = not_judged
        .iter()
        .map(|open| {
            let why = match open.why {
                Why::ScreenIncomplete => {
                    return "Not judged: part of the screen did not arrive. Read it again."
                        .to_owned();
                }
                Why::TypeUnknown => "the iPhone did not say what kind they are",
                Why::NameUnknown => "no name arrived. Check them by ear",
                Why::SizeUnknown => "no size arrived",
                Why::KeySize => "keys are not measured",
            };
            let number = count(open.elements.len(), "element", "elements");
            let which = some(open.elements.clone(), ", ");
            format!("Not judged: {number}, because {why}. Which: {which}.")
        })
        .collect();
    let unchecked: Vec<_> = not_checked
        .iter()
        .map(|part| match part {
            Unchecked::Contrast => "contrast",
            Unchecked::CutOffText => "cut-off text",
            Unchecked::PicturesWithoutDescription => "pictures without a description",
            Unchecked::ElementsMissingFromTree => "elements that a screen reader does not get",
        })
        .collect();
    lines.push(format!("Not checked: {}.", unchecked.join(", ")));
    lines
}

fn warnings(warnings: &[String]) -> Vec<String> {
    warnings
        .iter()
        .map(|w| match w.as_str() {
            "cleanup_unconfirmed" => {
                "Warning: the iPhone did not confirm that reading ended. It may become slow."
                    .to_owned()
            }
            other => format!("Warning: {}.", quoted(other)),
        })
        .collect()
}

pub(super) fn unlike(why: Unlike) -> &'static str {
    match why {
        Unlike::NotAReport => {
            "the file is not a report of this version of ohand. Make one with `ohand check --save FILE`"
        }
        Unlike::Incomplete => {
            "part of the screen did not arrive, now or before, so nothing was compared"
        }
        Unlike::OtherApp => "the report is about another app",
        Unlike::OtherSize => {
            "the report is from a screen of another size, so places cannot be compared"
        }
    }
}

pub(super) fn comparison(it: &Comparison) -> String {
    let app = it.app.name.as_deref().map_or("App".into(), quoted);
    let day = it.before.get(..10).unwrap_or_default();
    let mut lines = vec![format!(
        "{app}, compared with the report of {day}. {} new, {} still there, {} not found any more.",
        it.new.len(),
        it.still_there.len(),
        it.not_found.len()
    )];
    let all = [
        ("New", &it.new),
        ("Still there", &it.still_there),
        ("Not found any more", &it.not_found),
    ];
    let all = all
        .into_iter()
        .flat_map(|(state, findings)| findings.iter().map(move |f| (state, f)));
    lines.extend(
        all.enumerate()
            .map(|(i, (state, f))| format!("{}. {state}. {}", i + 1, finding(f, it.screen))),
    );
    if !it.not_found.is_empty() {
        lines.push(
            "Not found any more can mean fixed, outside the screen, or not judged this time."
                .into(),
        );
    }
    let rules = it.rules_not_compared.iter().map(|rule| match rule {
        Rule::NoName => "missing names",
        Rule::SmallTarget => "small touch areas",
        Rule::SameName => "names that are used twice",
        Rule::ReadingOrder => "the reading order",
    });
    let rules: Vec<_> = rules.collect();
    if !rules.is_empty() {
        lines.push(format!(
            "Not compared, because only one report has them: {}.",
            rules.join(", ")
        ));
    }
    lines.push(
        "Things were matched by kind, size and place, because reports have no names. Compare the same screen in the same state."
            .into(),
    );
    lines.extend(limits(&it.not_judged, &it.not_checked));
    lines.extend(warnings(&it.warnings));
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

/// What is wrong comes first and where it is last, for people who listen.
fn finding(finding: &Finding, screen: Option<Size>) -> String {
    let level = match finding.level {
        Level::Problem => "Possible problem",
        Level::Confirm => "To confirm",
        Level::Advice => "Recommendation",
    };
    let Some(first) = finding.elements.first() else {
        return level.into();
    };
    let what = named(first);
    let text = match finding.rule {
        Rule::NoName => {
            let kind = kind(first.kind);
            format!("{kind} without a name. Give it a name that says what it does. WCAG 4.1.2.")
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
            format!("{what} is small, {size}. {limit}.")
        }
        Rule::SameName => {
            let n = finding.elements.len();
            let same = first
                .name
                .as_deref()
                .filter(|n| !is_blank(n))
                .map_or("have the same name".into(), |name| {
                    format!("are called {}", quoted(name.trim()))
                });
            format!("{n} elements {same}. Can they be told apart by ear?")
        }
        Rule::ReadingOrder => {
            let place = finding.elements.iter().map(|e| place(e, screen));
            let place = place.collect::<Vec<_>>().join(". It comes right after ");
            return format!(
                "{level}. {what} is read after something further down. Does this order make sense \
                 by ear? Where: {place}."
            );
        }
    };
    let places = finding.elements.iter().map(|e| place(e, screen));
    format!("{level}. {text} Where: {}.", some(places.collect(), "; "))
}

fn named(element: &Found) -> String {
    let kind = kind(element.kind);
    // It has none, or it was left out of the report.
    match element.name.as_deref().filter(|n| !is_blank(n)) {
        Some(name) => format!("{kind} {}", quoted(name)),
        None => kind.into(),
    }
}

/// In words first. The numbers are the same as in `ohand screen`.
fn place(element: &Found, screen: Option<Size>) -> String {
    let id = &element.id;
    let Some(at) = element.at else {
        return id.clone();
    };
    let third = |at: f64, whole: f64| match at / whole * 3.0 {
        at if at < 1.0 => 0,
        at if at <= 2.0 => 1,
        _ => 2,
    };
    let area = screen.map(|screen| {
        // A list can go on below the screen.
        if !(0.0..=screen.width).contains(&at.x) || !(0.0..=screen.height).contains(&at.y) {
            return " outside the screen";
        }
        [
            [" at the top left", " at the top", " at the top right"],
            [" on the left", " in the middle", " on the right"],
            [
                " at the bottom left",
                " at the bottom",
                " at the bottom right",
            ],
        ][third(at.y, screen.height)][third(at.x, screen.width)]
    });
    format!(
        "{id}{}, {:.0} across and {:.0} down",
        area.unwrap_or_default(),
        at.x,
        at.y
    )
}

/// The first few. All of them are in the JSON.
fn some(mut parts: Vec<String>, between: &str) -> String {
    let more = parts.len().saturating_sub(MOST_LISTED);
    if more > 0 {
        parts.truncate(MOST_LISTED);
        parts.push(format!("and {more} more"));
    }
    parts.join(between)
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
