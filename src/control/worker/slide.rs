//! Moves a slider. Everything before it is the same as for a tap by name.

use std::time::Duration;

use super::{Act, Worker};
use crate::control::{
    Connect, Pick, Point, Press, Reason, Report, SlideRead, TapRead, Wait,
    tree::{Element, Frame, Tree},
};

/// Before it moves, so that the slider and not the page around it takes the finger.
const GRAB: Duration = Duration::from_millis(100);
const FRAMES: u32 = 40;
const FRAME: Duration = Duration::from_millis(16);
/// Without this, the slider could go on a little when the finger is lifted.
const REST: Duration = Duration::from_millis(200);
/// Half a knob, in points. At both ends, its middle stays this far inside.
const HALF_KNOB: f64 = 16.0;
/// Closer to these edges, iOS takes the finger for itself, in points.
const SIDE: f64 = 20.0;
const BOTTOM: f64 = 34.0;

impl<C: Connect> Worker<C> {
    pub(super) async fn slide_read(
        &mut self,
        slide: SlideRead,
        pick: Pick,
    ) -> Result<Report, Reason> {
        let tap = TapRead {
            how: slide.how,
            seen: None,
            expect: slide.expect,
            press: Press::Once,
            wait: Wait::Drawn,
        };
        self.tap_read(tap, pick, Act::Slide(slide.to)).await
    }
}

/// From where the knob is now to where it has to go.
pub(super) fn path(
    tree: &Tree,
    slider: &Element,
    to: f64,
) -> Result<Vec<(Point, Duration)>, Reason> {
    let invalid = |why: &str| Reason::Invalid(why.into());
    if !(0.0..=100.0).contains(&to) {
        return Err(invalid("a slider goes from 0 to 100 percent"));
    }
    let (Some(now), Some(frame)) = (slider.percent, slider.frame) else {
        return Err(invalid("it is no slider that says its value in percent"));
    };
    if frame.width <= frame.height {
        return Err(invalid("only a slider that lies flat can be moved"));
    }
    let (Some(width), Some(height)) = (tree.screen.width, tree.screen.height) else {
        return Err(Reason::OffScreen);
    };
    if frame.x < 0.0 || frame.x + frame.width > width {
        return Err(Reason::OffScreen);
    }
    let inset = HALF_KNOB.min(frame.height / 2.0).min(frame.width / 4.0);
    let across = |percent: f64| frame.x + inset + (frame.width - 2.0 * inset) * percent / 100.0;
    let (from, to) = (across(now), across(to));
    let y = frame.y + frame.height / 2.0;
    if from.min(to) < SIDE || from.max(to) > width - SIDE || y > height - BOTTOM {
        return Err(invalid(
            "the slider is too close to the edge of the screen, where iOS has its own swipes",
        ));
    }
    let is_on_the_way = |other: &Frame| {
        (other.y..=other.y + other.height).contains(&y)
            && other.x <= from.max(to)
            && other.x + other.width >= from.min(to)
    };
    let mut others = tree.elements.iter().filter(|e| e.id != slider.id);
    if others.any(|e| e.frame.as_ref().is_some_and(is_on_the_way)) {
        return Err(Reason::Covered);
    }
    (0..=FRAMES)
        .map(|i| {
            let x = from + (to - from) * f64::from(i) / f64::from(FRAMES);
            let time = match i {
                0 => GRAB,
                FRAMES => REST,
                _ => FRAME,
            };
            Point::new(x / width, y / height)
                .map(|point| (point, time))
                .map_err(|_| Reason::OffScreen)
        })
        .collect()
}
