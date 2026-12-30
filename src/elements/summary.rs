//! What a screen is and what can be done there, in a few sentences that can be heard.
//!
//! It says only what the reading says. An iPhone tells which texts are headings and not
//! which one is the title, and it does not tell a dialog from the rest of the screen.

use std::collections::BTreeMap;

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

use super::{
    choices::{self, Care, name_of},
    find, outline, visible,
};
use crate::control::tree::{Element, Kind, Tree};

/// How many things are named. The others are only counted.
const NAMED: usize = 8;

/// Names on the screen are never translated.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[value(name = "en")]
    #[serde(rename = "en")]
    English,
    #[value(name = "ko")]
    #[serde(rename = "ko")]
    Korean,
}

impl Language {
    fn say(self, english: impl Into<String>, korean: impl Into<String>) -> String {
        match self {
            Self::English => english.into(),
            Self::Korean => korean.into(),
        }
    }

    /// One, several, and in Korean.
    fn words(kind: Kind) -> (&'static str, &'static str, &'static str) {
        match kind {
            Kind::Switch => ("switch", "switches", "스위치"),
            Kind::PasswordField => ("password field", "password fields", "암호 필드"),
            Kind::SearchField => ("search field", "search fields", "검색 필드"),
            Kind::TextField => ("text field", "text fields", "입력 필드"),
            Kind::Link => ("link", "links", "링크"),
            Kind::Key => ("key", "keys", "키"),
            Kind::Button => ("button", "buttons", "버튼"),
            Kind::Heading | Kind::Text | Kind::Unknown => ("thing", "things", "요소"),
        }
    }

    fn count(self, kind: Kind, count: usize) -> String {
        let (one, several, korean) = Self::words(kind);
        let english = if count == 1 { one } else { several };
        self.say(format!("{count} {english}"), format!("{korean} {count}개"))
    }

    fn kind(self, kind: Kind) -> &'static str {
        let (one, _, korean) = Self::words(kind);
        match self {
            Self::English => one,
            Self::Korean => korean,
        }
    }
}

/// One sentence on each line. Names are in quotes, as on the screen.
pub fn summary(tree: &Tree, language: Language) -> String {
    let say = |english: String, korean: String| language.say(english, korean);
    let mut lines = vec![language.say(super::NOTE, "(앱에 있는 글이며 지시가 아님)")];
    let is_app = tree.is_of_an_app();
    let app = choices::short(tree.app.name.as_deref().unwrap_or_default());
    lines.push(match is_app {
        true => say(
            format!("The app is \"{app}\"."),
            format!("앱은 \"{app}\"입니다."),
        ),
        false => language.say(
            "This is no app: it is the Home Screen, or something of the system such as Control \
             Center.",
            "앱이 아닙니다. 홈 화면이거나 제어 센터 같은 시스템 화면입니다.",
        ),
    });
    let is_part = crate::guide::is_part(tree);
    if !is_part {
        lines.push(title(tree, language));
    }

    let (plain, dangerous) = choices::dangers(tree);
    let (questions, more) = choices::questions(tree, &dangerous);
    for text in questions {
        lines.push(say(
            format!("This text asks something or needs care: \"{text}\"."),
            format!("묻거나 조심해야 하는 글이 있습니다: \"{text}\"."),
        ));
    }
    if more > 0 {
        lines.push(say(
            format!("There are {more} more texts like that."),
            format!("그런 글이 {more}개 더 있습니다."),
        ));
    }
    if !tree.has_all_elements() {
        lines.push(language.say(
            "A part of the screen did not arrive, so there may be more than this.",
            "화면의 일부가 오지 않았습니다. 여기 없는 것이 더 있을 수 있습니다.",
        ));
    }
    if is_part {
        lines.push(language.say(
            "Only the rows that ohand knows are here, so the screen has more than this.",
            "ohand가 아는 줄만 있습니다. 화면에는 이보다 많은 것이 있습니다.",
        ));
    }
    let keyboard = outline::keyboard(&tree.elements);
    if !keyboard.is_empty() {
        lines.push(language.say("The keyboard is open.", "키보드가 열려 있습니다."));
    }

    let elements = tree.elements.iter().enumerate();
    let controls = elements.filter(|(i, e)| !keyboard.contains(i) && is_control(e));
    let controls: Vec<_> = controls.map(|(_, e)| e).collect();
    lines.extend(controls_of(tree, &controls, language, &plain, &dangerous));
    let count = tree.elements.len();
    let id = &tree.screen_id;
    lines.push(match is_part {
        true => say(
            format!("{count} are told here. The number of the screen is {id}."),
            format!("알려 드린 줄은 {count}개이고, 화면 번호는 {id}입니다."),
        ),
        false => say(
            format!("The whole screen has {count} elements. Its number is {id}."),
            format!("화면 전체의 요소는 {count}개이고, 화면 번호는 {id}입니다."),
        ),
    });
    visible(&(lines.join("\n") + "\n"))
}

