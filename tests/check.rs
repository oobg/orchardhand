//! Checks made-up screens. No text here comes from a real app.

use orchardhand::check::{
    Format, Language, Level, Refusal, Report, Rule, Why, check,
    compare::{self, Comparison, Unlike},
};
use serde_json::{Value, json};

const APP: &str = "com.example.shop";
const NONE: [&str; 0] = [];

fn element(id: &str, kind: &str, name: Value, width: f64, height: f64) -> Value {
    json!({
        "ref": id, "type": kind, "name": name, "value": null, "value_status": "absent",
        "on": null, "enabled": null,
        "frame": { "x": 0, "y": 0, "width": width, "height": height },
        "tap": null, "parent": null, "identifier": null, "raw": { "bits": [] }
    })
}

fn tree(elements: Vec<Value>) -> Value {
    json!({
        "format": "ohand.tree", "version": 1, "screen_id": "7f3a-12",
        "captured_at": "2026-01-02T03:04:05Z", "complete": true, "missing": [], "warnings": [],
        "app": { "name": "Shop", "bundle_id": APP },
        "screen": { "width": 390, "height": 844, "orientation": "portrait" },
        "elements": elements
    })
}

fn run(tree: &Value) -> Report {
    check(&tree.to_string(), NONE).expect("the tree is fine")
}

fn plain(tree: &Value) -> String {
    run(tree).plain(Language::English)
}

fn found(report: &Report) -> Vec<(Level, Rule, Vec<&str>)> {
    report
        .findings
        .iter()
        .map(|f| {
            let refs = f.elements.iter().map(|e| e.id.as_str()).collect();
            (f.level, f.rule, refs)
        })
        .collect()
}

fn open(report: &Report) -> Vec<(Why, Vec<&str>)> {
    report
        .not_judged
        .iter()
        .map(|n| (n.why, n.elements.iter().map(|e| e.id.as_str()).collect()))
        .collect()
}

#[test]
fn says_the_result_first_and_the_most_serious_first() {
    let screen = tree(vec![
        element("e1", "heading", json!("장바구니"), 200.0, 20.0),
        element("e2", "button", json!("Help"), 40.0, 44.0),
        element("e3", "button", json!("삭제"), 44.0, 44.0),
        element("e4", "button", json!("삭제"), 44.0, 44.0),
        element("e5", "button", json!(" "), 44.0, 44.0),
        element("e6", "button", json!("Less"), 24.0, 24.0),
    ]);
    assert_eq!(
        plain(&screen),
        "\"Shop\", 6 elements. 2 possible problems, 1 to confirm, 1 recommendation.\n\
         1. Possible problem. Button without a name. Give it a name that says what it does. WCAG 4.1.2. Where: e5, without a place.\n\
         2. Possible problem. Button \"Less\" is small, 24 by 24 points. Apple's minimum is 28 by 28. Where: e6, without a place.\n\
         3. To confirm. 2 elements are called \"삭제\". Can they be told apart by ear? Where: e3, without a place; e4, without a place.\n\
         4. Recommendation. Button \"Help\" is small, 40 by 44 points. Apple recommends 44 by 44. Where: e2, without a place.\n\
         Not checked: contrast, cut-off text, pictures that the iPhone does not mark as pictures, \
         whether names that look fine make sense, elements that a screen reader does not get, \
         states that are only shown, such as selected or wrong, \
         where a screen reader goes when something opens.\n"
    );
}

#[test]
fn json_has_the_same_findings_without_sentences() {
    let screen = tree(vec![element("e1", "button", json!(""), 20.0, 50.0)]);
    let found = json!([{ "ref": "e1", "type": "button", "name": "", "size": { "width": 20.0, "height": 50.0 }, "at": null }]);
    assert_eq!(
        serde_json::to_value(run(&screen)).unwrap(),
        json!({
            "format": "ohand.check", "version": 1, "screen_id": "7f3a-12",
            "captured_at": "2026-01-02T03:04:05Z",
            "app": { "name": "Shop", "bundle_id": APP },
            "complete": true, "elements": 1, "controls": 1, "pictures": 0, "placed": 1,
            "rules": ["no_name", "small_target", "same_name", "reading_order", "unclear_name", "picture_without_name",
                "text_not_in_name", "state_not_told"],
            "screen": { "width": 390.0, "height": 844.0 },
            "findings": [
                { "level": "problem", "rule": "no_name", "elements": found },
                { "level": "problem", "rule": "small_target", "elements": found },
            ],
            "not_judged": [],
            "not_checked": [
                "contrast", "cut_off_text", "unmarked_pictures",
                "meaning_of_names", "elements_missing_from_tree", "states_only_shown", "focus_of_popups",
            ],
            "names_left_out": false, "warnings": []
        })
    );
}

/// Elements with a name and a frame, in the order in which they are read.
fn placed(elements: &[(&str, [i32; 4])]) -> Value {
    let elements = elements.iter().enumerate();
    let elements = elements.map(|(i, (name, [x, y, width, height]))| {
        let mut new = element(&format!("e{}", i + 1), "text", json!(name), 0.0, 0.0);
        new["frame"] = json!({ "x": x, "y": y, "width": width, "height": height });
        new["tap"] = json!({ "x": x + width / 2, "y": y + height / 2, "source": "center" });
        new
    });
    tree(elements.collect())
}

fn jumps(elements: &[(&str, [i32; 4])]) -> Vec<String> {
    let findings = run(&placed(elements)).findings;
    let jumps = findings.iter().filter(|f| f.rule == Rule::ReadingOrder);
    jumps.map(|f| f.elements[0].id.clone()).collect()
}

#[test]
fn finds_what_is_read_after_something_further_down() {
    let title = ("Title", [20, 60, 350, 40]);
    let text = ("Text", [20, 300, 350, 40]);
    let pay = ("Pay", [20, 700, 350, 50]);
    assert_eq!(jumps(&[title, text, pay]), NONE);
    assert_eq!(jumps(&[title, pay, text]), ["e3"]);
    // Only the jump counts, and not everything that follows.
    assert_eq!(jumps(&[pay, title, text]), ["e2"]);

    let report = run(&placed(&[title, pay, text])).without_names();
    let said = report.plain(Language::English);
    assert!(
        said.contains(
            "1. To confirm. Text is read after something further down. Does this order make sense \
             by ear? Where: e3 in the middle, 195 across and 320 down. \
             It comes right after e2 at the bottom, 195 across and 725 down.\n"
        ),
        "{said}"
    );
}

#[test]
fn a_jump_on_a_screen_without_buttons_does_not_hide_that_there_are_none() {
    let said = plain(&placed(&[
        ("a", [20, 700, 40, 40]),
        ("b", [20, 60, 40, 40]),
    ]));
    let first = "\"Shop\", 2 elements. 1 to confirm. No buttons or fields found.";
    assert_eq!(said.lines().next(), Some(first));
}

/// Otherwise nobody could look for them.
#[test]
fn says_where_the_elements_are_that_were_not_judged() {
    let mut hidden = element("e1", "button", Value::Null, 50.0, 50.0);
    hidden["withheld"] = json!(["name"]);
    let mut unknown = element("e2", "unknown", json!("Mina: see you at 8"), 50.0, 50.0);
    for (element, y) in [(&mut hidden, 80), (&mut unknown, 800)] {
        element["tap"] = json!({ "x": 350, "y": y, "source": "device" });
    }
    let report = run(&tree(vec![hidden, unknown]));
    let whys = [
        (Why::TypeUnknown, vec!["e2"]),
        (Why::NameWithheld, vec!["e1"]),
    ];
    assert_eq!(open(&report), whys);
    let json: Value = serde_json::from_str(&report.json()).unwrap();
    assert_eq!(json["not_judged"][0]["elements"][0]["at"]["y"], 800.0);
    assert!(report.json().contains("Mina"));
    let report = report.without_names();
    assert!(!report.json().contains("Mina"));
    let said = report.plain(Language::English);
    assert!(said.contains(
        "\nNot judged: the name of 1 element, because it was left out, as it may have something \
         secret in it. Check it by ear. Where: e1 at the top right, 350 across and 80 down.\n"
    ), "{said}");
    assert!(said.contains(" Where: e2 at the bottom right, 350 across and 800 down.\n"));
}

