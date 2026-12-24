//! What every way of controlling an iPhone has in common.

use std::fmt;

/// Opens a connection to one iPhone.
#[allow(async_fn_in_trait)] // used generically inside this crate, never as `dyn`
pub trait Reach {
    type Phone: Phone;
    /// Must not tap, type or change what is on screen.
    async fn reach(&self) -> Result<Self::Phone>;
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot reach the iPhone: {0}")]
    Connect(String),
    #[error("the iPhone refused the request: {0}")]
    Device(String),
    #[error("{0} is not supported by the {1} backend")]
    Unsupported(&'static str, &'static str),
    #[error("{0}")]
    Invalid(String),
    /// Only actions return this. Every other error promises that the action
    /// never left this computer, so trying again cannot do it twice.
    #[error("the iPhone may or may not have done this: {0}")]
    Uncertain(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// A position as a fraction of the screen: (0, 0) is the top left corner and
/// (1, 1) the bottom right. Backends use different units, so callers never see them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    x: f64,
    y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Result<Self> {
        if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            Ok(Self { x, y })
        } else {
            Err(Error::Invalid(format!(
                "({x}, {y}) is off screen; use fractions from 0 to 1"
            )))
        }
    }

    pub fn x(self) -> f64 {
        self.x
    }

    pub fn y(self) -> f64 {
        self.y
    }
}

/// One thing on screen that a person could name.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: String,
    pub label: String,
    pub center: Point,
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:.3} {:.3} {} {:?}",
            self.center.x, self.center.y, self.kind, self.label
        )
    }
}

/// From `tap` down these are actions. Once any part of an action may have reached
/// the iPhone, its errors must be [`Error::Uncertain`]. Nothing here retries.
///
/// The server drops a running call at any `await` when the user pauses. Input
/// that is held down at that moment must still be released.
#[allow(async_fn_in_trait)] // used generically inside this crate, never as `dyn`
pub trait Phone {
    /// One line that says the iPhone can be controlled right now.
    async fn status(&mut self) -> Result<String>;
    /// The bundle ID of the app in front; the home and lock screens count as
    /// `com.apple.springboard`. Must be an error when this is not certain, for
    /// example while another app covers part of the screen: the server then
    /// refuses to look or act, because the app could be one the user protects.
    async fn front_app(&mut self) -> Result<String> {
        Err(Error::Invalid(
            "this backend cannot tell which app is in front".into(),
        ))
    }
    /// The visible screen as text.
    async fn read(&mut self) -> Result<Vec<Node>>;
    /// The screen as a PNG.
    async fn screenshot(&mut self) -> Result<Vec<u8>>;
    async fn tap(&mut self, at: Point) -> Result<()>;
    /// Bring an app to the front by its bundle ID.
    async fn open(&mut self, bundle_id: &str) -> Result<()>;
    /// Turn the screen off. Only the owner can unlock it again.
    async fn lock(&mut self) -> Result<()>;
    /// Put text into whichever field has the keyboard. The native backend
    /// pastes, which replaces the clipboard.
    async fn type_text(&mut self, text: &str) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_must_be_on_screen() {
        assert!(Point::new(0.0, 1.0).is_ok());
        for (x, y) in [(-0.1, 0.5), (0.5, 1.1), (f64::NAN, 0.5), (200.0, 300.0)] {
            assert!(Point::new(x, y).is_err(), "({x}, {y})");
        }
    }
}
