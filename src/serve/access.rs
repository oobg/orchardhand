//! Who may do what, checked for every request and again while it runs.

use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};

use super::{
    handover,
    journal::{self, Kind},
    state::{State, Store},
};
use crate::{
    app_link::{self, Allowed, Refused},
    cli::logins::{Agent, screens},
};

/// The connection a request belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    pub connection: String,
    pub app: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Need {
    /// See what is on the iPhone.
    Look,
    /// Change something on the iPhone.
    Act,
}

/// Errors are shown to the agent.
pub trait Access: Send + Sync + 'static {
    /// Asked before a request starts and all the time while it runs, so that
    /// taking control and disconnecting stop it.
    fn permit(&self, caller: &Caller, need: Need) -> Result<(), String>;

    /// The last question before an input, about all rules at one moment. `takes` is from
    /// when it was asked for, and `kept_out` are the apps that it leaves alone.
    fn may_begin(
        &self,
        caller: &Caller,
        needs: &[Need],
        takes: u64,
        kept_out: Option<&[String]>,
    ) -> Result<(), String>;

    fn is_protected(&self, bundle_id: &str) -> Result<bool, String>;

    /// Whether agents may open it. For a protected app that is all they may do.
    fn may_open(&self, bundle_id: &str) -> Result<bool, String> {
        self.is_protected(bundle_id)
            .map(|is_protected| !is_protected)
    }

    /// The bundle IDs of all protected apps.
    fn protected(&self) -> Result<Vec<String>, String>;

    /// The links that the owner allows, each for one app.
    fn links(&self) -> Result<BTreeSet<Allowed>, Refused> {
        Ok(BTreeSet::new())
    }

    /// The apps that this agent may not use, because somebody else logged in to them.
    fn closed_to(&self, _caller: &Caller) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// Whether it is protected only because of that. See [`Theirs`].
    fn is_closed(&self, _bundle_id: &str) -> bool {
        false
    }

    /// How often the owner took control, and whether the owner has it now.
    fn takes(&self) -> Result<(u64, bool), String>;

    /// Whether the owner gave this connection that permission, whoever has control now.
    fn may(&self, _caller: &Caller, _need: Need) -> bool {
        false
    }

    /// When this connection was made, in seconds since 1970. `None` when there is none.
    fn since(&self, _connection: &str) -> Option<u64> {
        None
    }

    /// Which of these connections have ended for good.
    fn ended(&self, _connections: &HashSet<String>) -> Vec<String> {
        Vec::new()
    }

    /// Everything from before this take has stopped. `released`: the iPhone
    /// confirmed that nothing is held down.
    fn let_go(&self, take: u64, released: bool);

    /// Right before an input, for the case that this process is killed meanwhile.
    /// `true` when [`Access::input_ended`] has to follow.
    fn input_begins(&self) -> bool {
        false
    }

    /// Nothing of the input is held down any more.
    fn input_ended(&self) {}

    fn record(&self, caller: &Caller, action: &str, result: &str);
}

/// The rules for one agent. An app that somebody else logged in to is a protected one for it,
/// so whatever keeps those apart keeps this apart too.
pub struct Theirs {
    all: Arc<dyn Access>,
    caller: Caller,
}

impl Theirs {
    pub fn of(all: Arc<dyn Access>, caller: &Caller) -> Self {
        let caller = caller.clone();
        Self { all, caller }
    }

    fn closed(&self) -> Result<Vec<String>, String> {
        self.all.closed_to(&self.caller)
    }

    fn has(&self, bundle_id: &str) -> Result<bool, String> {
        let closed = self.closed()?;
        Ok(closed.iter().any(|app| app.eq_ignore_ascii_case(bundle_id)))
    }
}

impl Access for Theirs {
    fn permit(&self, caller: &Caller, need: Need) -> Result<(), String> {
        self.all.permit(caller, need)
    }

    fn may_begin(
        &self,
        caller: &Caller,
        needs: &[Need],
        takes: u64,
        kept_out: Option<&[String]>,
    ) -> Result<(), String> {
        self.all.may_begin(caller, needs, takes, kept_out)?;
        check_kept_out(&self.closed()?, kept_out)
    }

    fn is_protected(&self, bundle_id: &str) -> Result<bool, String> {
        Ok(self.all.is_protected(bundle_id)? || self.has(bundle_id)?)
    }

    fn may_open(&self, bundle_id: &str) -> Result<bool, String> {
        Ok(self.all.may_open(bundle_id)? && !self.has(bundle_id)?)
    }

    fn protected(&self) -> Result<Vec<String>, String> {
        let mut apps = self.all.protected()?;
        apps.extend(self.closed()?);
        Ok(apps)
    }

    fn links(&self) -> Result<BTreeSet<Allowed>, Refused> {
        self.all.links()
    }

    fn closed_to(&self, caller: &Caller) -> Result<Vec<String>, String> {
        self.all.closed_to(caller)
    }

    fn is_closed(&self, bundle_id: &str) -> bool {
        self.all.is_protected(bundle_id) == Ok(false) && self.has(bundle_id) == Ok(true)
    }

    fn takes(&self) -> Result<(u64, bool), String> {
        self.all.takes()
    }

    fn may(&self, caller: &Caller, need: Need) -> bool {
        self.all.may(caller, need)
    }

    fn since(&self, connection: &str) -> Option<u64> {
        self.all.since(connection)
    }

    fn ended(&self, connections: &HashSet<String>) -> Vec<String> {
        self.all.ended(connections)
    }

