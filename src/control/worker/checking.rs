//! Typing that is checked: the field is read before the first key and after the last
//! one. What it holds is only compared here and never leaves the control module.

use super::{keys::Progress, typing::check_length, *};
use crate::control::tree::{Focus, FocusedField};

/// The most to wait until the field shows the text.
const APPEARS: Duration = Duration::from_secs(3);
/// Once it stays the same for this long, nothing more comes.
const SETTLES: Duration = Duration::from_millis(400);
/// The most readings in a row that may fail.
const FAILURES: usize = 2;
/// The most keys after the first change of the keyboard, before a look whether it
/// did change.
const FIRST_LETTERS: usize = 6;
/// Backspace may take away a letter of a syllable or all of it, so it goes in rounds.
const ROUNDS: usize = 4;

/// The keys for a text and the keyboard they start on.
#[derive(Clone)]
pub(super) struct Planned {
    pub(super) strokes: Vec<Stroke>,
    pub(super) start: Option<Layout>,
    pub(super) end: Option<Layout>,
}

impl Planned {
    pub(super) fn new(text: &str, start: Option<Layout>) -> Result<Self, Reason> {
        let plan = keys::plan(text, start).map_err(|e| match e {
            keys::Refused::LayoutUnknown => Reason::KeyboardUnknown,
            e => Reason::CannotType(e),
        })?;
        Ok(Self {
            strokes: plan.strokes,
            start,
            end: plan.layout,
        })
    }

    pub(super) fn has_switch(&self) -> bool {
        self.strokes.contains(&Stroke::SWITCH)
    }

    /// Without letters both keyboards give the same text, so either will do.
    fn starts_on(&self) -> Layout {
        self.start.unwrap_or(Layout::English)
    }

    /// The first change of the keyboard, and the end of the letters that show it.
    fn first_letters(&self) -> Option<(usize, usize)> {
        let is_switch = |s: &Stroke| *s == Stroke::SWITCH;
        let first = self.strokes.iter().position(is_switch)?;
        let after = &self.strokes[first + 1..];
        // iOS may correct a word once a space follows it.
        let is_end = |s: &Stroke| is_switch(s) || *s == Stroke::SPACE;
        let next = after.iter().position(is_end).unwrap_or(after.len());
        Some((first, first + 1 + next.min(FIRST_LETTERS)))
    }
}

impl<C: Connect> Worker<C> {
    /// Connect the keyboard and see where its letters will go, both at once. Gives a
    /// time at which the right app was in front, and the field if it can be read.
    pub(super) async fn arm_and_look(
        &mut self,
        expect: &Expect,
    ) -> Result<(Instant, Option<FocusedField>), Reason> {
        self.still_wanted()?;
        self.may_show()?;
        let reading = self.start_reading()?;
        let known = self.arm_keys(expect).await?;
        match self.wait_for_tree(reading).await?.map(RawTree::focus) {
            Some(Focus::Field(field)) => Ok((known, Some(field))),
            Some(Focus::Password) => {
                self.release().await;
                Err(Reason::SecureField)
            }
            Some(Focus::Unclear) | None => Ok((known, None)),
        }
    }

    /// Type and see that the field shows it. When a change of the keyboard got lost,
    /// everything after it is typed again, once. Gives how the field compares and the
    /// keyboard that is up at the end.
    pub(super) async fn type_checked(
        &mut self,
        expect: &Expect,
        text: &str,
        planned: Planned,
        field: &FocusedField,
        known: Instant,
    ) -> Result<(Verdict, Option<Layout>), Reason> {
        let text = keys::compose(text);
        let mut rest = planned.strokes.clone();
        let first = planned.first_letters();
        let mut whole = planned;
        let mut known = Some(known);
        if self.caps_switches.is_none()
            && let Some((first, until)) = first
        {
            let start = whole.starts_on();
            let begun = &whole.strokes[..until];
            self.press_all(expect, begun, known.take()).await?;
            let Some(value) = self.wait_for_text(field, begun, start).await? else {
                return Err(Reason::NotConfirmed);
            };
            match keys::did_switch(&field.value, &value, begun, first, start) {
                Some(keys::Switched::Yes) => {
                    self.caps_switches = Some(true);
                    rest.drain(..until);
                }
                Some(keys::Switched::No { wrong }) => {
                    let kept = self.take_back(expect, field, &text, &value, wrong).await?;
                    // If that press locked the capitals, this one unlocks them. If it
                    // got lost, this one changes the keyboard.
                    self.press_all(expect, &[Stroke::SWITCH], None).await?;
                    let up = self.see_keyboard(expect, field).await?;
                    self.caps_switches = Some(up != start);
                    rest = Planned::new(&text[kept..], Some(up))?.strokes;
                    whole = Planned::new(&text, Some(up))?;
                }
                None => return Err(Reason::OtherText),
            }
        }
        if !rest.is_empty() {
            self.press_text(expect, &rest, known.take()).await?;
        }
        let mut end = whole.end;
        let mut may_repair = true;
        loop {
            let start = whole.starts_on();
            let seen = self.wait_for_text(field, &whole.strokes, start).await?;
            let Some(value) = seen else {
                return Ok((Verdict::NotCompared, end));
            };
            let verdict = match keys::progress(&field.value, &value, &whole.strokes, start) {
                Progress::Done => Verdict::Exact,
                Progress::Restyled => Verdict::Restyled,
                Progress::Slipped { wrong } => {
                    if std::mem::take(&mut may_repair) {
                        let kept = self.take_back(expect, field, &text, &value, wrong).await?;
                        let up = self.see_keyboard(expect, field).await?;
                        let again = Planned::new(&text[kept..], Some(up))?;
                        self.press_text(expect, &again.strokes, None).await?;
                        end = again.end;
                        continue;
                    }
                    end = None;
                    Verdict::Different
                }
                Progress::Other(verdict) => verdict,
            };
            return Ok((verdict, end));
        }
    }

