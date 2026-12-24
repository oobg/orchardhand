//! Keys in quick succession. The phone is asked what is in front before, while and
//! after they go out, but no key waits for an answer.

use super::*;

/// Before Return or a shortcut, the right app was in front this recently.
const FOR_SHORTCUTS: Duration = Duration::from_millis(1500);

/// All keys that are down from a moment on. One of these is one report to the phone,
/// so the next key can go down in the same report that lets go of the last one.
#[derive(Debug, PartialEq)]
pub(super) struct Frame {
    /// The time since the frame before.
    wait: Duration,
    down: Vec<u8>,
}

/// What goes to the phone for these strokes. It ends with nothing down.
pub(super) fn frames(strokes: &[Stroke], limits: &Limits) -> Vec<Frame> {
    let mut frames = Vec::new();
    let mut wait = Duration::ZERO;
    // The key that is still down, if the next one may replace it.
    let mut down = None;
    let mut since_switch: Option<Duration> = None;
    let mut push = |wait: Duration, down: Vec<u8>, since: &mut Option<Duration>| {
        if let Some(since) = since {
            *since += wait;
        }
        frames.push(Frame { wait, down });
    };
    for &s in strokes {
        let gap = match s {
            Stroke::SWITCH => limits.switch_gap,
            Stroke::SPACE => limits.space_gap,
            _ => Duration::ZERO,
        };
        let mut before = gap;
        if s == Stroke::SPACE
            && let Some(since) = since_switch
        {
            before = before.max(limits.switch_to_space.saturating_sub(since));
        }
        let is_apart = !before.is_zero() || !gap.is_zero() || s.modifier.is_some();
        // The same key again, or a key that has to stand alone.
        if down.is_some_and(|key| is_apart || key == s.key) {
            push(wait, vec![], &mut since_switch);
            wait = limits.key_gap;
        }
        wait = wait.max(before);
        if let Some(modifier) = s.modifier {
            push(wait, vec![modifier], &mut since_switch);
            push(Duration::ZERO, vec![modifier, s.key], &mut since_switch);
            push(limits.key_hold, vec![modifier], &mut since_switch);
            push(Duration::ZERO, vec![], &mut since_switch);
        } else {
            push(wait, vec![s.key], &mut since_switch);
            if !is_apart {
                down = Some(s.key);
                wait = limits.key_hold + limits.key_gap;
                continue;
            }
            push(limits.key_hold, vec![], &mut since_switch);
        }
        if s == Stroke::SWITCH {
            since_switch = Some(Duration::ZERO);
        }
        down = None;
        wait = gap.max(limits.key_gap);
    }
    if down.is_some() {
        push(limits.key_hold, vec![], &mut since_switch);
    }
    frames
}

pub(super) fn time_for(frames: &[Frame]) -> Duration {
    frames.iter().map(|f| f.wait).sum()
}

impl<C: Connect> Worker<C> {
    /// Get ready for keys. Gives a time at which the right app was in front.
    pub(super) async fn arm_keys(&mut self, expect: &Expect) -> Result<Instant, Reason> {
        self.checking = None;
        let was_there = self.front.as_ref().is_some_and(|(front, asked)| {
            is_expected(front, expect) && asked.elapsed() <= self.limits.seen
        });
        if !was_there {
            // A locked phone or another app must not even notice the keyboard.
            let asked = Instant::now();
            self.check_front(expect).await?;
            self.plug_in().await?;
            return Ok(asked);
        }
        self.still_wanted()?;
        // Both at once, because each waits for the phone.
        let (asked, mut question) = (Instant::now(), self.question()?);
        self.plug_in().await?;
        match self.answer(&mut question, self.limits.call).await? {
            Some(Ok(front)) => {
                if let Err(reason) = self.judge(front, expect) {
                    self.front = None;
                    self.release().await;
                    return Err(reason);
                }
                self.saw(expected_front(expect), asked);
                Ok(asked)
            }
            None | Some(Err(Fault::Slow)) => Err(Reason::TooSlow),
            Some(Err(fault)) => Err(Reason::Phone(fault)),
        }
    }

    async fn plug_in(&mut self) -> Result<(), Reason> {
        self.armed_at = Some(Instant::now());
        self.has_keyboard = true;
        ask!(self, self.limits.open, arm(Input::Keys)).map_err(Reason::Phone)
    }

