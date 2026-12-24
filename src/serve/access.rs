//! Who may do what, checked for every request and again while it runs.

use super::{
    journal::{self, Kind},
    state::Store,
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
    /// pausing and disconnecting stop it.
    fn permit(&self, caller: &Caller, need: Need) -> Result<(), String>;

    fn is_protected(&self, bundle_id: &str) -> Result<bool, String>;

    /// Whether the owner accepts inputs that rely on a capture alone, while the
    /// iPhone does not say which app is in front.
    fn trusts_captures(&self) -> Result<bool, String>;

    /// How often the owner paused all agents, and whether they are paused now.
    fn pauses(&self) -> Result<(u64, bool), String>;

    fn record(&self, caller: &Caller, action: &str, result: &str);
}

impl Access for Store {
    fn permit(&self, caller: &Caller, need: Need) -> Result<(), String> {
        let state = self.read().map_err(|_| REFUSED)?;
        let now = self.now();
        let connection = state
            .connections
            .get(&caller.connection)
            .filter(|c| c.is_live(now))
            .ok_or("the user disconnected this agent")?;
        if state.is_paused() {
            return Err(
                "the user paused all agents. Only the user can resume, on the \
                        computer that runs ohand"
                    .into(),
            );
        }
        let allowed = match need {
            Need::Look => connection.rights.read,
            Need::Act => connection.rights.control,
        };
        if allowed {
            Ok(())
        } else {
            Err("the user did not give this agent that permission".into())
        }
    }

    fn is_protected(&self, bundle_id: &str) -> Result<bool, String> {
        let state = self.read().map_err(|_| REFUSED)?;
        Ok(state
            .protected
            .iter()
            .any(|id| id.eq_ignore_ascii_case(bundle_id)))
    }

    fn trusts_captures(&self) -> Result<bool, String> {
        Ok(self.read().map_err(|_| REFUSED)?.trust_captures)
    }

    fn pauses(&self) -> Result<(u64, bool), String> {
        let state = self.read().map_err(|_| REFUSED)?;
        Ok((state.pauses, state.is_paused()))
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

/// The reason is for the owner's terminal, not for an agent.
const REFUSED: &str = "ohand cannot read its settings, so it refuses everything";
