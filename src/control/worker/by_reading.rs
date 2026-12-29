//! Swipes and types on a screen that the caller has read. Everything before it is the
//! same as for a tap by name.

use super::{
    Observation, READ_BEFORE, SWIPE, SWIPE_FRAME, SWIPE_FRAMES, SWIPE_REST, SWIPE_SHIFTS, Shown,
    TAP_READINGS, Worker, after_keys, after_tap, check_text,
    checking::{First, Found, Planned, Ready},
    unread_to_tap,
};
use crate::control::{
    Basis, Connect, Device, Direction, Expect, Field, MayStart, Method, Picker, Point, Press, Read,
    Reason, Report, SwipeRead, Type, TypeRead, Unpicked,
    tree::{RawTree, Tree},
};
use std::time::Duration;
use tokio::time::Instant;

/// Whether the screen still is the one that the caller has read.
enum Again {
    /// With the field, if one complete reading showed it all.
    Same(Expect, Box<Shown>, Option<Box<Found>>),
    Other(Box<Report>),
}

impl<C: Connect> Worker<C> {
    pub(super) async fn swipe_read(
        &mut self,
        swipe: SwipeRead,
        may_start: Option<MayStart>,
    ) -> Result<Report, Reason> {
        let (expect, shown) = match self.read_again(swipe.how, &swipe.seen, None).await? {
            Again::Same(expect, shown, _) => (expect, shown),
            Again::Other(report) => return Ok(*report),
        };
        let path = match may_start {
            Some(may_start) => path_from(&shown.tree, swipe.direction, may_start)?,
            None => path(swipe.direction, 0.0)?,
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
        let initial = self.text_start();
        let text = Some(&*request.text);
        let (expect, shown, found) = match self.read_again(typed.how, &typed.seen, text).await? {
            Again::Same(expect, shown, found) => (expect, shown, found),
            Again::Other(report) => return Ok(*report),
        };
        let found = match found {
            Some(found) => *found,
            None => Found {
                ready: self.find_shown(&expect, &request.text, &shown).await?,
                first: None,
            },
        };
        self.basis = Some(Basis::Tree);
        let request = Type {
            expect: Some(expect),
            ..request
        };
        self.type_text(
            request,
            after_keys(typed.wait),
            Some(found),
            Some(initial),
            None,
        )
        .await
    }

    /// Waits until the field that has the cursor on this screen can take the text.
    async fn find_shown(
        &mut self,
        expect: &Expect,
        text: &str,
        shown: &Shown,
    ) -> Result<Ready, Reason> {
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
        self.find_field(expect, text, Method::Keys, None, Some(&is_field))
            .await
    }

    /// For a `text`, one complete reading can be enough, because the whole screen is
    /// compared again once the keyboard is connected. Else it is for a finger, and gets ready
    /// for that as well, so that nothing is asked after the last reading.
    async fn read_again(
        &mut self,
        mut how: Read,
        seen: &str,
        text: Option<&str>,
    ) -> Result<Again, Reason> {
        let touches = text.is_none();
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
        let held = kept.holds.clone();
        let is_recent = touches && kept.began.elapsed() <= READ_BEFORE;
        let before = is_recent.then(|| kept.says.clone());
        // With identifiers, less is withheld.
        how.quick &= kept.is_quick;
        let mut says = None;
        let mut readings = 1;
        let mut is_whole = !touches;
        // The second is only known from a reading with identifiers.
        let (mut is_compared, mut is_other_text) = (touches, false);
        loop {
            let (mut shown, raw) = if is_whole {
                let (shown, raw) = self.read_to_type(&how, &expect).await?;
                (shown, Some(raw))
            } else {
                (
                    self.read_to_tap(&how, &mut Some(expect.clone())).await?,
                    None,
                )
            };
            // Nothing tells what is over the Home Screen.
            if !shown.tree.is_of_an_app() {
                return Err(Reason::CoveredBySystem);
            }
            if shows
                .as_ref()
                .is_some_and(|old| old.0 != shown.tree.screen.orientation)
                || self.direction.is_some() && self.direction != shown.tree.screen.orientation
            {
                return self
                    .turned_reading(&how, shown)
                    .await
                    .map(Box::new)
                    .map(Again::Other);
            }
            self.pin_direction(shown.tree.screen.orientation)?;
            if let Some(raw) = raw.as_ref().filter(|raw| raw.has_ids) {
                let now = Tree::new(raw.clone(), false, None).holds();
                is_compared = true;
                is_other_text |= held.is_other_in(&now);
            }
            // Also what the caller did not get, from one reading to the next.
            let now = shown.tree.says();
            // What comes late may have been there already when the caller read quickly.
            let shows_the_same = shows == Some(shown.tree.shows())
                || how.quick
                    && raw.as_ref().is_some_and(|raw| {
                        shows == Some(Tree::new(raw.clone(), true, None).shows())
                    });
            // A finger goes to the same place wherever the cursor is.
            let looks_the_same = shows_the_same && (touches || cursor == shown.tree.cursor());
            // The new screen would look the same to the caller.
            if looks_the_same && is_other_text {
                return Err(Reason::OtherFieldText);
            }
            let is_same =
                says.replace(now.clone()).is_none_or(|before| before == now) && looks_the_same;
            if !is_same && how.quick && raw.as_ref().is_some_and(RawTree::is_odd) {
                // What came late and is not known may only have changed what is withheld.
                (is_whole, says) = (false, None);
                continue;
            }
            if !is_same {
                return self
                    .moved(&how, shown)
                    .await
                    .map(Box::new)
                    .map(Again::Other);
            }
            if touches {
                shown.tree.screen.direction()?;
                // The same as for a tap by name.
                let said = shown.said.take();
                if let Some(report) = self
                    .ready_for_reading(&how, &expect, Press::Once, said.as_ref())
                    .await?
                {
                    return Ok(Again::Other(Box::new(report)));
                }
            }
            if let (Some(raw), Some(text)) = (raw, text)
                && let Some(found) = found_in(raw, text, &how)
            {
                return Ok(Again::Same(expect, Box::new(shown), Some(Box::new(found))));
            }
            // Also what was withheld from the caller has to be the same.
            let is_second = readings == 1 && before == says;
            if is_compared && self.may_go(&shown, readings + u32::from(is_second)) {
                return Ok(Again::Same(expect, Box::new(shown), None));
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

    /// [`Self::read_to_tap`] with all that a text needs. The first is as the caller reads.
    pub(super) async fn read_to_type(
        &mut self,
        how: &Read,
        expect: &Expect,
    ) -> Result<(Shown, RawTree), Reason> {
        let changes = self.device.as_mut().and_then(Device::changes);
        let changes = changes.filter(|changes| changes.borrow().is_still);
        let began = Instant::now();
        let known = self.front_in_hand();
        let whole = Read {
            quick: false,
            ..how.clone()
        };
        let read = self.read_raw(whole, known, None).await;
        let (raw, Observation { front, said, .. }) = read.map_err(unread_to_tap)?;
        let tree = match how.quick {
            true => Tree::new(raw.without_identifiers(), true, front.as_ref()),
            false => Tree::new(raw.clone(), false, front.as_ref()),
        };
        self.refuse_app_list(&tree).map_err(unread_to_tap)?;
        let expect = &mut Some(expect.clone());
        let shown = self.fit_to_tap((tree, front, said), (began, changes), expect)?;
        Ok((shown, raw))
    }

    /// One step, for both kinds of swipes.
    pub(super) async fn swipe_once(
        &mut self,
        expect: &Expect,
        direction: Direction,
    ) -> Result<(), Reason> {
        self.gesture(expect, &path(direction, 0.0)?).await
    }
}

/// The field with the cursor, if this reading is complete and says that the text can go there.
fn found_in(raw: RawTree, text: &str, how: &Read) -> Option<Found> {
    let rest = raw.rest()?;
    let (field, keyboard) = raw.ready_field().ok()?;
    Planned::new(text, keyboard, Method::Keys).ok()?;
    Some(Found {
        ready: (field, keyboard),
        first: Some(First {
            how: how.clone(),
            rest,
        }),
    })
}

/// The first of a few that begin where it is allowed.
fn path_from(
    tree: &Tree,
    direction: Direction,
    mut may_start: MayStart,
) -> Result<Vec<(Point, Duration)>, Reason> {
    for shift in SWIPE_SHIFTS {
        let path = path(direction, shift)?;
        if may_start(tree, path[0].0) {
            return Ok(path);
        }
    }
    Err(Reason::NotPicked("no swipe may begin here".into()))
}

/// It begins nearer to the middle by `shift`, and is as long as ever.
fn path(direction: Direction, shift: f64) -> Result<Vec<(Point, Duration)>, Reason> {
    let (from, to) = match direction {
        Direction::Down => (SWIPE.0 - shift, SWIPE.1 - shift),
        Direction::Up => (SWIPE.1 + shift, SWIPE.0 + shift),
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
