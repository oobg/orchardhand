//! Swipes up or down on a screen that the caller has read. Everything before it is the
//! same as for a tap by name.

use super::{SWIPE, SWIPE_FRAME, SWIPE_FRAMES, SWIPE_REST, TAP_READINGS, Worker, after_tap};
use crate::control::{
    Basis, Connect, Direction, Expect, Point, Press, Reason, Report, SwipeRead, tree::Orientation,
};
use std::time::Duration;

impl<C: Connect> Worker<C> {
    pub(super) async fn swipe_read(&mut self, swipe: SwipeRead) -> Result<Report, Reason> {
        self.is_settled()?;
        self.settle_screens();
        let mut how = swipe.how;
        let kept = self
            .screens
            .iter()
            .find(|kept| kept.id == swipe.seen && kept.reader == how.reader)
            .ok_or(Reason::OldMark)?;
        if kept.is_used {
            return Err(Reason::UsedScreen);
        }
        let expect = kept.expect()?;
        let shows = kept.shows.clone();
        // With identifiers, less is withheld.
        how.quick &= kept.is_quick;
        let path = path(swipe.direction)?;
        let mut says = None;
        let mut readings = 1;
        loop {
            let shown = self.read_to_tap(&how, &mut Some(expect.clone())).await?;
            // Nothing tells what is over the Home Screen.
            if !shown.tree.is_of_an_app() {
                return Err(Reason::CoveredBySystem);
            }
            // Also what the caller did not get, from one reading to the next.
            let now = shown.tree.says();
            let is_same = says.replace(now.clone()).is_none_or(|before| before == now);
            if !is_same || shows != Some(shown.tree.shows()) {
                return self.moved(&how, shown).await;
            }
            let screen = &shown.tree.screen;
            match screen.orientation {
                Some(Orientation::Portrait) if screen.width <= screen.height => {}
                None => return Err(Reason::OrientationUnknown),
                _ => return Err(Reason::Landscape),
            }
            self.get_ready(&expect, Press::Once, None).await?;
            if self.may_go(&shown, readings) {
                self.basis = Some(Basis::Tree);
                self.gesture(&expect, &path).await?;
                return self.aftermath(&expect, None, after_tap(swipe.wait)).await;
            }
            if readings == TAP_READINGS {
                return self.moved(&how, shown).await;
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
