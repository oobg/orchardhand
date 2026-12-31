//! When a whole picture of the video may be asked for.
//!
//! The iPhone redraws the screen in larger frames for almost two seconds after such a
//! request, and nobody can tell meanwhile whether anything changed. An input would have
//! to wait for that. So a request waits until no input needs to know.

use std::time::Duration;

use tokio::time::Instant;

/// After an input, the frames may have to tell for this long whether it changed
/// anything, longer than [`crate::control::Limits::change`].
const TELLS: Duration = Duration::from_millis(1500);
/// The same while a finger or key is down.
const HELD: Duration = Duration::from_secs(10);
/// The next step of the same work comes sooner than this.
const GAP: Duration = Duration::from_millis(500);
/// Work without a break may be this long before the owner gets to see it anyway.
const LONGEST: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
pub struct Quiet {
    /// From when on no input needs to know what it changed.
    told: Instant,
    /// Since when there was no break in the work.
    began: Instant,
    /// When the break after the last work begins. `None` while there is some.
    rests: Option<Instant>,
    /// During a named tap, the decoder may need its first frame before contact.
    reference_until: Option<Instant>,
}

impl Quiet {
    pub fn new(now: Instant) -> Self {
        Self {
            told: now,
            began: now,
            rests: Some(now),
            reference_until: None,
        }
    }

    /// Something goes down, or up.
    pub fn acts(&mut self, is_down: bool, now: Instant) {
        self.reference_until = None;
        self.told = now + if is_down { HELD } else { TELLS };
    }

    /// Something was asked of the iPhone, or that is over.
    pub fn works(&mut self, is_busy: bool, now: Instant) {
        self.reference_until = None;
        if !is_busy {
            self.rests = Some(now + GAP);
        } else if self.rests.take().is_some_and(|at| now >= at) {
            self.began = now;
        }
    }

    pub fn prepare_reference(&mut self, until: Instant) {
        self.reference_until = Some(until);
    }

    // A lost decoder chain cannot provide a launch reference. Recovery
    // may run during preparation, never over a down or its feedback.
    pub fn may_recover(&self, now: Instant) -> bool {
        now >= self.told
    }

    pub fn may_ask(&self, now: Instant) -> bool {
        let rests = self.rests.is_some_and(|at| now >= at);
        let preparing = self.reference_until.is_some_and(|until| now < until);
        self.may_recover(now) && (preparing || rests || now >= self.began + LONGEST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOMENT: Duration = Duration::from_millis(1);

    #[test]
    fn preparing_a_reference_never_overrides_an_input_or_outlives_the_tap() {
        let now = Instant::now();
        let mut quiet = Quiet::new(now);
        quiet.works(true, now);
        quiet.prepare_reference(now + GAP);
        assert!(quiet.may_ask(now));
        assert!(!quiet.may_ask(now + GAP));
        quiet.acts(true, now);
        quiet.prepare_reference(now + LONGEST);
        assert!(!quiet.may_ask(now + MOMENT));
        quiet.acts(false, now + MOMENT);
        quiet.prepare_reference(now + LONGEST);
        assert!(!quiet.may_ask(now + TELLS));
        quiet.works(false, now + TELLS);
        assert!(!quiet.may_ask(now + TELLS + MOMENT));
    }

    #[test]
    fn nothing_is_asked_while_there_is_work() {
        let start = Instant::now();
        let mut quiet = Quiet::new(start);
        assert!(quiet.may_ask(start));
        quiet.works(true, start);
        assert!(!quiet.may_ask(start + Duration::from_secs(2)));
        // One step after the other.
        let mut now = start;
        for _ in 0..4 {
            now += Duration::from_secs(1);
            quiet.works(false, now);
            assert!(!quiet.may_ask(now + GAP - MOMENT));
            now += GAP - MOMENT;
            quiet.works(true, now);
        }
        quiet.works(false, now);
        assert!(!quiet.may_ask(now));
        assert!(quiet.may_ask(now + GAP));
    }

    #[test]
    fn work_without_a_break_hides_the_screen_only_for_a_while() {
        let start = Instant::now();
        let mut quiet = Quiet::new(start);
        quiet.works(true, start);
        assert!(!quiet.may_ask(start + LONGEST - MOMENT));
        assert!(quiet.may_ask(start + LONGEST));
        // But never right after an input, or while something is down.
        let now = start + LONGEST;
        quiet.acts(true, now);
        assert!(!quiet.may_ask(now + TELLS));
        quiet.acts(false, now + TELLS);
        assert!(!quiet.may_ask(now + TELLS));
        assert!(quiet.may_ask(now + TELLS + TELLS));
        // A break makes the next work count from its own beginning.
        let now = now + Duration::from_secs(5);
        quiet.works(false, now);
        quiet.works(true, now + GAP);
        assert!(!quiet.may_ask(now + GAP + LONGEST - MOMENT));
    }

    #[test]
    fn an_input_keeps_it_waiting_after_the_work_is_over() {
        let start = Instant::now();
        let mut quiet = Quiet::new(start);
        quiet.works(true, start);
        quiet.acts(false, start);
        quiet.works(false, start);
        assert!(!quiet.may_ask(start + TELLS - MOMENT));
        assert!(quiet.may_ask(start + TELLS));
    }
}
