//! Control a real iPhone from Windows, Linux or macOS.
//!
//! Everything above this layer talks to [`phone::Phone`], never to a backend.
//! Policy that must hold for every agent (authentication, protected apps,
//! pause) belongs above that trait, so it applies to both backends.

pub mod check;
pub mod cli;
pub mod control;
pub mod developer_image;
pub mod fake;
mod image_restore;
pub mod launch;
mod media;
pub mod native;
pub mod phone;
pub mod proxy;
pub mod runner;
pub mod serve;

/// For threads that talk to the iPhone, whose futures are large.
pub const STACK_SIZE: usize = 8 * 1024 * 1024;
