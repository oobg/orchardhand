//! The screen as text, and finding one element on it.

use std::time::SystemTime;

use regex::Regex;

use super::{Front, keys::Layout};
use crate::phone::Point;

/// A box in fractions of the screen, like [`Point`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    /// The center, or `None` when it is off screen.
    pub fn center(&self) -> Option<Point> {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0).ok()
    }

    fn contains(&self, p: Point) -> bool {
        (self.x..=self.x + self.width).contains(&p.x())
            && (self.y..=self.y + self.height).contains(&p.y())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Application,
    Button,
    Switch,
    Field,
    Text,
    Image,
    Link,
    Cell,
    Alert,
    /// A key of the on-screen keyboard.
    Key,
    Other,
}

impl Kind {
    fn takes_taps(self) -> bool {
        matches!(
            self,
            Self::Button | Self::Switch | Self::Field | Self::Link | Self::Cell | Self::Key
        )
    }
}

/// An element as the phone reports it. `None` means the phone did not say.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub kind: Kind,
    pub name: Option<String>,
    pub value: Option<String>,
    pub id: Option<String>,
    pub frame: Frame,
    pub visible: bool,
    pub enabled: Option<bool>,
    /// Has the keyboard.
    pub focused: bool,
    /// Hides what is typed, like a password field.
    pub secure: bool,
    /// Index of the element around this one. Always smaller than its own index,
    /// because elements are listed back to front.
    pub parent: Option<usize>,
}

/// Points at an element of one particular reading of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub(super) reading: u64,
    pub(super) index: usize,
}

/// What a device returns before the reading gets its number.
#[derive(Debug, Clone, PartialEq)]
pub struct RawScreen {
    /// Width and height in points.
    pub size: (f64, f64),
    pub elements: Vec<Element>,
    /// Whether something of the system covers the app: Control Center,
    /// Notification Center, or a lock screen that is unlocked but still showing.
    /// `None` when the reading cannot tell. Never guess `false`.
    pub covered: Option<bool>,
}

impl RawScreen {
    /// Every parent comes before what is in it. Anything else would lead out of
    /// the list or around in circles.
    pub(super) fn is_sound(&self) -> bool {
        let mut parents = self.elements.iter().map(|e| e.parent).enumerate();
        parents.all(|(i, parent)| parent.is_none_or(|p| p < i))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub(super) reading: u64,
    pub front: Front,
    pub size: (f64, f64),
    pub elements: Vec<Element>,
    /// Whether something of the system covers the app, if the reading can tell.
    pub covered: Option<bool>,
    /// When the reading was asked for. The screen is never older than this.
    pub asked_at: SystemTime,
}

impl Screen {
    pub fn visible(&self) -> impl Iterator<Item = (Mark, &Element)> {
        self.all().filter(|(_, e)| e.visible)
    }

    /// Everything, including what is scrolled off screen.
    pub fn all(&self) -> impl Iterator<Item = (Mark, &Element)> {
        let reading = self.reading;
        let mark = move |index| Mark { reading, index };
        self.elements
            .iter()
            .enumerate()
            .map(move |(i, e)| (mark(i), e))
    }

    /// Nothing but the app itself could be read.
    pub fn is_empty(&self) -> bool {
        self.visible().all(|(_, e)| e.kind == Kind::Application)
    }

    pub(super) fn is_landscape(&self) -> bool {
        self.size.0 > self.size.1
    }

    /// Compares only what a person could see.
    pub(super) fn looks_like(&self, other: &Self) -> bool {
        let seen = |s: &Self| -> Vec<_> {
            s.visible()
                .map(|(_, e)| (e.kind, e.name.clone(), e.value.clone(), e.frame))
                .collect()
        };
        seen(self) == seen(other)
    }

    pub(super) fn focused(&self) -> Option<&Element> {
        self.elements.iter().find(|e| e.focused)
    }

    /// Which keyboard is up, going by the letters on its keys.
    pub fn keyboard(&self) -> Option<Layout> {
        let has = |letter: &str| {
            self.visible().any(|(_, e)| {
                e.kind == Kind::Key
                    && e.name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(letter))
            })
        };
        match (
            ["ㅁ", "ㄴ", "ㅇ"].into_iter().all(has),
            ["a", "s", "d"].into_iter().all(has),
        ) {
            (true, false) => Some(Layout::Korean),
            (false, true) => Some(Layout::English),
            _ => None,
        }
    }