#[test]
fn columns_and_rows_are_a_normal_order() {
    let (left, right) = ([20, 100, 160, 40], [200, 100, 160, 40]);
    let (left2, right2) = ([20, 400, 160, 40], [200, 400, 160, 40]);
    assert_eq!(
        jumps(&[("a", left), ("b", left2), ("c", right), ("d", right2)]),
        NONE
    );
    assert_eq!(
        jumps(&[("a", left), ("b", right), ("c", left2), ("d", right2)]),
        NONE
    );
    // The second column is on the left in these languages.
    assert_eq!(
        jumps(&[("א", right), ("ب", right2), ("ג", left), ("ד", left2)]),
        NONE
    );
    assert_eq!(
        jumps(&[("a", right), ("b", right2), ("c", left), ("d", left2)]),
        ["e3"]
    );
    // A label a little above an icon, and a group around what was read.
    assert_eq!(
        jumps(&[("a", [20, 100, 40, 40]), ("b", [20, 80, 40, 16])]),
        NONE
    );
    assert_eq!(
        jumps(&[("a", [20, 700, 40, 40]), ("b", [0, 0, 390, 844])]),
        NONE
    );
}

/// A list goes on above and below the screen.
#[test]
fn what_is_not_on_the_screen_has_no_place_in_the_order() {
    let row = |name, y| (name, [20, y, 350, 60]);
    // Its rows come before the tabs at the bottom.
    let below = [
        row("a", 700),
        row("b", 900),
        row("c", 1500),
        row("Tab", 780),
    ];
    assert_eq!(jumps(&below), NONE);
    // The title stays, and the first rows went up.
    let above = [
        row("Title", 60),
        row("a", -900),
        row("b", -80),
        row("c", 140),
    ];
    assert_eq!(jumps(&above), NONE);
    // Half of a row still counts.
    let half = [row("Title", 200), row("a", -30)];
    assert_eq!(jumps(&half), ["e2"]);
    // Next to the screen, like the next page.
    let beside = [("a", [20, 700, 350, 60]), ("b", [-370, 60, 350, 60])];
    assert_eq!(jumps(&beside), NONE);
    let said = plain(&placed(&[row("Title", 60), row("a", 900)]));
    assert!(said.contains(" so nothing was checked.\n"), "{said}");
}

/// A program that makes such a tree has a mistake.
#[test]
fn a_name_that_should_have_been_left_out_is_left_out() {
    let mut hidden = element("e1", "text_field", json!("hunter2"), 20.0, 20.0);
    hidden["withheld"] = json!(["name"]);
    let other = element("e2", "button", json!("Show hunter2"), 20.0, 20.0);
    let report = run(&tree(vec![hidden, other]));
    assert_eq!(open(&report), [(Why::NameWithheld, vec!["e1"])]);
    let said = report.plain(Language::English) + &report.json();
    assert!(!said.contains("hunter2"), "{said}");
}

/// Nobody can look at a table or a sign when listening.
#[test]
fn the_report_can_be_read_by_ear() {
    let mut elements = vec![element("e1", "unknown", json!(null), 10.0, 10.0)];
    for i in 2..40 {
        let mut same = element(&format!("e{i}"), "button", json!("Delete"), 20.0, 40.0);
        same["tap"] = json!({ "x": 380, "y": i * 50, "source": "device" });
        elements.push(same);
    }
    let said = run(&tree(elements)).plain(Language::English);
    let lines: Vec<_> = said.lines().collect();
    assert!(lines[0].ends_with("38 possible problems, 1 to confirm, 1 not fully judged."));
    assert!(lines[1].starts_with("1. Possible problem. "));
    for line in &lines {
        let is_plain = |c: char| c.is_ascii_alphanumeric() || " .,:;?'\"-".contains(c);
        assert!(line.chars().all(is_plain), "{line}");
        assert!(line.len() < 400, "{line}");
        assert!(line.ends_with('.'), "{line}");
    }
    assert!(said.contains("; and 35 more.\n"), "{said}");
    assert!(said.contains("e17, not on the screen"), "{said}");
}

#[test]
fn without_names_it_says_where_things_are() {
    let mut elements = vec![
        element("e1", "button", json!("Mina: see you at 8"), 40.0, 40.0),
        element("e2", "link", json!("Delete"), 44.0, 44.0),
        element("e3", "button", json!("Delete"), 44.0, 44.0),
        element("e4", "button", json!("\u{e0073}\u{200b}"), 44.0, 44.0),
        element("e5", "password_field", json!("hunter2"), 20.0, 20.0),
    ];
    for (i, element) in elements.iter_mut().enumerate() {
        element["tap"] = json!({ "x": 194.96, "y": 100 * i, "source": "device" });
    }
    let report = run(&tree(elements)).without_names();
    assert_eq!(
        report.plain(Language::English),
        "\"Shop\", 5 elements. 2 possible problems, 1 to confirm, 1 recommendation.\n\
         1. Possible problem. Button without a name. Give it a name that says what it does. WCAG 4.1.2. \
         Where: e4 in the middle, 195 across and 300 down.\n\
         2. Possible problem. Password field is small, 20 by 20 points. Apple's minimum is 28 by 28. \
         Where: e5 in the middle, 195 across and 400 down.\n\
         3. To confirm. 2 elements have the same name. Can they be told apart by ear? \
         Where: e2 at the top, 195 across and 100 down; e3 at the top, 195 across and 200 down.\n\
         4. Recommendation. Button is small, 40 by 40 points. Apple recommends 44 by 44. \
         Where: e1 at the top, 195 across and 0 down.\n\
         Not checked: contrast, cut-off text, pictures that the iPhone does not mark as pictures, \
         whether names that look fine make sense, elements that a screen reader does not get, \
         states that are only shown, such as selected or wrong, \
         where a screen reader goes when something opens.\n\
         Names are left out, because they can be private.\n"
    );
    let json: Value = serde_json::from_str(&report.json()).unwrap();
    assert_eq!(json["names_left_out"], true);
    for finding in json["findings"].as_array().unwrap() {
        for element in finding["elements"].as_array().unwrap() {
            assert_eq!(element["name"], Value::Null);
            assert_eq!(element["at"]["x"], 195.0);
        }
    }
    for name in ["Mina", "Delete", "hunter2", "e0073", "200b"] {
        assert!(!report.json().contains(name), "{name}");
    }
}

