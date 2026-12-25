//! What the owner hears while an iPhone is being paired, wherever the key is made.

use std::{
    cell::{Cell, RefCell},
    future::pending,
    time::Duration,
};

use tokio::{sync::Notify, time::sleep};

use super::{
    FIRST_PAUSE, TICK,
    words::{Line, Words},
};
use crate::{
    pair::{self, Event},
    phone::Result,
};

/// So often digits are said although nobody typed the ones before.
const UNUSED: u32 = 3;
/// What to say while no iPhone comes to pair, and how long after the line before.
const HINTS: [(Duration, Line); 3] = [
    (Duration::from_secs(60), Line::OtherWifi),
    (Duration::from_secs(30), Line::DeveloperModeFirst),
    (Duration::from_secs(90), Line::DeveloperModeMissing),
];
/// The same for each Return, because then something is not there.
const ON_RETURN: [Line; 3] = [
    Line::DeveloperModeFirst,
    Line::DeveloperModeMissing,
    Line::OtherWifi,
];

pub struct Telling<'a> {
    say: &'a dyn Fn(&Words),
    /// What the owner should do now. Return says it again.
    now: &'a RefCell<Vec<Words>>,
    is_there: bool,
    has_pairings: bool,
    /// Lets go of an iPhone that has no digits yet.
    pub leave: Notify,
    was_shown: Cell<bool>,
    /// How many of [`ON_RETURN`] were said.
    helped: Cell<usize>,
    /// The owner heard that the cable helps, so it is looked for at once.
    cable: Notify,
    is_here: Cell<bool>,
    /// Since somebody typed digits. Some devices come and go all the time.
    unused: Cell<u32>,
    stopped: RefCell<Vec<Line>>,
}

impl<'a> Telling<'a> {
    /// `has_pairings`: the iPhone may know this computer from before.
    pub fn new(
        say: &'a dyn Fn(&Words),
        now: &'a RefCell<Vec<Words>>,
        is_there: bool,
        has_pairings: bool,
    ) -> Self {
        Self {
            say,
            now,
            is_there,
            has_pairings,
            leave: Notify::new(),
            was_shown: Cell::new(false),
            helped: Cell::new(0),
            cable: Notify::new(),
            is_here: Cell::new(false),
            unused: Cell::new(0),
            stopped: RefCell::default(),
        }
    }

    /// Says it, unless it was the last thing to do anyway.
    fn ask(&self, what: Words) {
        if *self.now.borrow() != [what.clone()] {
            (self.say)(&what);
            self.now.replace(vec![what]);
        }
    }

    fn typed(&self) {
        self.unused.set(0);
        self.stopped.borrow_mut().clear();
    }

    fn stop(&self, line: Line) {
        if self.stopped.borrow().contains(&line) {
            self.now.replace(vec![line.into()]);
        } else {
            self.ask(line.into());
        }
        self.stopped.borrow_mut().push(line);
    }

    pub fn tell(&self, event: Event) {
        match event {
            Event::Listening => {
                let mut how = vec![Line::SameWifi, Line::OpenMenu, Line::Choose];
                // The iPhone knows this computer by the same name.
                if self.has_pairings {
                    how.push(Line::PairedBefore);
                }
                how.push(Line::PasscodeOnIphone);
                let how: Vec<_> = how.into_iter().map(Words::from).collect();
                how.iter().for_each(|words| (self.say)(words));
                if self.is_there {
                    (self.say)(&Line::NotThere.into());
                }
                self.now.replace(how);
            }
            Event::Code(code) => self.digits(&code),
            Event::Came => {
                self.is_here.set(true);
                self.stop(match self.is_there {
                    true => Line::Came,
                    false => Line::CameAlone,
                });
            }
            // The next digits say so.
            Event::Again => {}
            Event::WrongCode => {
                self.typed();
                self.ask(Line::WrongDigits.into());
            }
            Event::WrongCodes(pause) => {
                self.typed();
                let seconds = pause.as_secs().to_string();
                self.ask(Words::with(Line::ThreeWrong, seconds));
            }
            Event::GoesOn => self.ask(Line::ChooseAgain.into()),
            Event::TooOld => self.ask(Line::DigitsTooOld.into()),
            Event::Ended => self.stop(Line::Cancelled),
            // An iPhone may only have a look at first, and then nothing went wrong.
            Event::NotStarted | Event::CannotStart(_) if !self.is_here.replace(false) => {}
            Event::NotStarted | Event::CannotStart(_) => self.stop(Line::NotStarted),
        }
    }

    fn digits(&self, code: &str) {
        self.is_here.set(false);
        // The commas make a screen reader rest after each digit.
        let digits = pair::spread(code, ", ");
        let line = match self.was_shown.replace(true) {
            true => Line::DigitsChanged,
            false if self.is_there => Line::Digits,
            false => Line::DigitsAlone,
        };
        self.unused.set(self.unused.get() + 1);
        match self.unused.get() {
            // Without a terminal, there is no Return.
            n if n <= UNUSED || !self.is_there => (self.say)(&Words::with(line, &digits)),
            n if n == UNUSED + 1 => (self.say)(&Line::DigitsOnReturn.into()),
            _ => {}
        }
        self.now
            .replace(vec![Words::with(Line::DigitsAgain, digits)]);
    }

    /// Whoever is there may not be the owner's iPhone. `false` when nobody is there who
    /// has no digits yet.
    pub fn let_go(&self) -> bool {
        if !self.is_here.replace(false) {
            return false;
        }
        // Kept until it is heard, because whoever listens may be busy for a moment.
        self.leave.notify_one();
        self.stopped.borrow_mut().retain(|line| *line != Line::Came);
        self.ask(Line::LetGo.into());
        true
    }

    /// For a Return before any digits: says what helps next, without waiting for its time.
    pub fn help(&self, once: &dyn Fn(Line)) {
        if self.was_shown.get() || self.is_here.get() {
            return;
        }
        if let Some(line) = ON_RETURN.get(self.helped.get()) {
            self.helped.set(self.helped.get() + 1);
            once(*line);
            if *line == Line::DeveloperModeMissing {
                self.cable.notify_one();
            }
        }
    }

    /// While no iPhone came that got a code. Never ends. `once` says a line that was not
    /// said yet, and `show` asks an iPhone on the cable to show Developer Mode.
    pub async fn give_hints(
        &self,
        once: &dyn Fn(Line),
        show: impl AsyncFn(&dyn Fn()) -> Option<Result<()>>,
    ) {
        for (after, line) in HINTS {
            tokio::select! {
                () = sleep(after) => {}
                () = self.cable.notified() => break,
            }
            // Its owner may be typing its passcode.
            while self.is_here.get() {
                sleep(TICK).await;
            }
            // Whoever got a code has found the way.
            if self.was_shown.get() {
                pending::<()>().await;
            }
            once(line);
        }
        let trust = || once(Line::Trust);
        while !self.was_shown.get() {
            if self.is_here.get() {
                sleep(TICK).await;
                continue;
            }
            match show(&trust).await {
                Some(Ok(())) => {
                    once(Line::Shown);
                    break;
                }
                Some(Err(_)) => {
                    once(Line::CableAgain);
                    sleep(FIRST_PAUSE).await;
                }
                None => sleep(TICK).await,
            }
        }
        pending().await
    }
}