    fn is_inside(&self, mut index: usize, outer: usize) -> bool {
        while let Some(parent) = self.elements[index].parent {
            if parent == outer {
                return true;
            }
            index = parent;
        }
        false
    }

    /// Whether something drawn later covers the middle of this element.
    pub(super) fn is_covered(&self, index: usize) -> bool {
        let Some(center) = self.elements[index].frame.center() else {
            return false;
        };
        self.elements
            .iter()
            .enumerate()
            .skip(index + 1)
            .any(|(i, e)| {
                e.visible
                    && (e.kind.takes_taps() || e.kind == Kind::Alert)
                    && e.frame.contains(center)
                    && !self.is_inside(i, index)
                    && !self.same_target(index, i)
            })
    }

    /// A button and the text on it are one thing to tap.
    fn same_target(&self, a: usize, b: usize) -> bool {
        if self.is_inside(a, b) || self.is_inside(b, a) {
            return true;
        }
        let (a, b) = (&self.elements[a], &self.elements[b]);
        let over = |x: &Element, y: &Element| x.frame.center().is_some_and(|c| y.frame.contains(c));
        a.name == b.name
            && a.name.is_some()
            && a.kind.takes_taps() != b.kind.takes_taps()
            && over(a, b)
            && over(b, a)
    }

    /// Elements that match, in screen order. `nth` is left to the caller.
    pub fn find(&self, selector: &Selector) -> Vec<Mark> {
        let scope: Option<Vec<usize>> = selector
            .within
            .as_deref()
            .map(|s| self.find(s).into_iter().map(|m| m.index).collect());
        let hits = |joined: bool| -> Vec<Mark> {
            self.visible()
                .filter(|(m, e)| {
                    selector.matches(*m, e, joined)
                        && scope
                            .as_ref()
                            .is_none_or(|s| s.iter().any(|o| self.is_inside(m.index, *o)))
                })
                .map(|(m, _)| m)
                .collect()
        };
        let exact = hits(false);
        if exact.is_empty() { hits(true) } else { exact }
    }

    /// Like [`Screen::find`], but a button and its own text count once.
    pub fn find_targets(&self, selector: &Selector) -> Vec<Mark> {
        let mut targets: Vec<Mark> = Vec::new();
        for mark in self.find(selector) {
            let twin = targets
                .iter_mut()
                .find(|t| self.same_target(t.index, mark.index));
            match twin {
                None => targets.push(mark),
                Some(t) => {
                    let taps = |m: Mark| self.elements[m.index].kind.takes_taps();
                    if taps(mark) && !taps(*t) {
                        *t = mark;
                    }
                }
            }
        }
        targets
    }

    pub fn element(&self, mark: Mark) -> Option<&Element> {
        (mark.reading == self.reading)
            .then(|| self.elements.get(mark.index))
            .flatten()
    }
}

#[derive(Debug, Clone)]
pub enum Text {
    Is(String),
    Has(String),
    Like(Regex),
}

impl Text {
    fn matches(&self, text: Option<&str>) -> bool {
        text.is_some_and(|t| match self {
            Self::Is(s) => t == s,
            Self::Has(s) => t.contains(s.as_str()),
            Self::Like(r) => r.is_match(t),
        })
    }
}

/// Every condition given must hold.
#[derive(Debug, Clone, Default)]
pub struct Selector {
    pub name: Option<Text>,
    pub value: Option<Text>,
    pub kind: Option<Kind>,
    pub id: Option<String>,
    pub mark: Option<Mark>,
    pub within: Option<Box<Selector>>,
    /// Which one of several, counted from 1 in the order candidates are listed.
    pub nth: Option<usize>,
}

impl Selector {
    /// Exactly this name.
    pub fn name(name: &str) -> Self {
        Self {
            name: Some(Text::Is(name.into())),
            ..Self::default()
        }
    }

    pub(super) fn is_blank(&self) -> bool {
        self.name.is_none()
            && self.value.is_none()
            && self.kind.is_none()
            && self.id.is_none()
            && self.mark.is_none()
    }

