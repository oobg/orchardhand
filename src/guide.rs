//! What agents may see and press in Settings, when the owner lets them open it.
//!
//! A row that opens a screen and one that acts at once look the same. So only rows count
//! that were seen on an iPhone, by their identifiers, because names are translated and
//! can repeat. Whatever is not listed is neither told nor pressed.

use crate::control::tree::{Element, Kind, Tree};

const BACK: &str = "BackButton";
/// In place of its name, which is the title of the screen before.
const BACK_NAME: &str = "Back";
/// These rows can name a network or a carrier, so they get a name of their own.
const NAMES: &[(&str, &str)] = &[
    ("com.apple.settings.wifi", "Wi-Fi"),
    ("com.apple.settings.cellular", "Cellular"),
    ("com.apple.settings.personalHotspot", "Personal Hotspot"),
    ("com.apple.settings.vpn", "VPN"),
];
/// Each of them opens another screen and does nothing else.
const OPENS: &[&str] = &[
    "com.apple.settings.wifi",
    "com.apple.settings.bluetooth",
    "com.apple.settings.general",
    "com.apple.settings.accessibility",
    "com.apple.settings.displayAndBrightness",
    "com.apple.settings.notifications",
];
/// The rows of the screens that are known, one list for each. The first is the first
/// screen, the only one without a way back. The rows about accounts, passcodes and
/// passwords are left out, and so are networks and devices.
///
/// Seen on iOS 27.2.1, with the iPhone in Korean.
const SCREENS: &[&[&str]] = &[
    &[
        "com.apple.settings.airplaneMode",
        "com.apple.settings.wifi",
        "com.apple.settings.bluetooth",
        "com.apple.settings.cellular",
        "com.apple.settings.personalHotspot",
        "com.apple.settings.battery",
        "com.apple.settings.vpn",
        "com.apple.settings.general",
        "com.apple.settings.accessibility",
        "com.apple.settings.search",
        "com.apple.settings.displayAndBrightness",
        "com.apple.settings.wallpaper",
        "com.apple.settings.standBy",
        "com.apple.settings.controlCenter",
        "com.apple.settings.camera",
        "com.apple.settings.homeScreen",
        "com.apple.settings.appearance",
        "com.apple.settings.siri",
        "com.apple.settings.notifications",
        "com.apple.settings.sounds",
        "com.apple.settings.focus",
        "com.apple.settings.screenTime",
    ],
    &["wifiSettings.powerToggle"],
    &[
        "com.apple.settings.general.about",
        "com.apple.settings.general.softwareUpdate",
        "com.apple.settings.general.deviceStorage",
        "com.apple.settings.general.appleCareAndWarranty",
        "com.apple.settings.general.airDrop",
        "com.apple.settings.general.airPlayAndContinuity",
        "com.apple.settings.general.pictureInPicture",
        "com.apple.settings.general.screenCapture",
        "com.apple.settings.general.carPlay",
    ],
    &[
        "VOICEOVER_TITLE",
        "ZOOM_TITLE",
        "HOVERTEXT_TITLE",
        "DISPLAY_AND_TEXT",
        "MOTION_TITLE",
        "SPEECH_TITLE",
        "VO_REAL_WORLD_DETECTION_TOP_LEVEL",
        "DESCRIPTIVE_VIDEO",
        "TOUCH_REACHABILITY_TITLE",
    ],
    &[
        "BRIGHTNESS",
        "WHITE_BALANCE",
        "BLUE_LIGHT_REDUCTION",
        "AUTOLOCK",
        "RAISE_TO_WAKE",
        "MORE_IN_ACCESSIBILITY_SETTINGS",
    ],
    &[
        "SCHEDULED_DELIVERY_ID",
        "SHOW_PREVIEW_GROUP_ID",
        "SCREENSHARING_ID",
        "SPOKEN_NOTIFICATIONS_ID",
        "SIRI_SUGGESTIONS_ID",
    ],
];

const SOME_ROWS: &str = "this is Settings, so only the rows that ohand knows are here";
const NO_ROWS: &str =
    "this is a part of Settings that ohand does not know, so only the way back is here";

