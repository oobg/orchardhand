//! Checks made-up screens. No text here comes from a real app.

use orchardhand::check::{Language, Level, Refusal, Report, Rule, Why, check};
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
        .map(|n| (n.why, n.elements.iter().map(String::as_str).collect()))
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
         1. Possible problem. Button without a name, e5. Give it a name that says what it does. WCAG 4.1.2.\n\
         2. Possible problem. Button \"Less\", e6. Small, 24 by 24 points. Apple's minimum is 28 by 28.\n\
         3. To confirm. 2 elements are called \"삭제\", e3, e4. Can they be told apart by ear?\n\
         4. Recommendation. Button \"Help\", e2. Small, 40 by 44 points. Apple recommends 44 by 44.\n\
         Not checked: contrast, cut-off text, pictures without a description, \
         whether the names make sense, elements that a screen reader does not get.\n"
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
            "complete": true, "elements": 1, "controls": 1,
            "findings": [
                { "level": "problem", "rule": "no_name", "elements": found },
                { "level": "problem", "rule": "small_target", "elements": found },
            ],
            "not_judged": [],
            "not_checked": [
                "contrast", "cut_off_text", "pictures_without_description",
                "meaning_of_names", "elements_missing_from_tree",
            ],
            "names_left_out": false, "warnings": []
        })
    );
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
         1. Possible problem. Button without a name, e4 @195,300. Give it a name that says what it does. WCAG 4.1.2.\n\
         2. Possible problem. Password field, e5 @195,400. Small, 20 by 20 points. Apple's minimum is 28 by 28.\n\
         3. To confirm. 2 elements have the same name, e2 @195,100, e3 @195,200. Can they be told apart by ear?\n\
         4. Recommendation. Button, e1 @195,0. Small, 40 by 40 points. Apple recommends 44 by 44.\n\
         Not checked: contrast, cut-off text, pictures without a description, \
         whether the names make sense, elements that a screen reader does not get.\n\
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
         1. To confirm. 40 elements have the same name, e1 @350,20, e2 @350,40, e3 @350,60, \
         e4 @350,80, e5 @350,100, and 35 more. Can they be told apart by ear?\n\
         2. Recommendation. 40 buttons, e1 @350,20, e2 @350,40, e3 @350,60, e4 @350,80, \
         e5 @350,100, and 35 more. Small, 44 by 30 points. Apple recommends 44 by 44.\n\
         Not checked: "
        ),
        "{said}"
    );
    let said = all("button", "", 50.0).plain(Language::English);
    assert!(
        said.contains("1. Possible problem. 40 buttons without a name, e1 @350,20,"),
        "{said}"
    );
    assert!(said.contains("Give each a name that says what it does."));

    let unknown = all("unknown", "x", 50.0);
    assert_eq!(unknown.not_fully_judged(), 40);
    let said = unknown.plain(Language::English);
    assert!(
        said.starts_with(
            "\"Shop\", 40 elements. None of the 40 elements was judged.\nNot judged: 40 elements, because the iPhone did not say what kind of \
         element it is. Which: e1, e2, e3, e4, e5, and 35 more.\n"
        ),
        "{said}"
    );
}

/// An app that announces none of its buttons looks like this.
#[test]
fn nothing_found_does_not_sound_as_if_all_is_well() {
    let text = |id| element(id, "text", json!("Hello"), 10.0, 10.0);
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
            vec![text("e1"), element("e2", "image", json!(""), 9.0, 9.0)],
            "2 elements. No buttons or fields found, so nothing was checked.",
        ),
        (
            vec![text("e1"), unknown("e2")],
            "2 elements. No buttons or fields found, and 1 element was not judged.",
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
    assert!(said.contains("1. Possible problem. 2 buttons, e1, e5. Small, 20 by 20"));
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
    assert!(said.contains(
        "1. To confirm. Link \"terms\", e1. Small, 60 by 17 points. Apple's minimum is 28 by 28. \
         A link inside of a text may be smaller.\n"
    ), "{said}");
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
    assert!(text.contains("\nNot judged: the name of 2 elements, because none arrived, or it was left out because it may be secret. Check it by ear. Which: e1, e6.\n"));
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
        text.contains("1. Possible problem. Password field, e1. Small, 20 by 20 points."),
        "{text}"
    );
    assert!(
        text.contains("2. To confirm. 2 elements have the same name, e1, e2."),
        "{text}"
    );
    assert!(
        text.contains("3. Recommendation. Button, e2. Small"),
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
    assert!(text.contains("Text field, e1. Small"), "{text}");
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
    assert!(text.contains("Button without a name, e1."), "{text}");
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
    assert!(text.contains(&format!("\"{}\"…(+10), e2", "가".repeat(200))));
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