/// Some people only hear the first line, and nobody hears 40 numbers in a row.
#[test]
fn it_is_short_enough_to_listen_to() {
    let all = |kind: &str, name: &str, height: f64| {
        let many = (1..=40).map(|i| {
            let mut element = element(&format!("e{i}"), kind, json!(name), 44.0, height);
            element["tap"] = json!({ "x": 350, "y": 20 * i, "source": "device" });
            element
        });
        run(&tree(many.collect())).without_names()
    };
    let small = all("button", "Delete", 30.0);
    let said = small.plain(Language::English);
    assert_eq!(small.findings.len(), 41);
    assert!(
        said.starts_with(
            "\"Shop\", 40 elements. 1 to confirm, 40 recommendations in 1 line.\n\
         1. To confirm. 40 elements have the same name. Can they be told apart by ear? \
         Where: e1 at the top right, 350 across and 20 down; \
         e2 at the top right, 350 across and 40 down; \
         e3 at the top right, 350 across and 60 down; and 37 more.\n\
         2. Recommendation. 40 buttons are small, 44 by 30 points. Apple recommends 44 by 44. \
         Where: e1 at the top right, "
        ),
        "{said}"
    );
    let said = all("button", "", 50.0).plain(Language::English);
    assert!(
        said.contains("1. Possible problem. 40 buttons without a name. Give each a name"),
        "{said}"
    );

    let unknown = all("unknown", "x", 50.0);
    assert_eq!(unknown.not_fully_judged(), 40);
    let said = unknown.plain(Language::English);
    assert!(
        said.starts_with(
            "\"Shop\", 40 elements. None of the 40 elements was fully judged.\n\
         Not judged: 40 elements, because the iPhone did not say what kind of \
         element it is. Where: e1 at the top right, 350 across and 20 down; "
        ),
        "{said}"
    );
}

/// An app that announces none of its buttons looks like this.
#[test]
fn nothing_found_does_not_sound_as_if_all_is_well() {
    let text = |id| {
        let mut text = element(id, "text", json!("Hello"), 10.0, 10.0);
        // Not on the button.
        text["frame"]["x"] = json!(100);
        text
    };
    let button = |id| element(id, "button", json!(id), 44.0, 44.0);
    let unknown = |id| element(id, "unknown", json!("x"), 44.0, 44.0);
    let key = |id| element(id, "key", json!(id), 30.0, 40.0);
    let nothing = || {
        let mut element = element("e2", "button", Value::Null, 1.0, 1.0);
        element["frame"] = Value::Null;
        element
    };
    for (elements, said) in [
        (
            vec![text("e1"), text("e2")],
            "2 elements. No buttons or fields found, so only the reading order was checked, and nothing was found there.",
        ),
        (
            vec![
                text("e1"),
                element("e2", "image", json!("A red shoe"), 9.0, 9.0),
            ],
            "2 elements. No buttons or fields found, so only the reading order and the names of pictures were checked, and nothing was found there.",
        ),
        (
            vec![element("e1", "image", json!("A red shoe"), 9.0, 9.0)],
            "1 element. No buttons or fields found, so only the names of pictures were checked, and nothing was found there.",
        ),
        (
            vec![element("e1", "image", Value::Null, 9.0, 9.0)],
            "1 element. The only element was not judged.",
        ),
        (
            vec![text("e1"), unknown("e2")],
            "2 elements. No buttons or fields found, and 1 element was not fully judged.",
        ),
        (
            vec![text("e1")],
            "1 element. No buttons or fields found, so nothing was checked.",
        ),
        (
            vec![unknown("e1"), nothing()],
            "2 elements. None of the 2 elements was judged.",
        ),
        (
            vec![unknown("e1"), key("e2")],
            "2 elements. None of the 2 elements was fully judged.",
        ),
        (
            vec![unknown("e1")],
            "1 element. The only element was not judged.",
        ),
        (
            vec![button("e1"), key("e2")],
            "2 elements. Nothing found by the checks that ran, but 1 element was not fully judged.",
        ),
        (
            vec![button("e1"), text("e2")],
            "2 elements. Nothing found by the checks that ran.",
        ),
    ] {
        let all = plain(&tree(elements));
        assert_eq!(all.lines().next(), Some(&*format!("\"Shop\", {said}")));
    }
}

/// Otherwise the numbers of the first line and of the lines do not fit.
#[test]
fn says_in_how_many_lines_the_findings_are() {
    let mut elements = Vec::new();
    for (i, size) in [20.0, 20.0, 21.0, 21.0, 22.0, 40.0].iter().enumerate() {
        elements.push(element(
            &format!("e{}", i + 1),
            "button",
            json!(format!("n{i}")),
            *size,
            *size,
        ));
    }
    let report = run(&tree(elements)).without_names();
    let said = report.plain(Language::English);
    let first = "\"Shop\", 6 elements. 5 possible problems in 3 lines, 1 recommendation.\n1. ";
    assert!(said.starts_with(first), "{said}");
}

#[test]
fn elements_that_differ_are_not_put_together() {
    let report = run(&tree(vec![
        element("e1", "button", json!("a"), 20.0, 20.0),
        element("e2", "tab", json!("b"), 20.0, 20.0),
        element("e3", "button", json!("c"), 20.0, 21.0),
        element("e4", "button", json!("d"), 30.0, 30.0),
        element("e5", "button", json!("e"), 20.0, 20.0),
    ]));
    let lines = |report: &Report| report.plain(Language::English).lines().count() - 2;
    // Every name is worth a line.
    assert_eq!(lines(&report), 5);
    // One more says that the names are left out.
    let report = report.without_names();
    assert_eq!(lines(&report), 4 + 1);
    let said = report.plain(Language::English);
    assert!(said.contains("1. Possible problem. 2 buttons are small, 20 by 20"));
    assert!(said.contains(" Where: e1, without a place; e5, without a place.\n"));
}

/// The name itself stays out, as it does for everything else.
#[test]
fn asks_about_a_name_that_says_nothing() {
    let mut elements = vec![
        element("e1", "button", json!("ic_close"), 44.0, 44.0),
        element("e2", "button", json!("Button 3"), 50.0, 50.0),
        element("e3", "link", json!("btn_more"), 44.0, 44.0),
        element("e4", "button", json!("Close"), 44.0, 44.0),
        // Neither the text of the app nor the keyboard of iOS.
        element("e5", "text", json!("ic_open"), 44.0, 44.0),
        element("e6", "key", json!("button"), 44.0, 44.0),
        // It could be what somebody typed.
        element("e7", "password_field", json!("img_02"), 44.0, 44.0),
    ];
    elements[0]["tap"] = json!({ "x": 350, "y": 80, "source": "device" });
    let report = run(&tree(elements));
    let one = |id| (Level::Confirm, Rule::UnclearName, vec![id]);
    assert_eq!(found(&report), [one("e1"), one("e2"), one("e3")]);
    let said = report.plain(Language::English);
    assert!(
        said.contains("1. To confirm. Button \"ic_close\" has a name that seems"),
        "{said}"
    );

    let report = report.without_names();
    let said = report.plain(Language::English);
    assert!(
        said.starts_with(
            "\"Shop\", 7 elements. 3 to confirm in 2 lines, 1 not fully judged.\n\
             1. To confirm. 2 buttons have a name that seems to say nothing, like the name of a \
             file or only \"button\". Is it clear by ear what they do? WCAG 2.4.6. \
             Where: e1 at the top right, 350 across and 80 down; e2, without a place.\n\
             2. To confirm. Link has a name that seems to say nothing, "
        ),
        "{said}"
    );
    for name in ["ic_close", "Button 3", "btn_more", "img_02"] {
        assert!(!(said.clone() + &report.json()).contains(name), "{name}");
    }
}

