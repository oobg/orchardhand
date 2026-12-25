//! Swipes and types on a screen that the caller has read. Everything before it is the
//! same as for a tap by name.

use super::{
    READ_BEFORE, SWIPE, SWIPE_FRAME, SWIPE_FRAMES, SWIPE_REST, Shown, TAP_READINGS, Worker,
    after_keys, after_tap, check_text,
};
use crate::control::{
    Basis, Connect, Direction, Expect, Field, Method, Picker, Point, Press, Read, Reason, Report,
    SwipeRead, Type, TypeRead, Unpicked, tree::Orientation,
};
use std::time::Duration;

/// Whether the screen still is the one that the caller has read.
enum Again {
    Same(Expect, Box<Shown>),
    Other(Box<Report>),
}

impl<C: Connect> Worker<C> {
    pub(super) async fn swipe_read(&mut self, swipe: SwipeRead) -> Result<Report, Reason> {
        let path = path(swipe.direction)?;
        let expect = match self.read_again(swipe.how, &swipe.seen, true).await? {
            Again::Same(expect, _) => expect,
            Again::Other(report) => return Ok(*report),
        };
        self.basis = Some(Basis::Tree);
        self.gesture(&expect, &path).await?;
        self.aftermath(&expect, None, after_tap(swipe.wait)).await
    }

    /// Only into the field that had the cursor when the caller read the screen.
    pub(super) async fn type_read(&mut self, typed: TypeRead) -> Result<Report, Reason> {
        let request = Type {
            expect: None,
            seen: None,
            text: typed.text,
            field: Field::Focused,
            method: match typed.keep_words {
                true => Method::KeepWords,
                false => Method::Keys,
            },
            clear: false,
            submit: false,
        };
        check_text(&request)?;
        let (expect, shown) = match self.read_again(typed.how, &typed.seen, false).await? {
            Again::Same(expect, shown) => (expect, shown),
            Again::Other(report) => return Ok(*report),
        };
        let place = shown.tree.cursor().ok_or(Reason::FieldUnclear)?;
        let field = shown.tree.elements[place].clone();
        let count = shown.tree.elements.len();
        let is_field = Picker::new(move |tree| {
            let now = tree.elements.get(place).ok_or(Unpicked::NotYet)?;
            let is_same = tree.elements.len() == count
                && tree.cursor() == Some(place)
                && (now.kind, &now.name) == (field.kind, &field.name);
            is_same.then(|| now.id.clone()).ok_or(Unpicked::NotYet)
        });
        let found = self
            .find_field(&expect, &request.text, None, Some(&is_field))
            .await?;
        self.basis = Some(Basis::Tree);
        let request = Type {
            expect: Some(expect),
            ..request
        };
        self.type_text(request, after_keys(typed.wait), Some(found))
            .await
    }

    /// `touches`: gets ready for a finger as well, so that nothing is asked after the last
    /// reading.
    async fn read_again(
        &mut self,
        mut how: Read,
        seen: &str,
        touches: bool,
    ) -> Result<Again, Reason> {
        self.is_settled()?;
        self.settle_screens();
        let mut kept = self.screens.iter();
        let kept = kept
            .find(|kept| kept.id == seen && kept.reader == how.reader)
            .ok_or(Reason::OldMark)?;
        if kept.is_used {
            return Err(Reason::UsedScreen);
        }
        let expect = kept.expect()?;
        let (shows, cursor) = (kept.shows.clone(), kept.cursor);
        let is_recent = touches && kept.began.elapsed() <= READ_BEFORE;
        let before = is_recent.then(|| kept.says.clone());
        // With identifiers, less is withheld.
        how.quick &= kept.is_quick;
        let mut says = None;
        let mut readings = 1;
        loop {
            let mut shown = self.read_to_tap(&how, &mut Some(expect.clone())).await?;
            // Nothing tells what is over the Home Screen.
            if !shown.tree.is_of_an_app() {
                return Err(Reason::CoveredBySystem);
            }
            // Also what the caller did not get, from one reading to the next.
            let now = shown.tree.says();
            let is_same = says.replace(now.clone()).is_none_or(|before| before == now)
                && shows == Some(shown.tree.shows())
                // A finger goes to the same place wherever the cursor is.
                && (touches || cursor == shown.tree.cursor());
            if !is_same {
                return self
                    .moved(&how, shown)
                    .await
                    .map(Box::new)
                    .map(Again::Other);
            }
            if touches {
                let screen = &shown.tree.screen;
                match screen.orientation {
                    Some(Orientation::Portrait) if screen.width <= screen.height => {}
                    None => return Err(Reason::OrientationUnknown),
                    _ => return Err(Reason::Landscape),
                }
                // The same as for a tap by name.
                let said = shown.said.take();
                self.get_ready(&expect, Press::Once, said.as_ref()).await?;
            }
            // Also what was withheld from the caller has to be the same.
            let is_second = readings == 1 && before == says;
            if self.may_go(&shown, readings + u32::from(is_second)) {
                return Ok(Again::Same(expect, Box::new(shown)));
            }
            if readings == TAP_READINGS {
                return self
                    .moved(&how, shown)
                    .await
                    .map(Box::new)
                    .map(Again::Other);
            }
            readings += 1;
        }
    }

    /// One step, for both kinds of swipes.
    pub(super) async fn swipe_once(
        &mut self,
        expect: &Expect,
        direction: Direction,
    ) -> Result<(), Reason> {
        self.gesture(expect, &path(direction)?).await
    }
}

fn path(direction: Direction) -> Result<Vec<(Point, Duration)>, Reason> {
    let (from, to) = match direction {
        Direction::Down => SWIPE,
        Direction::Up => (SWIPE.1, SWIPE.0),
    };
    (0..=SWIPE_FRAMES)
        .map(|i| {
            let y = from + (to - from) * f64::from(i) / f64::from(SWIPE_FRAMES);
            let rest = match i {
                SWIPE_FRAMES => SWIPE_REST,
                _ => SWIPE_FRAME,
            };
            Point::new(0.5, y).map(|p| (p, rest))
        })
        .collect::<Result<_, _>>()
        .map_err(|e| Reason::Invalid(e.to_string()))
}
