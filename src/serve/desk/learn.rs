//! What each agent did, so that it can make a draft of a preset from its task. Every agent
//! has its own steps, and only the last one that sent an input has any.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use super::{Access, CLOSED, Hands, Kept, Move, Order, Run, Steps, check_protected};
use crate::{
    cli::{
        answer::{Keyboard, Press},
        history::{self, Since},
        own,
        steps::{IN_BATCH, Repeated, SWIPED, Trail},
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

impl Task {
    /// It goes on no more, and still counts as done.
    fn end(self) {
        self.steps.note(Trail::forget);
    }
}

/// By connection.
#[derive(Default)]
pub(super) struct Tasks {
    now: HashMap<String, Task>,
    /// What each agent did several times. It stays when somebody else used the iPhone.
    repeated: HashMap<String, Repeated>,
    /// Where the presets are. `None` for a pretend iPhone.
    folder: Option<PathBuf>,
}

impl Tasks {
    pub fn in_folder(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            ..Self::default()
        }
    }

    /// What an agent hears when it did the same task several times.
    pub fn offer(&self, steps: &Steps) -> Option<String> {
        let has = |app: &str, lines: &[String]| {
            let folder = self.folder.as_ref();
            folder.is_some_and(|dir| own::has_revealed(dir, app, lines))
        };
        // It may have been turned off just now.
        steps.count_since(self.since());
        let count = steps.offers(has)?;
        Some(format!(
            "You did these same steps {count} times. If the task is over, iphone_draft_skill can \
             make a draft of them, which the user may accept as a preset"
        ))
    }

    pub(super) fn scope(&self, caller: &Caller, takes: u64) -> Option<u64> {
        crate::cli::times::scope(self.folder.as_deref(), &caller.connection, takes)
    }

    fn since(&self) -> Option<Since> {
        match &self.folder {
            Some(dir) => history::since(dir),
            None => Some(Since::ALWAYS),
        }
    }

    /// Somebody else used the iPhone, so no task goes on.
    pub fn clear(&mut self) {
        self.now.drain().for_each(|(_, task)| task.end());
    }

    /// The same for all but this agent.
    pub fn only(&mut self, connection: &str) {
        let others = self.now.extract_if(|id, _| id != connection);
        others.for_each(|(_, task)| task.end());
    }

    fn of(&self, caller: &Caller, takes: u64) -> Option<&Steps> {
        let task = self.now.get(&caller.connection);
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
            let known: HashSet<_> = self.repeated.keys().cloned().collect();
            for gone in access.ended(&known) {
                self.now.remove(&gone);
                self.repeated.remove(&gone);
            }
            let id = &caller.connection;
            let steps = Steps::counting(self.repeated.entry(id.clone()).or_default());
            if let Some(before) = self.now.insert(id.clone(), Task { takes, steps }) {
                before.end();
            }
        }
        let steps = self.now[&caller.connection].steps.clone();
        steps.count_since(self.since());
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