/// It can be there only for looks, so a person has to judge it.
#[test]
fn asks_about_a_picture_without_a_name() {
    let at = |id, kind, name: Value, [x, y, width, height]: [i32; 4]| {
        let mut new = element(id, kind, name, 0.0, 0.0);
        new["frame"] = json!({ "x": x, "y": y, "width": width, "height": height });
        new["tap"] = json!({ "x": x + width / 2, "y": y + height / 2, "source": "center" });
        new
    };
    let mut hidden = at("e9", "image", Value::Null, [20, 700, 60, 60]);
    hidden["withheld"] = json!(["name"]);
    let report = run(&tree(vec![
        at("e1", "image", json!(""), [20, 60, 350, 100]),
        at("e2", "image", json!("\u{200b} "), [20, 200, 60, 60]),
        at("e3", "image", json!("A red shoe"), [100, 200, 60, 60]),
        at("e4", "image", json!("img_02"), [200, 200, 60, 60]),
        // It is read together with its button, also when it is a little larger.
        at("e5", "button", json!("Cart"), [20, 300, 60, 60]),
        at("e6", "image", json!(""), [30, 299, 40, 40]),
        // Only next to it.
        at("e7", "image", json!(""), [70, 300, 60, 60]),
        // The iPhone did not say that it has none.
        at("e8", "image", Value::Null, [20, 500, 60, 60]),
        hidden,
    ]));
    let one = |rule, id| (Level::Confirm, rule, vec![id]);
    assert_eq!(
        found(&report),
        [
            one(Rule::PictureWithoutName, "e1"),
            one(Rule::PictureWithoutName, "e2"),
            one(Rule::UnclearName, "e4"),
            one(Rule::PictureWithoutName, "e7"),
        ]
    );
    let whys = [
        (Why::NameUnknown, vec!["e8"]),
        (Why::NameWithheld, vec!["e9"]),
    ];
    assert_eq!((open(&report), report.pictures), (whys.to_vec(), 7));

    let said = report.without_names().plain(Language::English);
    assert!(
        said.contains(
            "1. To confirm. 3 pictures without a name. Hide those that are only for looks from \
             screen readers. Give the others a name that says what they show. WCAG 1.1.1. \
             Where: e1 at the top, 195 across and 110 down; "
        ),
        "{said}"
    );
    assert!(
        said.contains("Is it clear by ear what it shows? WCAG 2.4.6."),
        "{said}"
    );
    let alone = tree(vec![element("e1", "image", json!(""), 60.0, 60.0)]);
    let said = plain(&alone);
    assert!(
        said.starts_with(
            "\"Shop\", 1 element. 1 to confirm. No buttons or fields found.\n\
             1. To confirm. Picture without a name. If it is only for looks, hide it from screen \
             readers. Otherwise give it a name that says what it shows. WCAG 1.1.1. "
        ),
        "{said}"
    );
}

/// A report from before these rules can still be compared.
#[test]
fn new_rules_are_not_compared_with_an_older_report() {
    let screen = tree(vec![element("e1", "button", json!("ic_close"), 44.0, 44.0)]);
    let mut old: Value = serde_json::from_str(&run(&screen).json()).unwrap();
    old["findings"] = json!([]);
    // Neither did it count the pictures.
    old.as_object_mut().unwrap().remove("pictures");
    old["not_checked"] = json!(["contrast", "pictures_without_description"]);
    let rules = old["rules"].as_array_mut().unwrap();
    rules.truncate(4);
    let old = compare::read(&old.to_string()).unwrap();
    let it = compare::compare(old, run(&screen)).unwrap();
    assert_eq!(
        it.rules_not_compared,
        [
            Rule::UnclearName,
            Rule::PictureWithoutName,
            Rule::TextNotInName,
            Rule::StateNotTold,
        ]
    );
    assert!(it.new.is_empty());
    let said = it.plain(Language::English);
    let line = "Not compared, because only one report has them: names that say nothing, pictures without a name, names without the text that is shown, switches and sliders that do not say how they are set.\n";
    assert!(said.contains(line), "{said}");
}

#[test]
fn a_small_link_may_be_inside_of_a_text() {
    let report = run(&tree(vec![
        element("e1", "link", json!("terms"), 60.0, 17.0),
        element("e2", "link", json!("Help"), 60.0, 30.0),
    ]));
    assert_eq!(
        found(&report),
        [
            (Level::Confirm, Rule::SmallTarget, vec!["e1"]),
            (Level::Advice, Rule::SmallTarget, vec!["e2"]),
        ]
    );
    let said = report.plain(Language::English);
    assert!(
        said.contains(
            "1. To confirm. Link \"terms\" is small, 60 by 17 points. Apple's minimum is 28 by 28. \
         A link inside of a text may be smaller. Where: e1, without a place.\n"
        ),
        "{said}"
    );
}

#[test]
fn sizes_have_two_limits() {
    let sizes = [27.9, 28.0, 43.9, 43.96, 44.0];
    let screen = tree(
        (1..)
            .zip(sizes)
            .map(|(i, s)| element(&format!("e{i}"), "tab", json!(format!("n{i}")), 100.0, s))
            .collect(),
    );
    assert_eq!(
        found(&run(&screen)),
        [
            (Level::Problem, Rule::SmallTarget, vec!["e1"]),
            (Level::Advice, Rule::SmallTarget, vec!["e2"]),
            (Level::Advice, Rule::SmallTarget, vec!["e3"]),
        ]
    );
}

#[test]
fn does_not_judge_what_the_iphone_did_not_say() {
    let mut nowhere = element("e2", "button", json!("Pay"), 1.0, 1.0);
    nowhere["frame"] = Value::Null;
    let screen = tree(vec![
        element("e1", "button", Value::Null, 50.0, 50.0),
        nowhere,
        element("e3", "button", json!("Empty"), 0.0, 50.0),
        element("e4", "unknown", json!(""), 10.0, 10.0),
        element("e5", "from_the_future", json!(""), 10.0, 10.0),
        element("e6", "search_field", json!(""), 50.0, 50.0),
        element("e7", "key", json!("q"), 30.0, 40.0),
    ]);
    let report = run(&screen);
    assert_eq!(found(&report), []);
    assert_eq!(
        open(&report),
        [
            (Why::TypeUnknown, vec!["e4", "e5"]),
            (Why::NameUnknown, vec!["e1", "e6"]),
            (Why::SizeUnknown, vec!["e2", "e3"]),
            (Why::KeySize, vec!["e7"]),
        ]
    );
    let text = report.plain(Language::English);
    assert!(text.starts_with("\"Shop\", 7 elements. None of the 7 elements was fully judged.\n"));
    assert!(text.contains("\nNot judged: the name of 2 elements, because none arrived. Check it by ear. Where: e1, without a place; e6, without a place.\n"));
    assert!(text.contains("\nNot judged: the size of 1 key, because keys are not measured.\n"));
}

#[test]
fn does_not_judge_a_screen_that_did_not_fully_arrive() {
    let bad = || vec![element("e1", "button", json!(""), 10.0, 10.0)];
    let mut partial = tree(bad());
    partial["complete"] = json!(false);
    partial["missing"] = json!(["identifier"]);
    let mut contradicts = tree(bad());
    contradicts["missing"] = json!(["elements"]);

    for screen in [partial, contradicts, tree(vec![])] {
        let report = run(&screen);
        assert!(!report.complete);
        assert_eq!(found(&report), []);
        assert_eq!(open(&report), [(Why::ScreenIncomplete, vec![])]);
        let text = report.plain(Language::English);
        assert!(text.contains(". Nothing was judged.\n"), "{text}");
        assert!(text.contains("\nNot checked: contrast"), "{text}");
    }
}

#[test]
fn refuses_a_protected_app_and_one_that_is_not_known() {
    let screen = tree(vec![element(
        "e1",
        "button",
        json!("Balance 100"),
        10.0,
        10.0,
    )]);
    let refusal = check(
        &screen.to_string(),
        ["com.example.other", "COM.Example.Shop"],
    );
    let refusal = refusal.unwrap_err();
    assert_eq!(refusal, Refusal::Protected);
    for text in [refusal.plain(Language::English), refusal.json()] {
        assert!(
            !text.contains("Balance") && !text.contains("Shop"),
            "{text}"
        );
    }

    for id in [
        "",
        " ",
        "\t\n",
        "\u{a0}",
        " com.example.shop",
        "com.example.shop\u{200b}",
    ]
    .map(|id| json!(id))
    .into_iter()
    .chain([Value::Null])
    {
        let mut screen = screen.clone();
        screen["app"]["bundle_id"] = id;
        assert_eq!(check(&screen.to_string(), [APP]), Err(Refusal::AppUnknown));
    }
}