    /// `joined` also accepts rows whose name and value were read as one line.
    fn matches(&self, mark: Mark, e: &Element, joined: bool) -> bool {
        let name = |wanted: &Text| {
            let first = |n: &str| n.split([',', '\n']).next().map(str::to_owned);
            match (wanted, joined) {
                (Text::Is(_), true) => wanted.matches(e.name.as_deref().and_then(first).as_deref()),
                _ => wanted.matches(e.name.as_deref()),
            }
        };
        self.name.as_ref().is_none_or(name)
            && self
                .value
                .as_ref()
                .is_none_or(|v| v.matches(e.value.as_deref()))
            && self.kind.is_none_or(|k| k == e.kind)
            && self.id.as_ref().is_none_or(|id| e.id.as_ref() == Some(id))
            && self.mark.is_none_or(|m| m == mark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(kind: Kind, name: &str, y: f64, parent: Option<usize>) -> Element {
        Element {
            kind,
            name: Some(name.into()),
            value: None,
            id: None,
            frame: Frame {
                x: 0.1,
                y,
                width: 0.8,
                height: 0.05,
            },
            visible: true,
            enabled: Some(true),
            focused: false,
            secure: false,
            parent,
        }
    }

    fn screen(elements: Vec<Element>) -> Screen {
        Screen {
            reading: 1,
            front: Front::App("com.example.app".into()),
            size: (400.0, 800.0),
            elements,
            covered: Some(false),
            asked_at: SystemTime::UNIX_EPOCH,
        }
    }

    fn indexes(marks: Vec<Mark>) -> Vec<usize> {
        marks.into_iter().map(|m| m.index).collect()
    }

    #[test]
    fn a_button_and_its_text_are_one_target() {
        let s = screen(vec![
            element(Kind::Text, "열기", 0.1, None),
            element(Kind::Button, "열기", 0.1, None),
            element(Kind::Button, "열기", 0.3, None),
            element(Kind::Text, "열기", 0.3, Some(2)),
        ]);
        let open = Selector::name("열기");
        assert_eq!(s.find(&open).len(), 4);
        assert_eq!(indexes(s.find_targets(&open)), [1, 2]);
    }

    #[test]
    fn rows_read_as_one_line_match_by_name_unless_an_exact_one_exists() {
        let row = element(Kind::Cell, "Wi-Fi, 집", 0.1, None);
        let s = screen(vec![row.clone()]);
        assert_eq!(s.find(&Selector::name("Wi-Fi")).len(), 1);
        let s = screen(vec![row, element(Kind::Text, "Wi-Fi", 0.5, None)]);
        assert_eq!(indexes(s.find(&Selector::name("Wi-Fi"))), [1]);
    }

    #[test]
    fn conditions_narrow_each_other() {
        let mut on = element(Kind::Switch, "알림", 0.2, Some(0));
        on.value = Some("켬".into());
        let s = screen(vec![
            element(Kind::Cell, "소리", 0.2, None),
            on,
            element(Kind::Switch, "알림", 0.6, None),
        ]);
        let count = |selector: Selector| s.find(&selector).len();
        assert_eq!(count(Selector::name("알림")), 2);
        assert_eq!(
            count(Selector {
                value: Some(Text::Has("켬".into())),
                ..Selector::name("알림")
            }),
            1
        );
        assert_eq!(
            count(Selector {
                within: Some(Box::new(Selector::name("소리"))),
                ..Selector::default()
            }),
            1
        );
        assert_eq!(
            count(Selector {
                name: Some(Text::Like(Regex::new("^알").unwrap())),
                kind: Some(Kind::Button),
                ..Selector::default()
            }),
            0
        );
    }

    #[test]
    fn a_later_element_covers_but_its_own_text_does_not() {
        let mut s = screen(vec![
            element(Kind::Button, "확인", 0.5, None),
            element(Kind::Text, "확인", 0.5, Some(0)),
        ]);
        assert!(!s.is_covered(0));
        s.elements.push(element(Kind::Alert, "알림", 0.5, None));
        assert!(s.is_covered(0));
    }

    #[test]
    fn tells_the_keyboards_apart() {
        let keys = |letters: &[&str]| {
            screen(
                letters
                    .iter()
                    .map(|l| element(Kind::Key, l, 0.8, None))
                    .collect(),
            )
        };
        assert_eq!(keys(&["ㅁ", "ㄴ", "ㅇ"]).keyboard(), Some(Layout::Korean));
        assert_eq!(keys(&["A", "S", "D"]).keyboard(), Some(Layout::English));
        assert_eq!(keys(&["1", "2"]).keyboard(), None);
    }
}
