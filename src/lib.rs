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
        if !crate::aloud::is_quiet() {
            let _ = writeln!(std::io::stdout(), $($what)*);
        }
    }};
}

/// Like `eprintln!`, in the same way.
macro_rules! complain {
    ($($what:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($what)*);
    }};
}

#[cfg(test)]
#[macro_use]
#[path = "../tests/common/wait.rs"]
mod wait;

#[cfg(all(test, unix))]
#[path = "../tests/common/program.rs"]
mod program;

mod aloud;
pub mod app_link;
pub mod bounded;
pub mod check;
pub mod cli;
pub mod control;
pub mod developer_image;
pub mod developer_mode;
pub mod elements;
mod ending;
pub mod fake;
mod guide;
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
pub mod plain;
pub mod proxy;
pub mod risk;
pub mod runner;
pub mod serve;
pub mod steps;
mod tunnel_tls;
pub mod vault;

/// For threads that talk to the iPhone, whose futures are large.
pub const STACK_SIZE: usize = 8 * 1024 * 1024;
