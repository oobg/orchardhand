//! What each agent did, so that it can make a draft of a preset from its task. Every agent
//! has its own steps, and only the last one that sent an input has any.

use std::collections::{HashMap, HashSet};

use super::{Access, CLOSED, Hands, Kept, Move, Order, Run, Steps, check_protected};
use crate::{
    cli::{
        answer::{Keyboard, Press},
        steps::{IN_BATCH, SWIPED, Trail},
    },
    control::{self, BatchReport, Front, Outcome, Reason, Report, keys::Layout},
    serve::access::Caller,
};

const HOW: &str = "Begin a task with iphone_open_app, tap by name or with pick, one step in each \
                   request, and make the draft right after the task. The steps are forgotten when \
                   the user takes control or somebody else uses the iPhone";

struct Task {
    /// How often the owner had taken control when it began.
    takes: u64,
    steps: Steps,
}

/// By connection.
#[derive(Default)]
pub(super) struct Tasks(HashMap<String, Task>);

impl Tasks {
    /// Somebody else used the iPhone, so no task goes on.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The same for all but this agent.
    pub fn only(&mut self, connection: &str) {
        self.0.retain(|id, _| id == connection);
    }

    fn of(&self, caller: &Caller, takes: u64) -> Option<&Steps> {
        let task = self.0.get(&caller.connection);
        task.filter(|task| task.takes == takes)
            .map(|task| &task.steps)
    }

    /// Right before an input.
    pub fn begin(
        &mut self,
        access: &dyn Access,
        caller: &Caller,
        takes: u64,
        front: &Front,
    ) -> Steps {
        if self.of(caller, takes).is_none() {
            let known: HashSet<_> = self.0.keys().cloned().collect();
            for gone in access.ended(&known) {
                self.0.remove(&gone);
            }
            let steps = Steps::default();
            self.0
                .insert(caller.connection.clone(), Task { takes, steps });
        }
        let steps = self.0[&caller.connection].steps.clone();
        steps.note(|trail| {
            trail.begins();
            trail.aims(app_of(front), None);
        });
        steps
    }
}

pub(super) fn app_of(front: &Front) -> Option<String> {
    match front {
        Front::App(id) => Some(id.clone()),
        _ => None,
    }
}

/// How an input ended. `opened` is the app that it opened.
pub(super) fn ended(trail: &mut Trail, order: &Order, report: &Report, opened: Option<String>) {
    if !trail.ends() || report.outcome == Outcome::NotSent {
        return;
    }
    let is_sent = report.outcome == Outcome::Sent && !report.is_partial();
    // It leads to a screen that opening the app alone does not.
    if let Order::Open { link: Some(_), .. } = order {
        return trail.forget();
    }
    if let Order::Open { .. } = order {
        // With a reason, it is not certain that the app is in front.
        return trail.opened(opened.filter(|_| is_sent && report.reason.is_none()));
    }
    if !is_sent {
        return trail.unclear();
    }
    match order {
        Order::TapNamed { press, .. } | Order::Pick { press, .. } => trail.tapped(match press {
            control::Press::Once => Press::Once,
            control::Press::Twice => Press::Twice,
            control::Press::Long(time) => Press::Seconds(time.as_secs_f64()),
        }),
        Order::Type { keyboard, .. } => trail.typed(Some(named(*keyboard))),
        Order::TypeRead { keyboard, .. } => trail.typed(keyboard.map(named)),
        Order::Tap { .. } => trail.other("it tapped a point. Tap by name or with pick instead"),
        Order::Scroll { .. } | Order::ScrollRead { .. } => trail.other(SWIPED),
        // A new kind of input may not go missing without a word.
        _ => trail.other("a preset cannot do this"),
    }
}

fn named(keyboard: Layout) -> Keyboard {
    match keyboard {
        Layout::Korean => Keyboard::Korean,
        Layout::English => Keyboard::English,
    }
}

/// The same for a batch. `last` is how it ended.
pub(super) fn batch_ended(trail: &mut Trail, steps: &[Move], report: &BatchReport, last: Outcome) {
    if !trail.ends() {
        return;
    }
    let is_done = |i: usize| {
        let step = report.done.get(i);
        step.is_some_and(|step| step.reason != Some(Reason::LeftOut))
    };
    // What earlier rounds did is in none of the reports when the last one was cut short.
    if !report.rounds.is_empty() {
        trail.other(IN_BATCH);
    }
    for (i, step) in steps.iter().enumerate().filter(|(i, _)| is_done(*i)) {
        match step {
            // Whether it is in front was not said for each step.
            Move::Open(_) | Move::Follow(..) => trail.forget(),
            Move::Home => trail.left(),
            Move::Back => trail.elsewhere(),
            Move::Scroll(_) => trail.other(SWIPED),
            Move::WaitFor { .. } | Move::WaitForNamed { .. } | Move::Pause(_) | Move::Picture => {}
            // A preset cannot say when its steps are done.
            Move::If { then, other, .. } if (i + 1..=i + then + other).any(is_done) => {
                trail.other(IN_BATCH);
            }
            Move::Until { body, .. } if (i + 1..=i + body).any(is_done) => trail.other(IN_BATCH),
            Move::If { .. } | Move::Until { .. } | Move::Wrong => {}
            Move::Tap { .. } | Move::TapNamed { .. } | Move::Type { .. } => trail.other(IN_BATCH),
        }
    }
    if last == Outcome::Unknown {
        trail.unclear();
    }
}

impl Hands<'_> {
    /// The steps of this agent, unless the owner protects the app by now.
    pub(super) fn draft(&self, run: &Run<'_>) -> Result<Kept, String> {
        let none = Steps::default();
        let steps = self.tasks.of(run.caller, run.takes).unwrap_or(&none);
        if let Some(app) = steps.app() {
            check_protected(&**self.access, std::slice::from_ref(&app)).map_err(|_| {
                let why = match self.access.is_closed(&app) {
                    true => CLOSED,
                    false => "blocked: the user protects the app of these steps",
                };
                why.to_owned()
            })?;
            run.apps.borrow_mut().push(app);
        }
        steps.kept_so_far(HOW)
    }
}