fn identifier(element: &Element) -> &str {
    element.identifier.as_deref().unwrap_or_default()
}

fn goes_back(element: &Element) -> bool {
    element.kind == Kind::Button && identifier(element) == BACK
}

/// The rows of the screen that this shows. Empty when it is none of them, or could be
/// more than one.
fn rows(tree: &Tree) -> &'static [&'static str] {
    let has = |rows: &[&str]| tree.elements.iter().any(|e| rows.contains(&identifier(e)));
    let mut there = SCREENS.iter().enumerate().filter(|(_, rows)| has(rows));
    let (Some((n, rows)), None) = (there.next(), there.next()) else {
        return &[];
    };
    let is_first = !tree.elements.iter().any(goes_back);
    if is_first == (n == 0) { rows } else { &[] }
}

/// What agents get of this screen.
pub(crate) fn view(tree: &Tree) -> Tree {
    let rows = rows(tree);
    let why = if rows.is_empty() { NO_ROWS } else { SOME_ROWS };
    let mut tree = tree.clone();
    tree.keep_only(why, |element| {
        if goes_back(element) {
            element.name = Some(BACK_NAME.into());
            element.value = None;
            return true;
        }
        if !rows.contains(&identifier(element)) {
            return false;
        }
        if let Some((_, name)) = NAMES.iter().find(|(id, _)| *id == identifier(element)) {
            element.name = Some((*name).into());
            if element.kind != Kind::Switch {
                element.value = None;
            }
        }
        true
    });
    tree
}

/// Whether pressing this one only leads to another screen. `tree` is the whole screen.
pub(crate) fn may_press(tree: &Tree, id: &str) -> bool {
    let rows = rows(tree);
    tree.elements.iter().find(|e| e.id == id).is_some_and(|e| {
        let is_row = e.kind == Kind::Button
            && rows.contains(&identifier(e))
            && OPENS.contains(&identifier(e));
        is_row || goes_back(e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{
        Control, Limits,
        tree::{RawElement, RawTree, Read},
    };

    const BUTTON: u64 = 1;
    const SWITCH: u64 = 1 | 1 << 53;
    const HEADING: u64 = 1 << 16;

    /// The identifier serves as the name and the value too.
    async fn screen(rows: &[(u64, &str)]) -> Tree {
        let phone = crate::fake::Fake::default();
        let elements = rows.iter().zip(1..).map(|((traits, id), line)| RawElement {
            name: Some(format!("name of {id}")),
            value: Some(format!("value of {id}")),
            identifier: Some((*id).into()),
            frame: Some([10.0, 45.0 * f64::from(line), 300.0, 40.0]),
            traits: Some(*traits),
            ..RawElement::default()
        });
        phone.shows(RawTree {
            elements: elements.collect(),
            has_ended: true,
            ..RawTree::default()
        });
        let control = Control::start(phone, Limits::default());
        control.read_tree(Read::default()).await.unwrap()
    }

    fn told(tree: &Tree) -> Vec<String> {
        let view = view(tree);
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
        assert_eq!(
            told(&tree),
            [
                "name of com.apple.settings.airplaneMode",
                "Wi-Fi",
                "name of com.apple.settings.general",
            ]
        );
        assert_eq!(
            pressed(&tree, FIRST),
            ["com.apple.settings.wifi", "com.apple.settings.general"]
        );
        let text = crate::elements::text(&view(&tree));
        assert!(!text.contains("of com.apple.settings.wifi"), "{text}");
        assert!(
            !text.contains("title") && !text.contains("Account"),
            "{text}"
        );
        assert!(text.contains(SOME_ROWS), "{text}");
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
        assert_eq!(told(&tree), ["Back", "name of wifiSettings.powerToggle"]);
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
            assert_eq!(told(&tree), ["Back"]);
            assert_eq!(pressed(&tree, rows), [BACK]);
            assert!(crate::elements::text(&view(&tree)).contains(NO_ROWS));
        }
        // Without a way back it is not one of those below the first.
        assert!(told(&screen(&[about]).await).is_empty());
    }
}
