//! A Clear after a result that the caller has read. The result may have gone
//! out without its keys, or only after one more reading. Then the key is read
//! anew, and that reading knows nothing of what came in between.
use super::{batch::TapEvents, *};
use crate::control::{AfterResult, Break, Broken, FrontRevision, TapFrame, UnknownWhy};

/// So many readers can have a result at once.
const READERS: usize = 8;

/// What was known when a result went out. Its picture stays in memory until the
/// next input or another connection, and its number only as a mark.
pub(super) struct Given {
    reader: String,
    told: Told,
    /// A later screen for the same reader. Once it went out, this is over.
    newer: Option<Told>,
    revision: Option<FrontRevision>,
    picture: TapFrame,
    number: Option<u64>,
    /// A direct question found something else in front.
    left: bool,
}

/// What the Clear of this request was compared with last.
pub(super) struct Followed {
    reader: String,
    picture: TapFrame,
    number: Option<u64>,
    display: Option<Vec<u8>>,
}

impl Given {
    fn is_over(&self) -> bool {
        self.newer.as_ref().is_some_and(Told::is_set)
    }

    /// Only what clearly happened speaks against a Clear. `Err` if nobody can
    /// tell, like after a late sign of life or with another listener.
    fn news(&self, now: Option<&FrontRevision>) -> Result<Option<Broken>, Option<Broken>> {
        if self.left {
            return Ok(Some(Break::OtherApp.into()));
        }
        let (Some(old), Some(now)) = (&self.revision, now) else {
            return match (&self.revision, now) {
                (None, None) => Ok(None),
                _ => Err(None),
            };
        };
        if old.source != now.source {
            return Err(None);
        }
        let expect = Expect::App(crate::elements::CALCULATOR.into());
        let events = TapEvents::new(Some(old), true).renewed(Some(old));
        match events.broken_by(now, &expect) {
            Some((why, true)) => Ok(Some(why)),
            Some((why, false)) => Err(Some(why)),
            None => Ok(None),
        }
    }
}

impl<C: Connect> Worker<C> {
    /// Right after the last check of a reading, with nothing that waits in
    /// between.
    pub(super) fn note_given(&mut self, tree: &Tree, front: Option<&Front>, how: &Read) {
        let calculator = matches!(front, Some(Front::App(id)) if id == crate::elements::CALCULATOR);
        if !(how.is_result && calculator && tree.has_ended()) {
            if !how.is_part {
                for given in self.given.iter_mut().filter(|g| g.reader == how.reader) {
                    // One that already went out must not be forgotten.
                    if !given.is_over() {
                        given.newer = Some(tree.told.clone());
                    }
                }
            }
            return;
        }
        self.given.retain(|given| given.reader != how.reader);
        if self.given.len() == READERS {
            self.given.remove(0);
        }
        let device = self.device.as_ref();
        self.given.push(Given {
            reader: how.reader.clone(),
            told: tree.told.clone(),
            newer: None,
            revision: device.and_then(Device::front_revision),
            picture: device.map_or(TapFrame::Missing, Device::tap_frame),
            number: display::number(tree)
                .and_then(|e| e.identifier.as_deref())
                .map(tree::hidden_mark),
            left: false,
        });
    }

    /// The answer to a direct question can know more than the listener.
    pub(super) fn note_front(&mut self, front: &Front) {
        let is_other = match front {
            Front::App(id) => id != crate::elements::CALCULATOR,
            Front::Home | Front::Locked => true,
            _ => false,
        };
        if is_other {
            self.given.iter_mut().for_each(|given| given.left = true);
        }
    }

    /// Another connection has other pictures, and the old one is not kept.
    pub(super) fn forget_pictures(&mut self) {
        for given in &mut self.given {
            given.picture = TapFrame::Missing;
        }
    }

    /// Before the Clear that was just found on a new reading. Nothing is asked
    /// if nothing was told and the screen still looks the same.
    pub(super) async fn follow_given(&mut self, how: &Read, tree: &Tree) -> Result<(), Reason> {
        self.given.retain(|given| !given.is_over());
        let now = self.device.as_ref().and_then(Device::front_revision);
        let picture = self.device.as_ref().map(Device::tap_frame);
        let Some(given) = self
            .given
            .iter()
            .find(|given| given.reader == how.reader && given.told.is_set())
        else {
            return Ok(());
        };
        let number = given.number;
        let news = given.news(now.as_ref());
        let picture = picture.unwrap_or(TapFrame::Missing);
        let looks_same = seen::looks_same(&given.picture, &picture);
        self.clears_given = Some(Followed {
            reader: how.reader.clone(),
            picture,
            number,
            display: display::number(tree).and_then(|e| e.handle.clone()),
        });
        if let Ok(Some(why)) = news {
            return Err(self.refuse_given(Some(why), AfterResult::News, Reason::Interrupted));
        }
        if news.is_ok() && looks_same {
            self.skip(CalculatorSkip::AfterResult(None, AfterResult::Quiet, None));
            return Ok(());
        }
        self.compare_given(news.err().flatten(), Some(tree)).await
    }