    fn let_go(&self, take: u64, released: bool) {
        self.all.let_go(take, released);
    }

    fn input_begins(&self) -> bool {
        self.all.input_begins()
    }

    fn input_ended(&self) {
        self.all.input_ended();
    }

    fn record(&self, caller: &Caller, action: &str, result: &str) {
        self.all.record(caller, action, result);
    }
}

impl Access for Store {
    fn permit(&self, caller: &Caller, need: Need) -> Result<(), String> {
        let state = self.read().map_err(|_| REFUSED)?;
        permits(&state, self.now(), caller, need)
    }

    fn may_begin(
        &self,
        caller: &Caller,
        needs: &[Need],
        takes: u64,
        kept_out: Option<&[String]>,
    ) -> Result<(), String> {
        let state = self.read().map_err(|_| REFUSED)?;
        if state.is_taken() || state.takes() != takes {
            return Err(TAKEN.into());
        }
        let now = self.now();
        for need in needs {
            permits(&state, now, caller, *need)?;
        }
        check_kept_out(&state.protected, kept_out)
    }

    fn may(&self, caller: &Caller, need: Need) -> bool {
        let rights = self.read().ok().and_then(|state| {
            let connection = state.connections.get(&caller.connection)?;
            connection.is_live(self.now()).then_some(connection.rights)
        });
        rights.is_some_and(|rights| match need {
            Need::Look => rights.read,
            Need::Act => rights.control,
        })
    }

    fn since(&self, connection: &str) -> Option<u64> {
        let state = self.read().ok()?;
        state.connections.get(connection).map(|c| c.created)
    }

    fn is_protected(&self, bundle_id: &str) -> Result<bool, String> {
        let state = self.read().map_err(|_| REFUSED)?;
        Ok(state.is_protected(bundle_id))
    }

    fn may_open(&self, bundle_id: &str) -> Result<bool, String> {
        let state = self.read().map_err(|_| REFUSED)?;
        Ok(state.may_open(bundle_id))
    }

    fn protected(&self) -> Result<Vec<String>, String> {
        let state = self.read().map_err(|_| REFUSED)?;
        Ok(state.protected.into_iter().collect())
    }

    fn links(&self) -> Result<BTreeSet<Allowed>, Refused> {
        app_link::saved::read(self.dir())
    }

    fn closed_to(&self, caller: &Caller) -> Result<Vec<String>, String> {
        let id = caller.connection.clone();
        let agent = self.since(&id).map(|since| Agent { id, since });
        screens::closed_to(self.dir(), agent.as_ref()).map_err(|_| REFUSED.into())
    }

    fn ended(&self, connections: &HashSet<String>) -> Vec<String> {
        let (Ok(state), now) = (self.read(), self.now()) else {
            return Vec::new();
        };
        let is_live = |id: &String| state.connections.get(id).is_some_and(|c| c.is_live(now));
        connections
            .iter()
            .filter(|id| !is_live(id))
            .cloned()
            .collect()
    }

    fn takes(&self) -> Result<(u64, bool), String> {
        let state = self.read().map_err(|_| REFUSED)?;
        Ok((state.takes(), state.is_taken()))
    }

    fn let_go(&self, take: u64, released: bool) {
        handover::answer(self, take, released);
    }

    fn input_begins(&self) -> bool {
        let is_new = !self.pretends && !handover::may_be_held(self.dir());
        if is_new {
            handover::mark_held(self.dir(), self.holder);
        }
        is_new
    }

    fn input_ended(&self) {
        handover::unmark_held(self.dir(), self.holder);
    }

    fn record(&self, caller: &Caller, action: &str, result: &str) {
        let kind = if result.starts_with("sent") || result.starts_with("unknown") {
            Kind::Action
        } else {
            Kind::Other
        };
        journal::write(self, kind, &caller.connection, &caller.app, action, result);
    }
}

fn permits(state: &State, now: u64, caller: &Caller, need: Need) -> Result<(), String> {
    let connection = state
        .connections
        .get(&caller.connection)
        .filter(|c| c.is_live(now))
        .ok_or(DISCONNECTED)?;
    if state.is_taken() {
        return Err(TAKEN.into());
    }
    let allowed = match need {
        Need::Look => connection.rights.read,
        Need::Act => connection.rights.control,
    };
    if allowed {
        Ok(())
    } else {
        Err(NO_PERMISSION.into())
    }
}

/// Refuses when the owner protected another app than those that are left alone.
pub fn check_kept_out<'a>(
    protected: impl IntoIterator<Item = &'a String>,
    kept_out: Option<&[String]>,
) -> Result<(), String> {
    match kept_out {
        Some(kept_out) if !protected.into_iter().all(|app| kept_out.contains(app)) => {
            Err(PROTECTED_ANOTHER.into())
        }
        _ => Ok(()),
    }
}

/// What [`check_kept_out`] says. It does not know which app is in use.
pub const PROTECTED_ANOTHER: &str = "the user protected another app meanwhile";

/// For whatever was waiting, running or asked for when the owner had control.
pub const TAKEN: &str = "the user took control of the iPhone, and only the user can return it. \
This request is over and is not sent later. Once you have control again, take a new screenshot and \
decide again";

pub const DISCONNECTED: &str = "the user disconnected this agent";
pub const NO_PERMISSION: &str = "the user did not give this agent that permission";
/// The reason is for the owner's terminal, not for an agent.
const REFUSED: &str = "ohand cannot read its settings, so it refuses everything";
