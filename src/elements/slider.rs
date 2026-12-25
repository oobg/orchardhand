//! Finds the slider that a caller wants to move, and refuses those that are up to the
//! owner.

use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use unicode_normalization::UnicodeNormalization;

use super::{
    choices::{SETTINGS, dangers, texts},
    find::{Named, Unclear, find_among},
};
use crate::{
    check::is_hidden,
    control::tree::{Element, Frame, Tree},
    risk::{self, Asks},
};

/// Apps show whole numbers, so nothing closer can be seen.
const CLOSE_ENOUGH: f64 = 0.5;
/// How a slider that does something at its end is called, without spaces.
const DOES: [&str; 8] = [
    "slideto",
    "slidefor",
    "swipeto",
    "dragto",
    "밀어서",
    "밀면",
    "슬라이드하여",
    "드래그하여",
];

/// One that was found, with its value in percent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slider {
    pub value: f64,
    pub frame: Frame,
}

impl Slider {
    pub fn is_at(&self, value: f64) -> bool {
        (self.value - value).abs() < CLOSE_ENOUGH
    }
}

/// Why no slider is moved. Like [`Unclear`], this says what is on the screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Unfit {
    Unclear(Unclear),
    /// Or it does not lie flat, or does not say its value in percent.
    NoSlider,
    Settings,
    /// The screen asks about something that nobody can take back.
    Question,
    /// Its name says that it does something, or does not say enough.
    Risky,
    /// The one that was moved before is not there any more.
    Another,
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unclear(unclear) => return unclear.fmt(f),
            Self::NoSlider => "what has this name is no slider that says its value in percent",
            Self::Settings => "the sliders of the Settings app are up to the owner",
            Self::Question => {
                "the screen asks about something that cannot be undone, which is up to the owner"
            }
            Self::Risky => "moving this may do something that cannot be undone",
            Self::Another => "the slider is not where it was any more",
        })
    }
}

/// What the readings showed.
#[derive(Default)]
pub struct Found {
    /// The slider in the last reading that had it.
    pub slider: Option<Slider>,
    pub unfit: Option<Unfit>,
}

/// For [`Control::slide_read`]. It chooses the slider unless that is at `to` already.
/// Without `to` it only looks. `before` is where it was found the first time.
///
/// [`Control::slide_read`]: crate::control::Control::slide_read
pub fn slider(
    wanted: Named,
    to: Option<f64>,
    before: Option<Frame>,
) -> (
    impl FnMut(&Tree) -> Result<String, String> + Send + 'static,
    impl FnOnce() -> Found,
) {
    let found = Arc::new(Mutex::new(Found::default()));
    let kept = found.clone();
    let pick = move |tree: &Tree| {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        let (element, slider) = match find(tree, &wanted, before) {
            Ok(found) => found,
            Err(unfit) => {
                kept.unfit = Some(unfit);
                return Err("no slider was chosen".into());
            }
        };
        *kept = Found {
            slider: Some(slider),
            unfit: None,
        };
        match to {
            Some(to) if !slider.is_at(to) => Ok(element.id.clone()),
            _ => Err("nothing has to be moved".into()),
        }
    };
    let found = move || std::mem::take(&mut *found.lock().unwrap_or_else(PoisonError::into_inner));
    (pick, found)
}

fn find<'a>(
    tree: &'a Tree,
    wanted: &Named,
    before: Option<Frame>,
) -> Result<(&'a Element, Slider), Unfit> {
    let element = find_among(tree, wanted, |e| of(e).is_some()).map_err(|unclear| {
        let is_other = unclear == Unclear::NotFound && tree.elements.iter().any(|e| wanted.fits(e));
        match is_other {
            true => Unfit::NoSlider,
            false => Unfit::Unclear(unclear),
        }
    })?;
    let slider = of(element).ok_or(Unfit::NoSlider)?;
    // An app without a name could be this one.
    if tree
        .app
        .bundle_id
        .as_deref()
        .is_none_or(|app| app == SETTINGS)
    {
        return Err(Unfit::Settings);
    }
    if !dangers(tree).1.is_empty() {
        return Err(Unfit::Question);
    }
    // The words may stand beside it.
    let is_beside = |text: &str| does(text) && risk::is_risky(text);
    let name = element.name.as_deref().unwrap_or_default();
    if risk::asks(name) != Asks::Never || does(name) || texts(tree).any(is_beside) {
        return Err(Unfit::Risky);
    }
    if before.is_some_and(|before| before != slider.frame) {
        return Err(Unfit::Another);
    }
    Ok((element, slider))
}

fn of(element: &Element) -> Option<Slider> {
    let (value, frame) = element.percent.zip(element.frame)?;
    (frame.width > frame.height).then_some(Slider { value, frame })
}

fn does(text: &str) -> bool {
    let text = text.nfkc().filter(|c| !c.is_whitespace() && !is_hidden(*c));
    let text = text.collect::<String>().to_lowercase();
    DOES.iter().any(|words| text.contains(words))
}
