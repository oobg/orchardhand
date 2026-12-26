//! What agents may see and press in Settings, when the owner lets them open it.
//!
//! A row that opens a screen and one that acts at once look the same. So only rows count
//! that were seen on an iPhone, by their identifiers, because names are translated and
//! can repeat. Whatever is not listed is neither told nor pressed.
//!
//! What a row says can name a network, a device or a person. So agents get a name from
//! here in its place, and of the values only whether a switch is on.

use crate::{
    control::tree::{Element, Kind, Tree, ValueStatus},
    phone::Point,
};

const BACK: &str = "BackButton";
/// In place of its name, which is the title of the screen before.
const BACK_NAME: &str = "Back";
/// Devices nearby can find the iPhone while its screen is open.
const BLUETOOTH: &str = "com.apple.settings.bluetooth";
const HOTSPOT: &str = "com.apple.settings.personalHotspot";
/// Each of them opens another screen and does nothing else. Not [`BLUETOOTH`] or
/// [`HOTSPOT`].
const OPENS: &[&str] = &[
    "com.apple.settings.wifi",
    "com.apple.settings.general",
    "com.apple.settings.accessibility",
    "com.apple.settings.displayAndBrightness",
    "com.apple.settings.notifications",
];
/// An identifier, and what agents get as the name.
type Row = (&'static str, &'static str);
/// The rows of the screens that are known, one list for each. The first is the first
/// screen, the only one without a way back. The rows about accounts, passcodes and
/// passwords are left out, and so are networks and devices.
///
/// Seen on iOS 27.2.1, with the iPhone in Korean.
const SCREENS: &[&[Row]] = &[
    &[
        ("com.apple.settings.airplaneMode", "Airplane Mode"),
        ("com.apple.settings.wifi", "Wi-Fi"),
        (BLUETOOTH, "Bluetooth"),
        ("com.apple.settings.cellular", "Cellular"),
        (HOTSPOT, "Personal Hotspot"),
        ("com.apple.settings.battery", "Battery"),
        ("com.apple.settings.vpn", "VPN"),
        ("com.apple.settings.general", "General"),
        ("com.apple.settings.accessibility", "Accessibility"),
        ("com.apple.settings.search", "Search"),
        (
            "com.apple.settings.displayAndBrightness",
            "Display & Brightness",
        ),
        ("com.apple.settings.wallpaper", "Wallpaper"),
        ("com.apple.settings.standBy", "StandBy"),
        ("com.apple.settings.controlCenter", "Control Center"),
        ("com.apple.settings.camera", "Camera"),
        ("com.apple.settings.homeScreen", "Home Screen"),
        ("com.apple.settings.appearance", "Appearance"),
        ("com.apple.settings.siri", "Siri"),
        ("com.apple.settings.notifications", "Notifications"),
        ("com.apple.settings.sounds", "Sounds"),
        ("com.apple.settings.focus", "Focus"),
        ("com.apple.settings.screenTime", "Screen Time"),
    ],
    &[("wifiSettings.powerToggle", "Wi-Fi")],
    &[
        ("com.apple.settings.general.about", "About"),
        (
            "com.apple.settings.general.softwareUpdate",
            "Software Update",
        ),
        ("com.apple.settings.general.deviceStorage", "iPhone Storage"),
        (
            "com.apple.settings.general.appleCareAndWarranty",
            "AppleCare & Warranty",
        ),
        ("com.apple.settings.general.airDrop", "AirDrop"),
        (
            "com.apple.settings.general.airPlayAndContinuity",
            "AirPlay & Continuity",
        ),
        (
            "com.apple.settings.general.pictureInPicture",
            "Picture in Picture",
        ),
        ("com.apple.settings.general.screenCapture", "Screen Capture"),
        ("com.apple.settings.general.carPlay", "CarPlay"),
    ],
    &[
        ("VOICEOVER_TITLE", "VoiceOver"),
        ("ZOOM_TITLE", "Zoom"),
        ("HOVERTEXT_TITLE", "Hover Text"),
        ("DISPLAY_AND_TEXT", "Display & Text Size"),
        ("MOTION_TITLE", "Motion"),
        ("SPEECH_TITLE", "Speech"),
        ("VO_REAL_WORLD_DETECTION_TOP_LEVEL", "Live Recognition"),
        ("DESCRIPTIVE_VIDEO", "Audio Descriptions"),
        ("TOUCH_REACHABILITY_TITLE", "Touch"),
    ],
    &[
        ("BRIGHTNESS", "Brightness"),
        ("WHITE_BALANCE", "True Tone"),
        ("BLUE_LIGHT_REDUCTION", "Night Shift"),
        ("AUTOLOCK", "Auto-Lock"),
        ("RAISE_TO_WAKE", "Raise to Wake"),
        ("MORE_IN_ACCESSIBILITY_SETTINGS", "More in Accessibility"),
    ],
    &[
        ("SCHEDULED_DELIVERY_ID", "Scheduled Summary"),
        ("SHOW_PREVIEW_GROUP_ID", "Show Previews"),
        ("SCREENSHARING_ID", "Screen Sharing"),
        ("SPOKEN_NOTIFICATIONS_ID", "Announce Notifications"),
        ("SIRI_SUGGESTIONS_ID", "Siri Suggestions"),
    ],
];

