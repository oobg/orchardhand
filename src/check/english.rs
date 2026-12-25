//! Every English word of the plain text.

use super::{
    Finding, Found, Kind, Level, MINIMUM, NotJudged, RECOMMENDED, Refusal, Report, Rule, Size,
    Unchecked, Why,
    compare::{Comparison, Unlike},
    is_blank, quoted,
};

/// Of the elements in one line. More are hard to follow by ear.
const MOST_LISTED: usize = 3;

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
            .map(|(i, group)| format!("{}. {}", i + 1, finding(group, report.screen))),
    );
    lines.extend(limits(
        &report.not_judged,
        &report.not_checked,
        report.screen,
    ));
    if report.names_left_out && !report.findings.is_empty() {
        lines.push("Names are left out, because they can be private.".into());
    }
    lines.extend(warnings(&report.warnings));
    lines.join("\n") + "\n"
}

/// What nobody should take for being fine.
fn limits(open: &[NotJudged], not_checked: &[Unchecked], screen: Option<Size>) -> Vec<String> {
    let mut lines: Vec<_> = open.iter().map(|open| not_judged(open, screen)).collect();
    let unchecked: Vec<_> = not_checked
        .iter()
        .map(|part| match part {
            Unchecked::Contrast => "contrast",
            Unchecked::CutOffText => "cut-off text",
            Unchecked::PicturesWithoutDescription => "pictures without a description",
            Unchecked::UnmarkedPictures => "pictures that the iPhone does not mark as pictures",
            Unchecked::MeaningOfNames => "whether names that look fine make sense",
            Unchecked::ElementsMissingFromTree => "elements that a screen reader does not get",
            Unchecked::StatesOnlyShown => "states that are only shown, such as selected or wrong",
            Unchecked::FocusOfPopups => "where a screen reader goes when something opens",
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
    let all = [
        ("new", "New", &it.new),
        ("still there", "Still there", &it.still_there),
        ("not found any more", "Not found any more", &it.not_found),
    ];
    let all = all.map(|(short, state, findings)| (short, state, findings, groups(findings, true)));
    let mut counts: Vec<_> = all
        .iter()
        .map(|(short, _, findings, groups)| match groups.len() {
            lines if lines < findings.len() => {
                let lines = count(lines, "line", "lines");
                format!("{} {short} in {lines}", findings.len())
            }
            _ => format!("{} {short}", findings.len()),
        })
        .collect();
    for (open, when) in [
        (it.not_fully_judged_before, "before"),
        (it.not_fully_judged(), "now"),
    ] {
        if open > 0 {
            counts.push(format!("{open} not fully judged {when}"));
        }
    }
    let but = match (it.controls_before, it.controls) {
        (0, 0) => " No buttons or fields found, before or now.".into(),
        (before, now) if before != now => {
            format!(" Buttons and fields: {before} before, {now} now.")
        }
        _ => String::new(),
    };
    let mut lines = vec![format!(
        "{app}, compared with the report of {day}. {}.{but}",
        counts.join(", ")
    )];
    let all = all
        .iter()
        .flat_map(|(_, state, _, groups)| groups.iter().map(move |group| (state, group)));
    lines.extend(
        all.enumerate().map(|(i, (state, group))| {
            format!("{}. {state}. {}", i + 1, finding(group, it.screen))
        }),
    );
    if !it.new.is_empty() {
        lines.push("New can also mean that it was outside the screen or not judged before.".into());
    }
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
        Rule::UnclearName => "names that say nothing",
        Rule::PictureWithoutName => "pictures without a name",
        Rule::TextNotInName => "names without the text that is shown",
        Rule::StateNotTold => "switches and sliders that do not say how they are set",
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
    lines.extend(limits(&it.not_judged, &it.not_checked, it.screen));
    lines.extend(warnings(&it.warnings));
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
    let but = match report.controls {
        0 => " No buttons or fields found.",
        _ => "",
    };
    format!("{app}, {elements}. {}.{but}", found.join(", "))
}

/// It must not sound as if all is well when little or nothing was judged.
fn nothing_found(report: &Report) -> String {
    let (all, open) = (report.elements, report.not_fully_judged());
    let were = if open == 1 { "was" } else { "were" };
    let some = count(open, "element", "elements");
    if open == all {
        let fully = match report.not_judged_at_all() {
            n if n == all && !report.has_order() => "",
            _ => "fully ",
        };
        return match all {
            1 => format!("The only element was not {fully}judged"),
            _ => format!("None of the {all} elements was {fully}judged"),
        };
    }
    match (report.controls, open) {
        (0, 0) => {
            let what = match (report.has_order(), report.pictures > 0) {
                (true, true) => "only the reading order and the names of pictures were",
                (true, false) => "only the reading order was",
                (false, true) => "only the names of pictures were",
                (false, false) => {
                    return "No buttons or fields found, so nothing was checked".into();
                }
            };
            format!("No buttons or fields found, so {what} checked, and nothing was found there")
        }
        (0, _) if report.has_order() => {
            format!("No buttons or fields found, and {some} {were} not fully judged")
        }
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
            let is_about_size = f.rule == Rule::SmallTarget;
            let size = size.map(|(kind, size)| (kind, size.filter(|_| is_about_size)));
            (f.level, f.rule, size)
        };
        let is_alone = matches!(
            finding.rule,
            Rule::SameName | Rule::ReadingOrder | Rule::TextNotInName
        ) || !names_left_out;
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

/// What is wrong comes first and where it is last, for people who listen.
fn finding(group: &[&Finding], screen: Option<Size>) -> String {
    let finding = group[0];
    let level = match finding.level {
        Level::Problem => "Possible problem",
        Level::Confirm => "To confirm",
        Level::Advice => "Recommendation",
    };
    let elements: Vec<_> = group.iter().flat_map(|f| &f.elements).collect();
    let Some(first) = elements.first() else {
        return level.into();
    };
    let is_one = group.len() == 1;
    let named = first.name.as_deref().filter(|n| !is_blank(n));
    let what = match named {
        Some(name) => format!("{} {}", kind(first.kind), quoted(name)),
        // It has none, or it was left out of the report.
        None if is_one => kind(first.kind).into(),
        None => format!("{} {}", group.len(), kinds(first.kind)),
    };
    let text = match finding.rule {
        Rule::NoName => format!(
            "{what} without a name. Give {} that says what it does. WCAG 4.1.2.",
            if is_one { "it a name" } else { "each a name" }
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
            let is = if is_one { "is" } else { "are" };
            format!("{what} {is} small, {size}. {limit}.{but}")
        }
        Rule::SameName => {
            let n = elements.len();
            let same = named.map_or("have the same name".into(), |name| {
                format!("are called {}", quoted(name.trim()))
            });
            format!("{n} elements {same}. Can they be told apart by ear?")
        }
        Rule::UnclearName => format!(
            "{what} {} a name that seems to say nothing, like the name of a file or only \
             \"button\". Is it clear by ear what {}? WCAG 2.4.6.",
            if is_one { "has" } else { "have" },
            match (first.kind, is_one) {
                (Kind::Image, true) => "it shows",
                (Kind::Image, false) => "they show",
                (_, true) => "it does",
                (_, false) => "they do",
            },
        ),
        Rule::PictureWithoutName if is_one => format!(
            "{what} without a name. If it is only for looks, hide it from screen readers. \
             Otherwise give it a name that says what it shows. WCAG 1.1.1."
        ),
        Rule::PictureWithoutName => format!(
            "{what} without a name. Hide those that are only for looks from screen readers. \
             Give the others a name that says what they show. WCAG 1.1.1."
        ),
        Rule::StateNotTold => format!(
            "{what} {} not say how {} set. Can it be heard? WCAG 4.1.2.",
            if is_one { "does" } else { "do" },
            if is_one { "it is" } else { "they are" },
        ),
        Rule::TextNotInName => {
            let text = elements.get(1).and_then(|text| text.name.as_deref());
            let text = text.map_or("a text".into(), |text| format!("the text {}", quoted(text)));
            let place: Vec<_> = elements.iter().map(|e| place(e, screen)).collect();
            return format!(
                "{level}. {what} has {text} on it that is not in its name. Somebody who says to \
                 the iPhone what they see may not reach it. WCAG 2.5.3. Where: {}.",
                place.join(". The text is ")
            );
        }
        Rule::ReadingOrder => {
            let place: Vec<_> = elements.iter().map(|e| place(e, screen)).collect();
            return format!(
                "{level}. {what} is read after something further down. Does this order make sense \
                 by ear? Where: {}.",
                place.join(". It comes right after ")
            );
        }
    };
    format!("{level}. {text} Where: {}.", places(elements, screen))
}

fn not_judged(open: &NotJudged, screen: Option<Size>) -> String {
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
            "none arrived. Check it by ear",
        ),
        Why::NameWithheld => (
            format!("the name of {number}"),
            "it was left out, as it may have something secret in it. Check it by ear",
        ),
        Why::SizeUnknown => (format!("the size of {number}"), "none arrived"),
    };
    let places = places(open.elements.iter().collect(), screen);
    format!("Not judged: {what}, because {why}. Where: {places}.")
}

/// Of the first few. All of them are in the JSON.
fn places(elements: Vec<&Found>, screen: Option<Size>) -> String {
    let more = elements.len().saturating_sub(MOST_LISTED);
    let first = elements.into_iter().take(MOST_LISTED);
    let mut places: Vec<_> = first.map(|e| place(e, screen)).collect();
    if more > 0 {
        places.push(format!("and {more} more"));
    }
    places.join("; ")
}

/// In words first. The numbers are the same as in `ohand screen`.
fn place(element: &Found, screen: Option<Size>) -> String {
    let id = &element.id;
    let Some(at) = element.at else {
        return format!("{id}, without a place");
    };
    let third = |at: f64, whole: f64| match at / whole * 3.0 {
        at if at < 1.0 => 0,
        at if at <= 2.0 => 1,
        _ => 2,
    };
    let area = match screen {
        // A list goes on above and below the screen. Numbers would not help there.
        Some(screen)
            if !(0.0..=screen.width).contains(&at.x) || !(0.0..=screen.height).contains(&at.y) =>
        {
            return format!("{id}, not on the screen");
        }
        Some(screen) => [
            [" at the top left", " at the top", " at the top right"],
            [" on the left", " in the middle", " on the right"],
            [
                " at the bottom left",
                " at the bottom",
                " at the bottom right",
            ],
        ][third(at.y, screen.height)][third(at.x, screen.width)],
        None => "",
    };
    format!("{id}{area}, {:.0} across and {:.0} down", at.x, at.y)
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
