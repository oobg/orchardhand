//! Who may do what. Today everyone who can connect may do everything; login,
//! pairing codes, permissions and pausing replace [`EveryoneOnTheTailnet`].

use axum::http::{HeaderMap, StatusCode};

/// Whoever sent a request, as established by [`Access::identify`].
#[derive(Debug, Clone, PartialEq)]
pub struct Caller(pub String);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Need {
    /// See what is on the iPhone.
    Look,
    /// Change something on the iPhone.
    Act,
}

pub trait Access: Send + Sync + 'static {
    /// Runs before any MCP message is read. This is where a token is checked.
    fn identify(&self, headers: &HeaderMap) -> Result<Caller, StatusCode>;

    /// Runs when a request reaches the front of the queue and again right before
    /// the iPhone is used, so pausing or revoking also stops waiting requests.
    /// The error is shown to the agent.
    fn permit(&self, caller: &Caller, need: Need) -> Result<(), String>;
}

pub struct EveryoneOnTheTailnet;

impl Access for EveryoneOnTheTailnet {
    fn identify(&self, _: &HeaderMap) -> Result<Caller, StatusCode> {
        Ok(Caller("tailnet".into()))
    }

    fn permit(&self, _: &Caller, _: Need) -> Result<(), String> {
        Ok(())
    }
}