const SOME_ROWS: &str =
    "this is Settings, so only the rows that ohand knows are here, with its own names for them";
const NO_ROWS: &str =
    "this is a part of Settings that ohand does not know, so only the way back is here";

fn identifier(element: &Element) -> &str {
    element.identifier.as_deref().unwrap_or_default()
}

/// Two with the same identifier could be anything.
fn is_single(tree: &Tree, element: &Element) -> bool {
    let same = |e: &&Element| identifier(e) == identifier(element);
    tree.elements.iter().filter(same).count() == 1
}

fn is_back(element: &Element) -> bool {
    element.kind == Kind::Button && identifier(element) == BACK
}

/// Leaving the screen could drop or save what the owner is typing.
pub(crate) fn is_typing(tree: &Tree) -> bool {
    let types = |e: &Element| e.focused == Some(true) || e.kind == Kind::Key;
    tree.elements.iter().any(types)
}

fn goes_back(tree: &Tree, element: &Element) -> bool {
    is_back(element) && is_single(tree, element) && !is_typing(tree)
}

/// The rows of the screen that this shows. Empty when it is none of them, or could be
/// more than one.
fn rows(tree: &Tree) -> &'static [Row] {
    let is_there = |(id, _): &Row| tree.elements.iter().any(|e| identifier(e) == *id);
    let has = |rows: &[Row]| rows.iter().any(is_there);
    let mut there = SCREENS.iter().enumerate().filter(|(_, rows)| has(rows));
    let (Some((n, rows)), None) = (there.next(), there.next()) else {
        return &[];
    };
    let is_first = !tree.elements.iter().any(is_back);
    if is_first == (n == 0) { rows } else { &[] }
}

/// What agents get as the name of this one, when they get it at all.
fn name(tree: &Tree, rows: &[Row], element: &Element) -> Option<&'static str> {
    if goes_back(tree, element) {
        return Some(BACK_NAME);
    }
    let row = rows.iter().find(|(id, _)| *id == identifier(element));
    let (_, name) = row.filter(|_| !element.kind.is_field() && is_single(tree, element))?;
    Some(name)
}

/// What agents get of this screen, still with the references of `tree`.
fn view(tree: &Tree) -> Tree {
    let rows = rows(tree);
    let why = if rows.is_empty() { NO_ROWS } else { SOME_ROWS };
    let mut view = tree.clone();
    view.keep_only(why, |element| {
        let Some(name) = name(tree, rows, element) else {
            return false;
        };
        element.name = Some(name.into());
        element.value = None;
        element.value_status = ValueStatus::Absent;
        element.percent = None;
        element.withheld.clear();
        true
    });
    view
}