    /// `known` is when the right app was in front.
    pub(super) async fn press_all(
        &mut self,
        expect: &Expect,
        strokes: &[Stroke],
        known: Option<Instant>,
    ) -> Result<(), Reason> {
        // Return or a shortcut can do more harm than a letter.
        let is_text = strokes.iter().all(|s| s.is_text());
        let fresh = if is_text {
            self.limits.fresh
        } else {
            FOR_SHORTCUTS
        };
        let known = match known.filter(|known| known.elapsed() <= fresh) {
            Some(known) => known,
            None => {
                let asked = Instant::now();
                self.check_front(expect).await?;
                asked
            }
        };
        let frames = frames(strokes, &self.limits);
        let mut down = Vec::new();
        let result = self.send_keys(expect, &frames, known, &mut down).await;
        if down.is_empty() {
            return result;
        }
        let released = self.let_go(|i| Event::Key(down[i]), down.len()).await;
        result.and(released)
    }

    /// Asks about the app in front all along, and stops at the first wrong answer.
    /// `down` holds every key that may be down, also when this fails.
    async fn send_keys(
        &mut self,
        expect: &Expect,
        frames: &[Frame],
        known: Instant,
        down: &mut Vec<u8>,
    ) -> Result<(), Reason> {
        let mut question: Option<Question> = None;
        let mut next_question = known + self.limits.recheck;
        let mut last = Instant::now();
        for frame in frames {
            // From when the last one went out, so nothing has to catch up.
            self.hold((last + frame.wait).saturating_duration_since(Instant::now()))
                .await?;
            if question.is_none() && Instant::now() >= next_question {
                next_question = Instant::now() + self.limits.recheck;
                question = Some(self.question()?);
            }
            if let Some(mut asking) = question.take_if(|q| q.is_finished()) {
                match self.answer(&mut asking, Duration::ZERO).await? {
                    Some(Ok(front)) => self.judge(front, expect)?,
                    None | Some(Err(Fault::Slow)) => {}
                    Some(Err(fault)) => return Err(Reason::Phone(fault)),
                }
            }
            last = Instant::now();
            self.begin_input();
            self.set_keys(&frame.down, down).await?;
        }
        Ok(())
    }

    async fn set_keys(&mut self, keys: &[u8], down: &mut Vec<u8>) -> Result<(), Reason> {
        // Until the phone has it, both the old and the new ones may be down.
        let new = keys.iter().filter(|k| !down.contains(k));
        let new: Vec<u8> = new.copied().collect();
        down.splice(0..0, new.into_iter().rev());
        ask!(self, self.limits.event, keys(keys)).map_err(Reason::Phone)?;
        down.retain(|k| keys.contains(k));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Stroke = Stroke {
        modifier: None,
        key: 4,
    };
    const B: Stroke = Stroke {
        modifier: None,
        key: 5,
    };

    fn sent(strokes: &[Stroke], limits: &Limits) -> Vec<Vec<u8>> {
        let frames = frames(strokes, limits).into_iter();
        frames.map(|f| f.down).collect()
    }

    #[test]
    fn another_key_replaces_the_last_one_and_the_same_key_is_let_go_first() {
        let limits = Limits::default();
        assert_eq!(sent(&[A, B], &limits), [vec![4], vec![5], vec![]]);
        assert_eq!(sent(&[A, A], &limits), [vec![4], vec![], vec![4], vec![]]);
        let shifted = Stroke {
            modifier: Some(0xE1),
            ..B
        };
        assert_eq!(
            sent(&[A, shifted, A], &limits),
            [
                vec![4],
                vec![],
                vec![0xE1],
                vec![0xE1, 5],
                vec![0xE1],
                vec![],
                vec![4],
                vec![]
            ]
        );
    }

    #[test]
    fn a_space_only_stands_alone_when_it_has_to() {
        let mut limits = Limits::default();
        let text = [A, Stroke::SPACE, B];
        let space = Stroke::SPACE.key;
        let alone = [vec![4], vec![], vec![space], vec![], vec![5], vec![]];
        assert_eq!(sent(&text, &limits), alone);
        limits.space_gap = Duration::ZERO;
        assert_eq!(
            sent(&text, &limits),
            [vec![4], vec![space], vec![5], vec![]]
        );
        // Soon after a change of keyboard, it still waits.
        let changed = [Stroke::SWITCH, A, Stroke::SPACE];
        let frames = frames(&changed, &limits);
        let at = frames.iter().position(|f| f.down == [space]).unwrap();
        let switched = frames.iter().position(|f| f.down.is_empty()).unwrap();
        let waited = time_for(&frames[switched + 1..=at]);
        assert!(waited >= limits.switch_to_space, "{waited:?}");
    }
}