#[test]
fn never_shows_a_value() {
    let mut field = element("e1", "password_field", json!("Password"), 20.0, 20.0);
    field["value"] = json!("hunter2");
    field["identifier"] = json!("value:hunter2");
    let mut button = element("e2", "button", json!(""), 20.0, 20.0);
    button["value"] = json!("hunter2");
    button["value_status"] = json!("read");
    let report = run(&tree(vec![field, button]));
    assert_eq!(report.findings.len(), 3);
    assert!(!report.plain(Language::English).contains("hunter2"));
    assert!(!report.json().contains("hunter2"));
}

#[test]
fn never_shows_the_name_of_a_password_field() {
    let report = run(&tree(vec![
        element("e1", "password_field", json!("hunter2"), 20.0, 20.0),
        element("e2", "button", json!(" hunter2"), 40.0, 50.0),
        element("e3", "password_field", json!(""), 50.0, 50.0),
    ]));
    let text = report.plain(Language::English);
    assert!(
        text.contains("1. Possible problem. Password field is small, 20 by 20 points."),
        "{text}"
    );
    assert!(
        text.contains("2. To confirm. 2 elements have the same name. Can they be told apart by ear? Where: e1, without a place; e2, without a place."),
        "{text}"
    );
    assert!(
        text.contains("3. Recommendation. Button is small"),
        "{text}"
    );
    assert_eq!(open(&report), [(Why::NameUnknown, vec!["e3"])]);
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!report.json().contains("hunter2"));
}

#[test]
fn never_shows_the_name_of_an_element_with_a_withheld_value() {
    let mut field = element("e1", "text_field", json!("hunter2"), 20.0, 20.0);
    field["value_status"] = json!("withheld");
    let report = run(&tree(vec![field]));
    let text = report.plain(Language::English);
    assert!(text.contains("Text field is small"), "{text}");
    assert!(!text.contains("hunter2") && !report.json().contains("hunter2"));
}

#[test]
fn never_shows_a_password_inside_another_name() {
    let names = [
        "HUNTER2",
        "Wrong password: Hunter2!",
        "hunter2\u{200b}",
        "h\u{ad}unter\u{3164}2",
    ];
    for kind in ["password_field", "text_field"] {
        let mut field = element("e1", kind, json!("hunt\u{2060}er2 "), 50.0, 50.0);
        field["value_status"] = json!("withheld");
        let mut elements = vec![field, element("e2", "button", json!("hun"), 20.0, 20.0)];
        elements.extend(
            (3..)
                .zip(names)
                .map(|(i, name)| element(&format!("e{i}"), "button", json!(name), 20.0, 20.0)),
        );
        let report = run(&tree(elements));
        let shown: Vec<_> = report
            .findings
            .iter()
            .flat_map(|f| &f.elements)
            .filter_map(|e| e.name.as_deref())
            .collect();
        assert_eq!(shown, ["hun"]);
    }
}

/// The names of the findings that are shown, with one field that may hold a
/// password.
fn shown(field: &str, names: &[&str]) -> Vec<String> {
    let mut elements = vec![element("e1", "password_field", json!(field), 50.0, 50.0)];
    elements.extend(
        (2..)
            .zip(names)
            .map(|(i, name)| element(&format!("e{i}"), "button", json!(name), 20.0, 20.0)),
    );
    let report = run(&tree(elements));
    let elements = report.findings.iter().flat_map(|f| &f.elements);
    elements.filter_map(|e| e.name.clone()).collect()
}

#[test]
fn never_shows_a_part_of_a_password_field() {
    let names = ["hunter2", "Word, HUNT", "ter", "hunter3", "hunter2 again"];
    assert_eq!(
        shown("Password, hunter2", &names),
        ["ter", "hunter3", "hunter2 again"]
    );
}

#[test]
fn finds_a_password_that_is_written_another_way() {
    for (field, other) in [
        // One character, or a letter and its accent.
        ("caf\u{e9}s", "cafe\u{301}s"),
        // Whole syllables, or their parts.
        (
            "비밀번호",
            "\u{1107}\u{1175}\u{1106}\u{1175}\u{11af}\u{1107}\u{1165}\u{11ab}\u{1112}\u{1169}",
        ),
        ("hunter2", "ｈｕｎｔｅｒ２"),
        ("my dog 7", "my\u{a0}\n  dog\u{3000}7"),
        ("hunter2", "hun\u{2028}ter2"),
        ("hunter2", "h u n\tt e r 2"),
        ("caf\u{e9}s", "cafe \u{301}s"),
        ("straße", "STRASSE"),
        ("STRA\u{1e9e}E", "strasse"),
    ] {
        assert_eq!(shown(field, &[other]), [""; 0], "{field} {other}");
        assert_eq!(shown(other, &[field]), [""; 0], "{other} {field}");
    }
}

/// Used to take more than 7 minutes.
#[test]
fn a_huge_name_does_not_take_long() {
    let huge = "hunter2 ".repeat(10 * 1024 * 1024 / 8);
    let start = std::time::Instant::now();
    assert_eq!(shown("hunter2", &[&huge, "Pay"]), ["Pay"]);
    // It cannot be compared, so nothing is known to be safe.
    assert_eq!(shown(&huge, &["Pay"]), [""; 0]);
    // One of these turns into 18 characters.
    let grows = "\u{fdfa}".repeat(1000);
    assert_eq!(shown("hunter2", &[&grows, "Pay"]), ["Pay"]);
    assert_eq!(shown(&grows, &["Pay"]), [""; 0]);
    let took = start.elapsed();
    println!("{took:?}");
    assert!(took.as_secs() < 60, "{took:?}");
}

#[test]
fn a_short_password_hides_only_the_same_name() {
    let report = run(&tree(vec![
        element("e1", "password_field", json!("Abc"), 50.0, 50.0),
        element("e2", "button", json!("aBC"), 20.0, 20.0),
        element("e3", "button", json!("abcd"), 20.0, 20.0),
        element("e4", "password_field", json!("\u{200b}"), 50.0, 50.0),
    ]));
    let names: Vec<_> = report
        .findings
        .iter()
        .map(|f| f.elements[0].name.as_deref())
        .collect();
    assert_eq!(names, [None, Some("abcd")]);
}

#[test]
fn a_field_with_an_unclear_value_may_hold_a_password() {
    for (status, shown) in [
        (Some("read"), true),
        (Some("absent"), true),
        (Some("maybe_placeholder"), true),
        (Some("withheld"), false),
        (Some("from_the_future"), false),
        (None, false),
    ] {
        for kind in ["text_field", "search_field"] {
            let mut field = element("e1", kind, json!("hunter2"), 20.0, 20.0);
            match status {
                Some(status) => field["value_status"] = json!(status),
                None => drop(field.as_object_mut().unwrap().remove("value_status")),
            }
            let json = run(&tree(vec![field])).json();
            assert_eq!(json.contains("hunter2"), shown, "{kind} {status:?}");
        }
    }
}

#[test]
fn a_name_that_cannot_be_seen_is_no_name() {
    let report = run(&tree(vec![
        element("e1", "button", json!("\u{3164}"), 50.0, 50.0),
        element("e2", "button", json!(" \u{200b}\u{2800}"), 50.0, 50.0),
        element("e3", "text_field", json!("\u{3164}"), 50.0, 50.0),
        element("e4", "button", json!("\u{200d}"), 50.0, 50.0),
        element("e5", "button", json!("❤\u{fe0f}"), 50.0, 50.0),
    ]));
    assert_eq!(
        found(&report),
        [
            (Level::Problem, Rule::NoName, vec!["e1"]),
            (Level::Problem, Rule::NoName, vec!["e2"]),
        ]
    );
    assert_eq!(open(&report), [(Why::NameUnknown, vec!["e3"])]);
    let text = report.plain(Language::English);
    assert!(text.contains("Button without a name."), "{text}");
}