/// Whether this is what [`told`] left of a screen.
pub(crate) fn is_part(tree: &Tree) -> bool {
    let says = |why: &&str| [SOME_ROWS, NO_ROWS].contains(why);
    tree.warnings.iter().any(says)
}

/// The same to tell. The references count only what is there, because gaps between them
/// would say how much is left out.
pub(crate) fn told(tree: &Tree) -> Tree {
    let mut view = view(tree);
    view.number_again();
    view
}

/// The reference in `tree` of one that [`told`] has, if it may be pressed.
pub(crate) fn to_press(tree: &Tree, id: &str) -> Option<String> {
    reference(tree, id).filter(|id| may_press(tree, id))
}

/// The reference in `tree` of one that [`told`] has, to show it to the owner. Only one
/// that is all on the screen, and never while somebody types.
pub(crate) fn to_show(tree: &Tree, id: &str) -> Option<String> {
    let id = reference(tree, id)?;
    let element = tree.elements.iter().find(|e| e.id == id)?;
    (is_whole(tree, element) && !is_typing(tree)).then_some(id)
}

/// The reference in `tree` of one that [`told`] has.
fn reference(tree: &Tree, id: &str) -> Option<String> {
    let (view, told) = (view(tree), told(tree));
    let (element, _) = view
        .elements
        .into_iter()
        .zip(told.elements)
        .find(|(_, told)| told.id == id)?;
    Some(element.id)
}

/// Whether all of it is on the screen. Something of iOS can lie over the edges.
pub(crate) fn is_whole(tree: &Tree, element: &Element) -> bool {
    /// Points are rounded.
    const ROUGH: f64 = 0.5;
    let inside = |from: f64, long: f64, most: Option<f64>| {
        from >= -ROUGH && most.is_some_and(|most| from + long <= most + ROUGH)
    };
    element.frame.is_some_and(|f| {
        inside(f.x, f.width, tree.screen.width) && inside(f.y, f.height, tree.screen.height)
    })
}

/// Whether pressing this one only leads to another screen. `tree` is the whole screen.
fn may_press(tree: &Tree, id: &str) -> bool {
    let rows = rows(tree);
    tree.elements.iter().find(|e| e.id == id).is_some_and(|e| {
        if !is_whole(tree, e) {
            return false;
        }
        let is_row = e.kind == Kind::Button
            && OPENS.contains(&identifier(e))
            && name(tree, rows, e).is_some()
            && !is_typing(tree);
        is_row || goes_back(tree, e)
    })
}