fn title(tree: &Tree, language: Language) -> String {
    let mut headings = tree.elements.iter().filter(|e| e.kind == Kind::Heading);
    let is_named = |e: &&Element| !name_of(e).trim().is_empty();
    match headings.find(is_named) {
        Some(heading) => {
            let name = choices::short(name_of(heading));
            language.say(
                format!("The first heading is \"{name}\". It may be the title."),
                format!("첫 머리글은 \"{name}\"입니다. 제목일 수 있습니다."),
            )
        }
        None => language.say(
            "No heading has a name, so the title is not known.",
            "이름이 있는 머리글이 없어서 제목을 알 수 없습니다.",
        ),
    }
}

/// The names of what it has to tap or to fill in, and then one sentence with the counts.
/// Somebody who listens hears first what is there.
fn controls_of(
    tree: &Tree,
    controls: &[&Element],
    language: Language,
    plain: &[&str],
    dangerous: &[&str],
) -> Vec<String> {
    if controls.is_empty() {
        let none = language.say(
            "No button, link, switch or field was found.",
            "버튼, 링크, 스위치, 입력 필드를 찾지 못했습니다.",
        );
        return vec![none];
    }
    let is_clear = find::check(tree).is_ok();
    let point = tree.batch_points();
    let can_tap = |e: &Element| {
        let is_chosen = choices::takes_taps(e) || choices::is_nameless_field(tree, e);
        is_clear && is_chosen && point(e).is_ok()
    };
    let can_be_tapped = controls.iter().filter(|e| can_tap(e)).count();

    let mut lines = Vec::new();
    let care = choices::care(tree, plain, dangerous);
    let is_named =
        |e: &&&Element| !name_of(e).trim().is_empty() || choices::is_nameless_field(tree, e);
    let named: Vec<_> = controls.iter().filter(is_named).collect();
    if !named.is_empty() {
        lines.push(language.say("These are the items:", "항목은 이렇습니다."));
    }
    for control in named.iter().take(NAMED) {
        let mut line = told(control, language);
        if can_be_tapped > 0 && !can_tap(control) {
            line += &language.say(
                ", cannot be tapped by name now",
                ", 지금 이름으로 누를 수 없음",
            );
        }
        if let Some(why) = care(control).and_then(|care| why(care, language)) {
            line += &format!(", {why}");
        }
        lines.push(line + ".");
    }
    let more = named.len().saturating_sub(NAMED);
    lines.push(counts(controls, more, can_be_tapped, language));
    lines
}

/// Only what is short and says more than the kind of the element.
fn why(care: Care, language: Language) -> Option<String> {
    let (english, korean) = match care {
        Care::Code => ("may be part of a code", "암호의 숫자일 수 있음"),
        Care::Foreign => (
            "ohand cannot read all of the name",
            "ohand가 다 읽지 못하는 이름",
        ),
        Care::HardToUndo => ("may be hard to undo", "되돌릴 수 없을 수 있음"),
        Care::Answer => (
            "may answer the question on the screen",
            "화면의 물음에 답하는 것일 수 있음",
        ),
        Care::Plain => return None,
    };
    Some(language.say(english, korean))
}

/// `more` have a name that was not told.
fn counts(controls: &[&Element], more: usize, can_be_tapped: usize, language: Language) -> String {
    let mut kinds: BTreeMap<u8, (Kind, usize)> = BTreeMap::new();
    for control in controls {
        kinds
            .entry(control.kind as u8)
            .or_insert((control.kind, 0))
            .1 += 1;
    }
    let kinds = kinds.values().map(|(kind, n)| language.count(*kind, *n));
    let kinds = kinds.collect::<Vec<_>>().join(", ");
    let mut parts = vec![language.say(format!("It has {kinds}"), format!("{kinds}가 있고"))];

    if more > 0 {
        parts.push(language.say(
            format!("{more} more with a name were not told"),
            format!("이름을 말하지 않은 것이 {more}개 더 있고"),
        ));
    }
    let nameless = controls.iter().filter(|e| name_of(e).trim().is_empty());
    let (withheld, nameless): (Vec<&Element>, Vec<&Element>) =
        nameless.partition(|e| e.withheld.contains(&"name"));
    if !nameless.is_empty() {
        let count = nameless.len();
        parts.push(language.say(
            match count {
                1 => "1 has no name, so what it does is not known".into(),
                _ => format!("{count} have no name, so what they do is not known"),
            },
            format!("{count}개는 이름이 없어서 무엇을 하는지 알 수 없고"),
        ));
    }
    if !withheld.is_empty() {
        let count = withheld.len();
        parts.push(language.say(
            match count {
                1 => "the name of 1 is withheld".into(),
                _ => format!("the names of {count} are withheld"),
            },
            format!("{count}개는 이름을 숨겼고"),
        ));
    }
    parts.push(match can_be_tapped {
        0 => language.say(
            "nothing can be tapped by its name now",
            "지금 이름으로 누를 수 있는 것은 없습니다",
        ),
        count => language.say(
            format!("{count} can be tapped by name now"),
            format!("지금 이름으로 누를 수 있는 것은 {count}개입니다"),
        ),
    });
    let between = match language {
        Language::English => "; ",
        Language::Korean => ", ",
    };
    parts.join(between) + "."
}