    /// Changes the keyboard in the way that works on this iPhone.
    pub(super) async fn press_text(
        &mut self,
        expect: &Expect,
        strokes: &[Stroke],
        known: Option<Instant>,
    ) -> Result<(), Reason> {
        let is_slow = self.caps_switches != Some(true);
        let keys = strokes.iter().map(|s| match *s {
            Stroke::SWITCH if is_slow => Stroke::SLOW_SWITCH,
            s => s,
        });
        let keys: Vec<_> = keys.collect();
        check_length(&keys, &self.limits, self.deadline)?;
        self.press_all(expect, &keys, known).await
    }

    /// Which keyboard is up. The one on the screen hides while ours is connected, so
    /// ours goes away for that and comes back.
    async fn see_keyboard(
        &mut self,
        expect: &Expect,
        field: &FocusedField,
    ) -> Result<Layout, Reason> {
        let up = self.keyboard_on_screen().await?;
        let up = up.ok_or(Reason::KeyboardUnknown)?;
        self.arm_keys(expect).await?;
        match self.wait_until(field, |_| true).await? {
            Some(_) => Ok(up),
            None => Err(Reason::NotConfirmed),
        }
    }

    /// Delete the last characters, which are wrong. Gives how much of the text is
    /// there then, in bytes, and fails when anything else is.
    async fn take_back(
        &mut self,
        expect: &Expect,
        field: &FocusedField,
        text: &str,
        value: &str,
        wrong: usize,
    ) -> Result<usize, Reason> {
        let count = |value: &str| keys::compose(value).chars().count();
        // Never more than what is ours.
        let right = count(value).saturating_sub(wrong);
        let mut left = wrong;
        for _ in 0..ROUNDS {
            self.press_all(expect, &vec![Stroke::BACKSPACE; left], None)
                .await?;
            let Some(value) = self.wait_until(field, |_| false).await? else {
                break;
            };
            if let Some(kept) = keys::holds(&field.value, &value, text) {
                return Ok(kept);
            }
            left = count(&value).saturating_sub(right);
            if left == 0 {
                break;
            }
        }
        Err(Reason::OtherText)
    }

    async fn wait_for_text(
        &mut self,
        field: &FocusedField,
        strokes: &[Stroke],
        start: Layout,
    ) -> Result<Option<String>, Reason> {
        let is_done = |value: &str| {
            let progress = keys::progress(&field.value, value, strokes, start);
            progress == Progress::Done
        };
        self.wait_until(field, is_done).await
    }

    /// Read the field until it is as wanted or stays the same. Gives what it holds,
    /// or `None` when it cannot be read.
    async fn wait_until(
        &mut self,
        field: &FocusedField,
        is_done: impl Fn(&str) -> bool,
    ) -> Result<Option<String>, Reason> {
        let until = Instant::now() + APPEARS;
        let mut same: Option<(String, Instant)> = None;
        let mut failures = 0;
        loop {
            let started = Instant::now();
            let reading = self.start_reading()?;
            match self.wait_for_tree(reading).await?.map(RawTree::focus) {
                Some(Focus::Password) => return Err(Reason::SecureField),
                Some(Focus::Field(now)) if !now.is_same_field(field) => {
                    return Err(Reason::FieldChanged);
                }
                Some(Focus::Field(now)) => {
                    failures = 0;
                    if is_done(&now.value) {
                        return Ok(Some(now.value));
                    }
                    let is_still = same.as_ref().is_some_and(|(value, _)| *value == now.value);
                    if !is_still {
                        same = Some((now.value, started));
                    } else if let Some((value, _)) =
                        same.take_if(|(_, since)| started >= *since + SETTLES)
                    {
                        return Ok(Some(value));
                    }
                }
                Some(Focus::Unclear) | None => failures += 1,
            }
            if failures >= FAILURES || Instant::now() >= until {
                return Ok(None);
            }
            self.hold(NOTICE).await?;
        }
    }

    fn start_reading(&mut self) -> Result<TreeReading, Reason> {
        let lost = || Reason::Phone(Fault::Lost("not connected".into()));
        // The kind and the value come early, the identifiers later.
        Ok(self.device.as_mut().ok_or_else(lost)?.read_tree(true))
    }

    /// `None` when the phone does not show it.
    async fn wait_for_tree(&mut self, reading: TreeReading) -> Result<Option<RawTree>, Reason> {
        let over = over(self.turn.clone(), self.closing.clone());
        let result = tokio::select! {
            biased;
            () = over => return Err(self.why(Reason::Interrupted)),
            result = timeout(self.limits.call, reading) => result,
        };
        self.last_call = Instant::now();
        Ok(result.ok().and_then(Result::ok))
    }
}