/// Whether a swipe up or down may begin here. `tree` is the whole screen. When it breaks off
/// right after the finger went down, it is a tap. So it only begins on a known row that is
/// no switch and all on the screen, with nothing else there but text. Never with a slider anywhere, which could
/// have moved along.
pub(crate) fn may_swipe_from(tree: &Tree, point: Point) -> bool {
    let is_text = |e: &Element| matches!(e.kind, Kind::Heading | Kind::Text);
    // It could be anywhere.
    let is_lost = |e: &Element| e.frame.is_none() && !is_text(e) && e.kind != Kind::Button;
    let is_unfit = |e: &Element| e.is_adjustable() || is_lost(e);
    if is_typing(tree) || tree.elements.iter().any(is_unfit) {
        return false;
    }
    let rows = rows(tree);
    let is_row = |e: &Element| {
        let is_known = rows.iter().any(|(id, _)| *id == identifier(e));
        let is_harmless = e.kind == Kind::Button && ![BLUETOOTH, HOTSPOT].contains(&identifier(e));
        is_harmless && is_known && is_single(tree, e) && is_whole(tree, e)
    };
    let there: Vec<_> = tree.at(point).collect();
    there.iter().any(|e| is_row(e)) && there.iter().all(|e| is_row(e) || is_text(e))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::control::{
        Control, Limits,
        tree::{RawElement, RawTree, Read},
    };

    const BUTTON: u64 = 1;
    const SWITCH: u64 = 1 | 1 << 53;
    const HEADING: u64 = 1 << 16;
    const KEY: u64 = 1 << 5;
    const FOCUSED: u64 = 1 << 21;
    /// A password field, a search field and a text field.
    const FIELDS: [u64; 3] = [1 << 24, 1 << 10, 1 << 18];

    /// The identifier serves as the name and the value too.
    fn raw(rows: &[(u64, &str)]) -> RawTree {
        let elements = rows.iter().zip(1..).map(|((traits, id), line)| RawElement {
            name: Some(format!("name of {id}")),
            value: Some(format!("value of {id}")),
            identifier: Some((*id).into()),
            frame: Some([10.0, 45.0 * f64::from(line), 300.0, 40.0]),
            traits: Some(*traits),
            ..RawElement::default()
        });
        RawTree {
            size: Some((390.0, 844.0)),
            elements: elements.collect(),
            has_ended: true,
            ..RawTree::default()
        }
    }

    pub(crate) async fn screen(rows: &[(u64, &str)]) -> Tree {
        read(raw(rows)).await
    }

    async fn read(raw: RawTree) -> Tree {
        let phone = crate::fake::Fake::default();
        phone.shows(raw);
        let control = Control::start(phone, Limits::default());
        control.read_tree(Read::default()).await.unwrap()
    }

    fn names(tree: &Tree) -> Vec<String> {
        let view = told(tree);
        let names = view.elements.iter().map(|e| e.name.clone().unwrap());
        names.collect()
    }

    fn pressed<'a>(tree: &Tree, rows: &[(u64, &'a str)]) -> Vec<&'a str> {
        let ids = tree.elements.iter().map(|e| &*e.id);
        let may = ids.zip(rows).filter(|(id, _)| may_press(tree, id));
        may.map(|(_, (_, row))| *row).collect()
    }

    const FIRST: &[(u64, &str)] = &[
        (HEADING, "title"),
        (BUTTON, "com.apple.settings.primaryAppleAccount"),
        (SWITCH, "com.apple.settings.airplaneMode"),
        (BUTTON, "com.apple.settings.wifi"),
        (BUTTON, "com.apple.settings.general"),
        (BUTTON, "com.apple.settings.passcodeAndBiometrics"),
    ];

    #[tokio::test]
    async fn only_known_rows_are_told_and_only_some_of_them_pressed() {
        let tree = screen(FIRST).await;
        assert_eq!(names(&tree), ["Airplane Mode", "Wi-Fi", "General",]);
        assert_eq!(
            pressed(&tree, FIRST),
            ["com.apple.settings.wifi", "com.apple.settings.general"]
        );
        let text = crate::elements::text(&told(&tree));
        assert!(
            !text.contains("name of") && !text.contains("value of"),
            "{text}"
        );
        assert!(
            !text.contains("title") && !text.contains("Account"),
            "{text}"
        );
        assert!(text.contains(SOME_ROWS), "{text}");
    }

    #[tokio::test]
    async fn only_what_is_wholly_on_the_screen_is_pressed() {
        let rows = [(BUTTON, "com.apple.settings.general")];
        let is_pressed = async |frame, size| {
            let mut raw = raw(&rows);
            (raw.elements[0].frame, raw.size) = (frame, size);
            let tree = read(raw).await;
            !pressed(&tree, &rows).is_empty()
        };
        let screen = Some((390.0, 844.0));
        assert!(is_pressed(Some([0.0, 804.0, 390.0, 40.0]), screen).await);
        for frame in [
            [0.0, 805.0, 390.0, 40.0],
            [0.0, -1.0, 390.0, 40.0],
            [-1.0, 100.0, 300.0, 40.0],
            [91.0, 100.0, 300.0, 40.0],
        ] {
            assert!(!is_pressed(Some(frame), screen).await, "{frame:?}");
        }
        assert!(!is_pressed(None, screen).await);
        assert!(!is_pressed(Some([0.0, 100.0, 390.0, 40.0]), None).await);
    }

    #[tokio::test]
    async fn a_row_that_became_a_switch_is_not_pressed() {
        let rows = [(SWITCH, "com.apple.settings.wifi")];
        assert!(pressed(&screen(&rows).await, &rows).is_empty());
    }

    #[tokio::test]
    async fn on_a_known_screen_the_way_back_is_told_without_its_title() {
        let rows = [
            (BUTTON, BACK),
            (HEADING, "title"),
            (SWITCH, "wifiSettings.powerToggle"),
            (BUTTON, "wifiSettings.currentNetworkConnected"),
            (BUTTON, "wifiSettings.otherNetworkCell"),
        ];
        let tree = screen(&rows).await;
        assert_eq!(names(&tree), ["Back", "Wi-Fi"]);
        assert_eq!(pressed(&tree, &rows), [BACK]);
    }

    #[tokio::test]
    async fn of_any_other_screen_only_the_way_back_is_told() {
        let general = (BUTTON, "com.apple.settings.general");
        let about = (BUTTON, "com.apple.settings.general.about");
        let back = (BUTTON, BACK);
        for rows in [
            &[back, (BUTTON, "password")][..],
            // Rows of two screens, and of the first one below another.
            &[back, about, (SWITCH, "wifiSettings.powerToggle")],
            &[back, general],
        ] {
            let tree = screen(rows).await;
            assert_eq!(names(&tree), ["Back"]);
            assert_eq!(pressed(&tree, rows), [BACK]);
            assert!(crate::elements::text(&told(&tree)).contains(NO_ROWS));
        }
        // Without a way back it is not one of those below the first.
        assert!(names(&screen(&[about]).await).is_empty());
    }

    #[tokio::test]
    async fn every_known_row_has_a_name_from_here_and_no_value() {
        for (n, screen_rows) in SCREENS.iter().enumerate() {
            let back = (n > 0).then_some((BUTTON, BACK));
            let ids = screen_rows.iter().map(|(id, _)| (BUTTON, *id));
            let rows: Vec<_> = back.into_iter().chain(ids).collect();
            let view = told(&screen(&rows).await);
            assert_eq!(view.elements.len(), rows.len());
            assert!(view.elements.iter().all(|e| e.value.is_none()));
            for (_, name) in *screen_rows {
                let is_it = |e: &&Element| e.name.as_deref() == Some(*name);
                assert_eq!(view.elements.iter().filter(is_it).count(), 1, "{name}");
            }
            let json = crate::elements::json(&view);
            assert!(
                !json.contains("name of") && !json.contains("value of"),
                "{json}"
            );
        }
    }

    #[tokio::test]
    async fn of_a_switch_only_on_and_off_is_told() {
        let mut raw = raw(&[(SWITCH, "com.apple.settings.airplaneMode")]);
        raw.elements[0].value = Some("1".into());
        let view = told(&read(raw).await);
        assert_eq!(
            (view.elements[0].on, &view.elements[0].value),
            (Some(true), &None)
        );
    }

    #[tokio::test]
    async fn a_field_is_never_told() {
        let general = (BUTTON, "com.apple.settings.general");
        for field in FIELDS {
            let rows = [general, (field, "com.apple.settings.search")];
            let tree = screen(&rows).await;
            assert!(tree.elements[1].kind.is_field());
            assert_eq!(names(&tree), ["General"]);
        }
    }

    #[tokio::test]
    async fn while_somebody_types_nothing_leaves_the_screen() {
        let back = (BUTTON, BACK);
        let general = (BUTTON, "com.apple.settings.general");
        let toggle = (SWITCH, "wifiSettings.powerToggle");
        for typing in [(KEY, "a"), (FIELDS[0] | FOCUSED, "field")] {
            for (rows, left) in [
                (&[back, toggle, typing][..], &["Wi-Fi"][..]),
                (&[back, typing], &[]),
                (&[general, typing], &["General"]),
            ] {
                let tree = screen(rows).await;
                assert_eq!(names(&tree), left);
                assert!(pressed(&tree, rows).is_empty(), "{rows:?}");
            }
        }
    }

    #[tokio::test]
    async fn two_rows_with_one_identifier_are_left_out() {
        let general = (BUTTON, "com.apple.settings.general");
        let rows = [general, (BUTTON, "com.apple.settings.wifi"), general];
        let tree = screen(&rows).await;
        assert_eq!(names(&tree), ["Wi-Fi"]);
        assert_eq!(pressed(&tree, &rows), ["com.apple.settings.wifi"]);
        let rows = [(BUTTON, BACK), (BUTTON, BACK)];
        let tree = screen(&rows).await;
        assert!(names(&tree).is_empty() && pressed(&tree, &rows).is_empty());
    }

    #[tokio::test]
    async fn a_swipe_only_begins_on_a_known_row_that_is_no_control() {
        const SLIDER: u64 = 1 << 12;
        let general = (BUTTON, "com.apple.settings.general");
        let place = |y: f64| Point::new(0.4, y / 800.0).unwrap();
        let raw = |rows: &[(u64, &str)]| RawTree {
            size: Some((400.0, 800.0)),
            ..raw(rows)
        };
        // The second row begins at 90 and ends at 130.
        for (second, may) in [
            (general, true),
            ((BUTTON, "com.apple.settings.passcodeAndBiometrics"), false),
            ((BUTTON, BLUETOOTH), false),
            ((BUTTON, HOTSPOT), false),
            ((SWITCH, "com.apple.settings.general"), false),
            ((SLIDER, "com.apple.settings.general"), false),
            ((FIELDS[1], "com.apple.settings.search"), false),
            ((HEADING, "title"), false),
        ] {
            let rows = [(BUTTON, "com.apple.settings.wifi"), second];
            let tree = read(raw(&rows)).await;
            assert_eq!(may_swipe_from(&tree, place(110.0)), may, "{second:?}");
            // Between two rows, and below them all.
            assert!(!may_swipe_from(&tree, place(87.0)));
            assert!(!may_swipe_from(&tree, place(600.0)));
        }
        // Something else is in the same place, or could be.
        for (traits, frame, may) in [
            (HEADING, Some(2), true),
            (BUTTON, Some(2), false),
            (SLIDER, Some(2), false),
            (0, Some(2), false),
            (SLIDER, Some(1), false),
            (SWITCH, Some(1), true),
            (SLIDER, None, false),
            (SWITCH, None, false),
        ] {
            let mut raw = raw(&[(BUTTON, "com.apple.settings.wifi"), general, (traits, "x")]);
            raw.elements[2].frame = frame.and_then(|line: usize| raw.elements[line - 1].frame);
            let tree = read(raw).await;
            let is = may_swipe_from(&tree, place(110.0));
            assert_eq!(is, may, "{traits} {frame:?}");
        }
        // A part of the row is not on the screen.
        let mut raw_cut = raw(&[(BUTTON, "com.apple.settings.wifi"), general]);
        raw_cut.elements[1].frame = Some([150.0, 90.0, 300.0, 40.0]);
        assert!(!may_swipe_from(&read(raw_cut).await, place(110.0)));
        // On a screen that is not known, twice there, or while somebody types.
        let about = (BUTTON, "com.apple.settings.general.about");
        for rows in [
            &[(BUTTON, "other"), about][..],
            &[(BUTTON, BACK), general],
            &[general, general],
            &[(BUTTON, "other"), general, (KEY, "a")],
            &[(BUTTON, "other"), general, (FIELDS[0] | FOCUSED, "field")],
        ] {
            let tree = read(raw(rows)).await;
            assert!(!may_swipe_from(&tree, place(110.0)), "{rows:?}");
        }
        let below = read(raw(&[(BUTTON, BACK), about])).await;
        assert!(may_swipe_from(&below, place(110.0)));
    }

    #[tokio::test]
    async fn the_references_do_not_say_how_much_is_left_out() {
        let tree = screen(FIRST).await;
        let ids = |tree: &Tree| {
            tree.elements
                .iter()
                .map(|e| e.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&told(&tree)), ids(&tree)[..3]);
        let real = ids(&told(&tree))
            .iter()
            .map(|id| reference(&tree, id).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(real, ids(&tree)[2..5]);
    }
}