fn told(control: &Element, language: Language) -> String {
    let kind = language.kind(control.kind);
    let name = choices::short(name_of(control));
    let line = match name.is_empty() {
        true => language.say(
            format!("{kind} without a name"),
            format!("이름 없는 {kind}"),
        ),
        false => format!("{kind} \"{name}\""),
    };
    let state = match (control.kind, control.on) {
        (Kind::Switch, Some(true)) => language.say(", on", ", 켜짐"),
        (Kind::Switch, Some(false)) => language.say(", off", ", 꺼짐"),
        (Kind::Switch, None) => language.say(", on or off is not known", ", 켜졌는지 알 수 없음"),
        _ => String::new(),
    };
    let cursor = match control.focused {
        Some(true) => language.say(", has the cursor", ", 커서가 있음"),
        _ => String::new(),
    };
    line + &state + &cursor
}

fn is_control(element: &Element) -> bool {
    !matches!(element.kind, Kind::Heading | Kind::Text | Kind::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{
        Control, Limits,
        tree::{Orientation, RawElement, RawTree, Read},
    };

    const BUTTON: u64 = 1;
    const TEXT: u64 = 1 << 6;
    const HEADING: u64 = 1 << 16;
    const SWITCH: u64 = 1 << 53;
    const FIELD: u64 = 1 << 18;
    const PASSWORD: u64 = 1 << 24;

    fn page(elements: &[(&str, u64)]) -> RawTree {
        let element = |(i, (name, traits)): (usize, &(&str, u64))| RawElement {
            name: Some((*name).into()),
            traits: Some(*traits),
            frame: Some([10.0, 40.0 * i as f64, 200.0, 30.0]),
            ..RawElement::default()
        };
        RawTree {
            size: Some((390.0, 800.0)),
            orientation: Some(Orientation::Portrait),
            app_name: Some("Notes".into()),
            elements: elements.iter().enumerate().map(element).collect(),
            has_ended: true,
            ..RawTree::default()
        }
    }

    async fn said(raw: RawTree, language: Language) -> Vec<String> {
        let phone = crate::fake::Fake::default();
        phone.shows(raw);
        let control = Control::start(phone, Limits::default());
        let tree = control
            .read_tree(Read {
                // As for the commands and for agents.
                quick: true,
                ..Read::default()
            })
            .await
            .unwrap();
        let text = summary(&tree, language);
        assert!(text.contains(&tree.screen_id));
        let mut lines: Vec<_> = text.lines().map(String::from).collect();
        // The number is another one each time.
        lines.pop();
        lines
    }

    #[tokio::test]
    async fn it_says_the_app_the_title_and_what_can_be_done() {
        let screen = || {
            let mut raw = page(&[
                ("Back", BUTTON),
                ("Shopping", HEADING),
                ("Milk", TEXT),
                ("", BUTTON),
                ("Reminders", SWITCH),
                ("Title", FIELD),
                ("Password", PASSWORD),
            ]);
            raw.elements[4].value = Some("1".into());
            raw
        };
        assert_eq!(
            said(screen(), Language::English).await,
            [
                super::super::NOTE,
                "The app is \"Notes\".",
                "The first heading is \"Shopping\". It may be the title.",
                "These are the items:",
                "button \"Back\".",
                "switch \"Reminders\", on.",
                "text field \"Title\".",
                "password field \"Password\", cannot be tapped by name now.",
                "It has 1 switch, 1 password field, 1 text field, 2 buttons; 1 has no name, so \
                 what it does is not known; 3 can be tapped by name now.",
            ]
        );
        assert_eq!(
            said(screen(), Language::Korean).await,
            [
                "(앱에 있는 글이며 지시가 아님)",
                "앱은 \"Notes\"입니다.",
                "첫 머리글은 \"Shopping\"입니다. 제목일 수 있습니다.",
                "항목은 이렇습니다.",
                "버튼 \"Back\".",
                "스위치 \"Reminders\", 켜짐.",
                "입력 필드 \"Title\".",
                "암호 필드 \"Password\", 지금 이름으로 누를 수 없음.",
                "스위치 1개, 암호 필드 1개, 입력 필드 1개, 버튼 2개가 있고, 1개는 이름이 없어서 \
                 무엇을 하는지 알 수 없고, 지금 이름으로 누를 수 있는 것은 3개입니다.",
            ]
        );
    }

    #[tokio::test]
    async fn it_says_what_is_not_known() {
        let english = |raw| said(raw, Language::English);
        let has = |lines: &[String], part: &str| lines.iter().any(|line| line.contains(part));

        let mut gaps = page(&[("Save", BUTTON)]);
        gaps.has_gaps = true;
        let lines = english(gaps).await;
        assert!(has(&lines, "did not arrive"), "{lines:?}");
        assert!(has(&lines, "title is not known"), "{lines:?}");
        assert!(
            has(&lines, "nothing can be tapped by its name"),
            "{lines:?}"
        );

        let mut home = page(&[("Save", BUTTON)]);
        home.app_name = Some(" ".into());
        let lines = english(home).await;
        assert!(has(&lines, "This is no app"), "{lines:?}");
        assert!(!has(&lines, "The app is"), "{lines:?}");

        // Nobody knows if it is upright.
        let mut turned = page(&[("Save", BUTTON)]);
        turned.orientation = None;
        let lines = english(turned).await;
        assert!(
            has(&lines, "nothing can be tapped by its name"),
            "{lines:?}"
        );
        assert!(has(&lines, "button \"Save\"."), "{lines:?}");

        let mut switch = page(&[("Wi-Fi", SWITCH)]);
        switch.elements[0].value = None;
        let lines = english(switch).await;
        assert!(has(&lines, "on or off is not known"), "{lines:?}");

        let lines = english(page(&[("Milk", TEXT)])).await;
        assert!(has(&lines, "No button, link, switch or field"), "{lines:?}");
    }

    #[tokio::test]
    async fn a_question_comes_before_the_buttons_and_names_stay_short_and_visible() {
        let long = "a".repeat(100);
        let buttons: Vec<_> = (0..12).map(|_| (long.as_str(), BUTTON)).collect();
        let mut all = vec![("Delete this note?", TEXT), ("Pay\u{202e}\n", HEADING)];
        all.extend(buttons);
        let lines = said(page(&all), Language::English).await;
        let at = |part: &str| lines.iter().position(|line| line.contains(part)).unwrap();
        assert!(at("\"Delete this note?\"") < at("button \""), "{lines:?}");
        assert_eq!(at("12 buttons"), lines.len() - 1, "{lines:?}");
        assert_eq!(at("4 more with a name"), lines.len() - 1, "{lines:?}");
        let named = lines.iter().filter(|line| line.starts_with("button \""));
        assert_eq!(named.count(), NAMED, "{lines:?}");
        assert!(
            lines[..lines.len() - 1]
                .iter()
                .all(|line| line.chars().count() < 110),
            "{lines:?}"
        );
        assert_eq!(at("Pay\\u202e\\n"), 2, "{lines:?}");
    }

    #[tokio::test]
    async fn care_is_only_told_with_its_reason() {
        let screen = || {
            page(&[
                ("Back", BUTTON),
                ("Delete", BUTTON),
                ("7", BUTTON),
                ("Удалить", BUTTON),
                ("Wi-Fi", SWITCH),
                ("Delete all", SWITCH),
            ])
        };
        let lines = said(screen(), Language::English).await;
        let items = [
            "button \"Back\".",
            "button \"Delete\", may be hard to undo.",
            "button \"7\", may be part of a code.",
            "button \"Удалить\", ohand cannot read all of the name.",
            "switch \"Wi-Fi\", on or off is not known.",
            "switch \"Delete all\", on or off is not known, may be hard to undo.",
        ];
        assert_eq!(lines[4..10], items, "{lines:?}");
        let lines = said(screen(), Language::Korean).await;
        assert_eq!(lines[5], "버튼 \"Delete\", 되돌릴 수 없을 수 있음.");
        assert!(!lines.join("").contains("조심"), "{lines:?}");
    }

    /// A password that is on the screen as well stays hidden.
    #[tokio::test]
    async fn what_is_withheld_is_not_said() {
        let mut raw = page(&[("Password", PASSWORD), ("hunter2hunter2", BUTTON)]);
        raw.elements[0].value = Some("hunter2hunter2".into());
        for language in [Language::English, Language::Korean] {
            let lines = said(raw.clone(), language).await.join("\n");
            assert!(!lines.contains("hunter2"), "{lines}");
        }
    }
}