    /// The same after a whole screen that went out later than the result. Its keys
    /// are compared, too, and quick readings have no number, so it is asked for.
    pub(super) async fn follow_look(
        &mut self,
        how: &Read,
        tree: &Tree,
        number: u64,
    ) -> Result<(), Reason> {
        if self.clears_given.is_some() {
            return Ok(());
        }
        let device = self.device.as_ref();
        self.clears_given = Some(Followed {
            reader: how.reader.clone(),
            picture: device.map_or(TapFrame::Missing, Device::tap_frame),
            number: Some(number),
            display: display::number(tree).and_then(|e| e.handle.clone()),
        });
        self.compare_given(None, Some(tree)).await
    }

    /// Getting ready can take a while and need another reading, and so can the
    /// permission. What still looks as it did at the last comparison needs no
    /// other question.
    pub(super) async fn follow_given_again(&mut self, tree: Option<&Tree>) -> Result<(), Reason> {
        let Some(followed) = &mut self.clears_given else {
            return Ok(());
        };
        if let Some(tree) = tree {
            followed.display = display::number(tree).and_then(|e| e.handle.clone());
        }
        let now = self.device.as_ref().map(Device::tap_frame);
        let now = now.unwrap_or(TapFrame::Missing);
        let can_compare = matches!(
            (&followed.picture, &now),
            (TapFrame::Current { .. }, TapFrame::Current { .. })
        );
        if can_compare && seen::looks_same(&followed.picture, &now)
            || !can_compare && tree.is_none()
        {
            return Ok(());
        }
        followed.picture = now;
        self.compare_given(None, tree).await
    }

    /// What came with a reading can be older than the picture, so the iPhone is
    /// asked if it can tell.
    async fn compare_given(
        &mut self,
        by: Option<Broken>,
        tree: Option<&Tree>,
    ) -> Result<(), Reason> {
        let Some(followed) = &mut self.clears_given else {
            return Ok(());
        };
        if followed.display.is_none() {
            // Only the reading tells it, so the next one has to be compared, too.
            followed.picture = TapFrame::Missing;
        }
        let number = followed.number;
        let now = match (number, followed.display.clone()) {
            (None, _) => Err(UnknownWhy::NoResult),
            (_, Some(handle)) => (self.ask_number(&handle).await?).ok_or(UnknownWhy::NoAnswer),
            (_, None) => tree
                .and_then(display::number)
                .and_then(|display| display.identifier.clone())
                .ok_or(UnknownWhy::NoDisplay),
        };
        let now = now.and_then(|id| match display::numeric_identifier(&id) {
            true => Ok(tree::hidden_mark(&id)),
            false => Err(UnknownWhy::NotANumber),
        });
        let (after, why) = match now {
            Ok(now) if Some(now) == number => (AfterResult::SameNumber, None),
            Ok(_) => {
                let moved = Reason::ScreenMoved;
                return Err(self.refuse_given(None, AfterResult::OtherNumber, moved));
            }
            Err(why) => (AfterResult::Unknown, Some(why)),
        };
        self.skip(CalculatorSkip::AfterResult(by, after, why));
        Ok(())
    }

    /// Once more right before the finger, without anything that waits.
    pub(super) fn check_given(&mut self, now: Option<&FrontRevision>) -> Result<(), Reason> {
        let Some(followed) = &self.clears_given else {
            return Ok(());
        };
        let given = self
            .given
            .iter()
            .find(|given| given.reader == followed.reader);
        match given.map(|given| given.news(now)) {
            Some(Ok(Some(why))) => {
                Err(self.refuse_given(Some(why), AfterResult::News, Reason::Interrupted))
            }
            _ => Ok(()),
        }
    }

    /// The caller learns of it, so the next Clear goes by its own reading.
    fn refuse_given(&mut self, by: Option<Broken>, after: AfterResult, reason: Reason) -> Reason {
        if let Some(followed) = self.clears_given.take() {
            self.given.retain(|given| given.reader != followed.reader);
        }
        self.skip(CalculatorSkip::AfterResult(by, after, None));
        reason
    }

    /// The same when an older check refused first, as with the keys that came with
    /// the result. It stays if nothing is known to have come since then, or if the
    /// tap ended for another reason, because then the caller has not heard of it.
    pub(super) fn spend_given(&mut self, reader: &str, reason: &Reason) {
        let is_told = matches!(
            reason,
            Reason::Interrupted
                | Reason::ScreenMoved
                | Reason::WrongApp { .. }
                | Reason::NotInFront(_)
        );
        let was_ended = self.halt.is_set() || self.unwanted().is_some();
        if !is_told || was_ended || self.touched {
            return;
        }
        let device = self.device.as_ref();
        let now = device.and_then(Device::front_revision);
        let picture = device.map_or(TapFrame::Missing, Device::tap_frame);
        self.given.retain(|given| {
            let can_compare = matches!(
                (&given.picture, &picture),
                (TapFrame::Current { .. }, TapFrame::Current { .. })
            );
            let is_new = matches!(given.news(now.as_ref()), Ok(Some(_)))
                || can_compare && !seen::looks_same(&given.picture, &picture);
            given.reader != reader || !is_new
        });
    }
}
