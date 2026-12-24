//! Control a real iPhone from Windows, Linux or macOS.
//!
//! The commands talk to [`phone::Phone`]. The MCP server in [`serve`] talks to
//! [`control`], which keeps one connection open. Policy that must hold for every
//! agent (login, protected apps, who has control) belongs in [`serve`].

/// Like `println!`, for a server that goes on when nobody reads what it says.
/// `println!` would panic, in the middle of a login for example.
macro_rules! say {
    ($($what:tt)*) => {{
        use std::io::Write as _;
        if !crate::IS_QUIET.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = writeln!(std::io::stdout(), $($what)*);
        }
    }};
}

/// While `ohand setup` talks with the owner, the server in the same process does not.
/// Its warnings still come.
static IS_QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Like `eprintln!`, in the same way.
macro_rules! complain {
    ($($what:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($what)*);
    }};
}

pub mod bounded;
pub mod check;
pub mod cli;
pub mod control;
pub mod developer_image;
pub mod developer_mode;
pub mod elements;
mod ending;
pub mod fake;
pub mod hooks;
pub mod identity;
mod image_restore;
pub mod launch;
mod media;
pub mod native;
mod native_page;
pub mod network;
pub mod notices;
pub mod pair;
pub mod phone;
pub mod proxy;
pub mod risk;
pub mod runner;
pub mod serve;
pub mod steps;
mod tunnel_tls;

/// For threads that talk to the iPhone, whose futures are large.
pub const STACK_SIZE: usize = 8 * 1024 * 1024;