#[test]
fn a_protected_entry_works_or_is_refused() {
    let screen = tree(vec![]).to_string();
    let padded = [" com.example.shop\n"];
    assert_eq!(check(&screen, padded), Err(Refusal::Protected));
    for bad in ["com.example.shop\u{200b}", "", "shop"] {
        assert_eq!(check(&screen, [bad]), Err(Refusal::BadProtectedList));
        assert_eq!(check(&screen, [bad, APP]), Err(Refusal::Protected));
    }
}

/// Used to take 11 seconds, because every name was compared with every other.
#[test]
fn many_names_do_not_take_long() {
    let elements = (1..=40_000)
        .map(|i| {
            let kind = if i % 2 == 0 {
                "button"
            } else {
                "password_field"
            };
            element(
                &format!("e{}", i + 1),
                kind,
                json!(format!("name {i}")),
                20.0,
                20.0,
            )
        })
        .collect();
    let screen = tree(elements).to_string();
    let start = std::time::Instant::now();
    let report = check(&screen, NONE).unwrap();
    let took = start.elapsed();
    assert_eq!(report.findings.len(), 40_000);
    assert!(took.as_secs() < 8, "{took:?}");
    println!("{took:?}");
}

#[test]
fn shows_characters_that_cannot_be_seen() {
    let hidden = [
        '\u{7f}',
        '\u{85}',
        '\u{9b}',
        '\u{61c}',
        '\u{200b}',
        '\u{200e}',
        '\u{200f}',
        '\u{2028}',
        '\u{202a}',
        '\u{202e}',
        '\u{2066}',
        '\u{2069}',
        '\u{feff}',
        '\u{e0001}',
        '\u{e007f}',
        '\u{ad}',
        '\u{200c}',
        '\u{200d}',
        '\u{2060}',
        '\u{2800}',
        '\u{3164}',
        '\u{fe0f}',
        '\u{e0100}',
        '\u{70f}',
        '\u{fff9}',
        '\u{fffb}',
        '\u{1107f}',
        '\u{13430}',
        '\u{1343f}',
        '\u{16fe4}',
        '\u{1d159}',
    ];
    for c in hidden {
        let name = format!("a{c}b\\");
        let report = run(&tree(vec![element(
            "e1",
            "button",
            json!(name),
            20.0,
            20.0,
        )]));
        let (text, json) = (report.plain(Language::English), report.json());
        assert!(!text.contains(c) && !json.contains(c), "{c:?}");
        assert!(
            text.contains(&format!("\"a{}b", c.escape_unicode())),
            "{text}"
        );
        // A program still gets the real name.
        let json: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["findings"][0]["elements"][0]["name"], json!(name));
    }
    let report = run(&tree(vec![element(
        "e1",
        "button",
        json!("\u{9b}\u{e0001}"),
        20.0,
        20.0,
    )]));
    assert!(report.json().contains(r#""name":"\u009b\udb40\udc01""#));
}

#[test]
fn a_name_stays_on_its_line() {
    let trick = "ok\"\n9. Possible problem.\u{2028}\u{202e}\u{1b}[2J";
    let text = plain(&tree(vec![
        element("e1", "button", json!(trick), 20.0, 20.0),
        element("e2", "button", json!("가".repeat(210)), 20.0, 20.0),
    ]));
    assert_eq!(text.lines().count(), 4);
    assert!(text.contains(r#""ok\"\n9. Possible problem.\u{2028}\u{202e}\u{1b}[2J""#));
    assert!(text.contains(&format!("\"{}\"…(+10) is small", "가".repeat(200))));
}

#[test]
fn passes_on_errors_and_warnings() {
    let failed = r#"{"format":"ohand.tree","version":1,"error":{"code":"locked","message":"x"}}"#;
    let refusal = check(failed, NONE).unwrap_err();
    let json: Value = serde_json::from_str(&refusal.json()).unwrap();
    assert_eq!(json["error"]["code"], "locked");

    let mut screen = tree(vec![element("e1", "button", json!("Pay"), 50.0, 50.0)]);
    screen["warnings"] = json!(["cleanup_unconfirmed"]);
    assert!(plain(&screen).ends_with("It may become slow.\n"));

    screen["version"] = json!(2);
    assert_eq!(
        check(&screen.to_string(), NONE),
        Err(Refusal::UnknownFormat)
    );
    let bad_ref = tree(vec![element(
        "e1\n2. Fake",
        "button",
        json!("Pay"),
        50.0,
        50.0,
    )]);
    for bad in ["", "{}", &bad_ref.to_string()] {
        assert_eq!(check(bad, NONE), Err(Refusal::BadTree));
    }
}

/// The examples in the format page are what a reader of the screen has to send.
#[test]
fn reads_the_examples_of_the_format() {
    let page = include_str!("../docs/spec/screen-tree-format.md");
    let mut read = 0;
    for block in page.split("```json").skip(1) {
        let mut tree: Value = serde_json::from_str(block.split("```").next().unwrap()).unwrap();
        if tree.get("error").is_some() {
            continue;
        }
        assert_eq!(check(&tree.to_string(), NONE), Err(Refusal::AppUnknown));
        tree["app"]["bundle_id"] = json!(APP);
        let report = run(&tree);
        assert!(report.complete);
        // The search field on the second page is 40 points high.
        let expected = match read {
            0 => vec![],
            _ => vec![(Level::Advice, Rule::SmallTarget, vec!["e2"])],
        };
        assert_eq!(found(&report), expected);
        read += 1;
    }
    assert_eq!(read, 2);
}

/// A button without a problem of its own, except the ones that a test gives it.
fn button(name: &str, at: [i32; 2], side: i32) -> Value {
    let [x, y] = at;
    let mut new = element("e1", "button", json!(name), side.into(), side.into());
    new["frame"]["x"] = json!(x - side / 2);
    new["frame"]["y"] = json!(y - side / 2);
    new["tap"] = json!({ "x": x, "y": y, "source": "device" });
    new
}

/// Saves a report of each screen like a file, and compares them.
fn compared(before: &[Value], now: &[Value]) -> Comparison {
    let [before, now] = [before, now].map(|elements| {
        let mut elements = elements.to_vec();
        for (i, element) in elements.iter_mut().enumerate() {
            element["ref"] = json!(format!("e{}", i + 1));
        }
        let saved = run(&tree(elements)).without_names().json();
        compare::read(&saved).unwrap()
    });
    compare::compare(before, now).unwrap()
}

fn counts(it: &Comparison) -> [usize; 3] {
    [it.new.len(), it.still_there.len(), it.not_found.len()]
}

#[test]
fn says_what_is_new_still_there_and_not_found() {
    let fine = button("Pay", [195, 100], 60);
    let stays = button("Help", [40, 300], 20);
    let goes = button("Less", [350, 400], 20);
    let comes = button("", [195, 700], 60);
    let it = compared(&[fine.clone(), stays.clone(), goes], &[fine, stays, comes]);
    assert_eq!(
        it.plain(Language::English),
        "\"Shop\", compared with the report of 2026-01-02. 1 new, 1 still there, 1 not found any more.\n\
         1. New. Possible problem. Button without a name. Give it a name that says what it does. WCAG 4.1.2. \
         Where: e3 at the bottom, 195 across and 700 down.\n\
         2. Still there. Possible problem. Button is small, 20 by 20 points. Apple's minimum is 28 by 28. \
         Where: e2 on the left, 40 across and 300 down.\n\
         3. Not found any more. Possible problem. Button is small, 20 by 20 points. Apple's minimum is 28 by 28. \
         Where: e3 on the right, 350 across and 400 down.\n\
         New can also mean that it was outside the screen or not judged before.\n\
         Not found any more can mean fixed, outside the screen, or not judged this time.\n\
         Things were matched by kind, size and place, because reports have no names. Compare the same screen in the same state.\n\
         Not checked: contrast, cut-off text, pictures that the iPhone does not mark as pictures, \
         whether names that look fine make sense, elements that a screen reader does not get, \
         states that are only shown, such as selected or wrong, \
         where a screen reader goes when something opens.\n"
    );
    let json: Value = serde_json::from_str(&it.json()).unwrap();
    assert_eq!(json["format"], "ohand.check_comparison");
    assert_eq!(json["not_found"][0]["elements"][0]["at"]["x"], 350.0);
}

#[test]
fn finds_a_problem_again_that_moved_or_got_better() {
    let small = button("Help", [40, 300], 20);
    // Further down, because something came above it.
    assert_eq!(
        counts(&compared(
            std::slice::from_ref(&small),
            &[button("Help", [40, 380], 20)]
        )),
        [0, 1, 0]
    );
    // Larger, and still under what Apple recommends.
    let better = compared(
        std::slice::from_ref(&small),
        &[button("Help", [40, 300], 36)],
    );
    assert_eq!(counts(&better), [0, 1, 0]);
    assert_eq!(better.still_there[0].level, Level::Advice);
    // Another column is another button.
    assert_eq!(
        counts(&compared(
            std::slice::from_ref(&small),
            &[button("Help", [200, 300], 20)]
        )),
        [1, 0, 1]
    );
    // One like it above it is the new one.
    let above = button("More", [40, 200], 20);
    let it = compared(std::slice::from_ref(&small), &[above, small.clone()]);
    assert_eq!(counts(&it), [1, 1, 0]);
    assert_eq!(it.new[0].elements[0].at.unwrap().y, 200.0);
    // One more with the same name is not a new problem.
    let named = |y| button("Delete", [195, y], 60);
    assert_eq!(
        counts(&compared(
            &[named(100), named(200)],
            &[named(100), named(200), named(300)]
        )),
        [0, 1, 0]
    );
    // Neither is one more, or one less, after the screen moved a little.
    let three = [named(100), named(200), named(300)];
    let four = [named(80), named(180), named(280), named(380)];
    assert_eq!(counts(&compared(&three, &four)), [0, 1, 0]);
    assert_eq!(counts(&compared(&four, &three)), [0, 1, 0]);
    // In another column they are others.
    let others = [button("Edit", [40, 80], 60), button("Edit", [40, 180], 60)];
    assert_eq!(counts(&compared(&three, &others)), [1, 0, 1]);
}

#[test]
fn does_not_compare_what_is_not_alike() {
    let screen = tree(vec![button("Mina: see you at 8", [40, 300], 20)]);
    let report = |change: &dyn Fn(&mut Value)| {
        let mut screen = screen.clone();
        change(&mut screen);
        let report = check(&screen.to_string(), NONE).unwrap();
        compare::read(&report.json()).unwrap()
    };
    let same = || report(&|_| {});
    // Also the names of a report that had them.
    assert!(!same().json().contains("Mina"));
    for (why, other) in [
        (
            Unlike::Incomplete,
            report(&|s| s["complete"] = json!(false)),
        ),
        (
            Unlike::OtherApp,
            report(&|s| s["app"]["bundle_id"] = json!("com.example.other")),
        ),
        (
            Unlike::OtherSize,
            report(&|s| s["screen"]["width"] = json!(400)),
        ),
    ] {
        assert_eq!(compare::compare(other.clone(), same()), Err(why));
        assert_eq!(compare::compare(same(), other), Err(why));
    }

    let mut older: Value = serde_json::from_str(&same().json()).unwrap();
    older["rules"] = json!(["no_name"]);
    let it = compare::compare(compare::read(&older.to_string()).unwrap(), same()).unwrap();
    assert_eq!(counts(&it), [0, 0, 0]);
    assert!(
        it.plain(Language::English)
            .contains("only one report has them: small touch areas, ")
    );

    for (key, bad) in [
        ("format", json!("ohand.tree")),
        ("version", json!(2)),
        ("captured_at", json!("\n1. New.")),
        (
            "findings",
            json!([{ "level": "problem", "rule": "no_name", "elements": [] }]),
        ),
    ] {
        let mut file: Value = serde_json::from_str(&same().json()).unwrap();
        file[key] = bad;
        assert_eq!(
            compare::read(&file.to_string()),
            Err(Unlike::NotAReport),
            "{key}"
        );
    }
    assert_eq!(compare::read(""), Err(Unlike::NotAReport));
}

/// Without a place, or with a name that did not come this time.
#[test]
fn an_unchanged_screen_has_nothing_new() {
    let mut nowhere = button("Help", [40, 300], 20);
    nowhere["tap"] = Value::Null;
    let mut nameless = button("Pay", [195, 600], 60);
    nameless["name"] = Value::Null;
    nameless["withheld"] = json!(["name"]);
    let screen = [nowhere, nameless];
    let it = compared(&screen, &screen);
    assert_eq!(counts(&it), [0, 1, 0]);
    let said = it.plain(Language::English);
    let first = " 0 new, 1 still there, 0 not found any more, 1 not fully judged before, 1 not fully judged now.\n";
    assert!(said.contains(first), "{said}");
    assert!(
        said.contains("Where: e2 at the bottom, 195 across and 600 down.\n"),
        "{said}"
    );
}

/// What is not found any more is not fixed when the buttons are gone.
#[test]
fn a_comparison_says_when_there_are_no_buttons() {
    let small: Vec<_> = (1..=4).map(|i| button("a", [40, 100 * i], 20)).collect();
    let mut text = button("Hello", [195, 600], 60);
    text["type"] = json!("text");
    let first = |before: &[Value], now: &[Value]| {
        let said = compared(before, now).plain(Language::English);
        let line = said.lines().next().unwrap().to_owned();
        line.split_once(". ").unwrap().1.to_owned()
    };
    let text = [text];
    assert_eq!(
        first(&small, &text),
        "0 new, 0 still there, 5 not found any more in 2 lines. Buttons and fields: 4 before, 0 now."
    );
    assert_eq!(
        first(&text, &small),
        "5 new in 2 lines, 0 still there, 0 not found any more. \
         Buttons and fields: 0 before, 4 now."
    );
    assert_eq!(
        first(&text, &text),
        "0 new, 0 still there, 0 not found any more. No buttons or fields found, before or now."
    );
}

/// It may not sound as if the app became worse.
#[test]
fn what_was_not_judged_before_is_not_simply_new() {
    let named = button("", [195, 600], 60);
    let mut unknown = named.clone();
    unknown["name"] = Value::Null;
    unknown["withheld"] = json!(["name"]);
    let said = compared(&[unknown], &[named]).plain(Language::English);
    let first = " 1 new, 0 still there, 0 not found any more, 1 not fully judged before.\n";
    assert!(said.contains(first), "{said}");
    assert!(
        said.contains("\nNew can also mean that it was outside the screen or not judged before.\n"),
        "{said}"
    );
}

/// `--save` prints the report from what it saved.
#[test]
fn a_saved_report_says_the_same() {
    let text = element("e1", "text", json!("a"), 10.0, 10.0);
    let mut other = text.clone();
    other["ref"] = json!("e2");
    let report = run(&tree(vec![text, other])).without_names();
    let saved = compare::read(&report.json()).unwrap();
    assert_eq!(saved, report);
}

#[test]
fn asks_about_a_text_that_is_not_in_the_name() {
    let at = |id: &str, kind: &str, name: &str, frame: [i32; 4]| {
        let mut element = element(id, kind, json!(name), 0.0, 0.0);
        let [x, y, width, height] = frame;
        element["frame"] = json!({"x": x, "y": y, "width": width, "height": height});
        element
    };
    let button = |name| at("e1", "button", name, [0, 100, 300, 60]);
    let text = |id: &str, name, x| at(id, "text", name, [x, 110, 40, 20]);
    let asks = |elements: Vec<Value>| {
        let report = run(&tree(elements));
        let found = found(&report).into_iter();
        let found = found.filter(|(_, rule, _)| *rule == Rule::TextNotInName);
        found.map(|(_, _, ids)| ids.join(" ")).collect::<Vec<_>>()
    };
    assert_eq!(
        asks(vec![button("Go"), text("e2", "Checkout", 10)]),
        ["e1 e2"]
    );
    // Upper case, spaces and more words are fine.
    assert!(asks(vec![button("CHECK OUT now"), text("e2", "Checkout", 10)]).is_empty());
    // A badge, a price, and what lies beside it.
    for (shown, x) in [("3", 10), ("$5", 10), ("Checkout", 290)] {
        assert!(
            asks(vec![button("Go"), text("e2", shown, x)]).is_empty(),
            "{shown}"
        );
    }
    // A whole page, and a row with a button of its own.
    let page = ["One", "Two", "Three", "Four"];
    let ids = ["e2", "e3", "e4", "e5"];
    let page = page.iter().zip(ids).map(|(name, id)| text(id, name, 10));
    assert!(asks([button("Close")].into_iter().chain(page).collect()).is_empty());
    let inner = at("e3", "button", "Buy", [200, 100, 60, 60]);
    assert!(asks(vec![button("Go"), text("e2", "Checkout", 10), inner]).is_empty());
    // What nobody knows is no finding.
    let mut nameless = button("");
    nameless["name"] = Value::Null;
    assert!(asks(vec![nameless, text("e2", "Checkout", 10)]).is_empty());

    let screen = tree(vec![button("Go"), text("e2", "Checkout", 10)]);
    let line = "To confirm. Button \"Go\" has the text \"Checkout\" on it that is not in its name. \
        Somebody who says to the iPhone what they see may not reach it. WCAG 2.5.3. \
        Where: e1, without a place. The text is e2, without a place.";
    assert!(plain(&screen).contains(line), "{}", plain(&screen));
    let private = run(&screen).without_names().plain(Language::English);
    assert!(
        !private.contains("Checkout") && !private.contains("Go\""),
        "{private}"
    );
}

#[test]
fn asks_about_a_switch_that_does_not_say_how_it_is_set() {
    let with = |kind: &str, status: &str, bits: Value| {
        let mut element = element("e1", kind, json!("Sound"), 60.0, 60.0);
        element["value_status"] = json!(status);
        element["raw"] = json!({ "bits": bits });
        let report = run(&tree(vec![element]));
        found(&report)
            .iter()
            .any(|(level, rule, _)| *rule == Rule::StateNotTold && *level == Level::Confirm)
    };
    assert!(with("switch", "absent", json!([0, 53])));
    assert!(with("unknown", "absent", json!([12])));
    assert!(!with("switch", "read", json!([0, 53])));
    assert!(!with("unknown", "withheld", json!([12])));
    // Nobody expects one of a button.
    assert!(!with("button", "absent", json!([0])));
}

/// One of each kind of thing that can be found.
fn everything() -> Value {
    let mut app = tree(vec![
        element("e1", "button", json!("Secret plan"), 20.0, 60.0),
        element("e2", "button", json!(""), 60.0, 60.0),
        element("e3", "button", json!("Same"), 60.0, 60.0),
        element("e4", "button", json!("Same"), 60.0, 60.0),
        element("e5", "button", json!("ic_close"), 60.0, 60.0),
        element("e6", "image", json!(""), 60.0, 60.0),
        element("e7", "switch", json!("Wi-Fi"), 60.0, 60.0),
    ]);
    // One on a button would be read with it.
    app["elements"][5]["frame"]["x"] = json!(100);
    app["app"]["name"] = json!("<b>`Shop`</b> & more");
    app
}

#[test]
fn a_file_for_people_says_what_happens_and_how_to_fix_it() {
    let report = run(&everything());
    let rules: Vec<_> = found(&report).iter().map(|(_, rule, _)| *rule).collect();
    for rule in [
        Rule::NoName,
        Rule::SmallTarget,
        Rule::SameName,
        Rule::UnclearName,
        Rule::PictureWithoutName,
        Rule::StateNotTold,
    ] {
        assert!(rules.contains(&rule), "{rule:?} in {rules:?}");
    }
    let file = |format| report.file(format, Language::English);
    let entries = {
        let text = file(Format::Text);
        let starts = |line: &&str| line.starts_with(|c: char| c.is_ascii_digit());
        text.lines().filter(starts).count()
    };
    assert!(entries >= 6, "{entries}");
    for format in [Format::Text, Format::Html, Format::Bug] {
        let text = file(format);
        for part in [
            "Where",
            "What happens to a person",
            "How to fix it",
            "Does a person have to judge it",
            "Yes. A program cannot tell whether this is a problem.",
            "https://www.w3.org/WAI/WCAG22/Understanding/name-role-value.html",
            "Not checked: contrast",
            "Automatic checks find only a part of the problems.",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        let judged = text.matches("What happens to a person").count();
        let expected = if format == Format::Html { 1 } else { entries };
        assert_eq!(judged, expected, "{text}");
        let problem = text.find("Possible problem").unwrap();
        assert!(problem < text.find("To confirm").unwrap(), "{text}");
        // Not even when the report itself still has them.
        for name in ["Secret plan", "Same", "ic_close", "Wi-Fi"] {
            assert!(!text.contains(name), "{name} in {text}");
        }
    }
    let html = file(Format::Html);
    assert!(
        html.contains("&lt;b&gt;") && !html.contains("<b>"),
        "{html}"
    );
    assert_eq!(html.matches("<th scope=\"row\">").count(), entries);
    assert_eq!(html.matches("<th scope=\"col\">").count(), 7);
    let cells = html.matches("<td>").count();
    assert_eq!(cells, entries * 6, "{html}");
    let bug = file(Format::Bug);
    assert!(bug.contains("- App: `\"<b>'Shop'</b> & more\"`\n"), "{bug}");
    assert!(bug.contains("1. Open the app"), "{bug}");
    assert!(compare::read(&file(Format::Json)).is_ok());
}

#[test]
fn a_file_for_people_lists_every_place_and_does_not_sound_as_if_all_is_well() {
    let ids = ["e1", "e2", "e3", "e4", "e5"];
    let many = ids.map(|id| element(id, "button", json!(""), 60.0, 60.0));
    let text = run(&tree(many.to_vec())).file(Format::Text, Language::English);
    assert!(
        ids.iter().all(|id| text.contains(&format!("{id}, "))),
        "{text}"
    );
    assert!(!text.contains("more."), "{text}");

    let fine = element("e1", "button", json!("Buy"), 60.0, 60.0);
    let fine = run(&tree(vec![fine]));
    let html = fine.file(Format::Html, Language::English);
    assert!(!html.contains("<table>"), "{html}");
    assert!(html.contains("can still be hard to use"), "{html}");
}

#[test]
fn the_name_of_a_file_says_what_goes_into_it() {
    for (ending, format) in [
        (Some("txt"), Format::Text),
        (Some("HTML"), Format::Html),
        (Some("md"), Format::Bug),
        (Some("json"), Format::Json),
        (Some("report"), Format::Json),
        (None, Format::Json),
    ] {
        assert_eq!(Format::of(ending), format, "{ending:?}");
    }
}
