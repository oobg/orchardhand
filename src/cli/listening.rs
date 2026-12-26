//! Whether the owner listens to the screen instead of looking at it. Then `--plain` and
//! `--speak` need not be typed every time.
//!
//! This says something about a person. So it is only shown to and changed by somebody at a
//! terminal, and it is in no event, no history and no answer for a program or an agent.
//! Whatever does not run in a terminal works as if nobody had said anything.

use std::{fs, io::IsTerminal, path::Path};

use clap::Subcommand;
use serde::{Deserialize, Serialize};

use super::{Command, saved, setup::words::Line, speak::Program, terminal::Terminal};
use crate::phone::{Error, Result};

const FILE: &str = "listening.json";

#[derive(Serialize, Deserialize)]
struct Saved {
    listens: bool,
}

#[derive(Subcommand)]
pub enum ListeningAction {
    /// You listen: no columns, and what can speak does so without --speak
    On,
    /// As usual again
    Off,
}

/// `None` when they never said.
pub fn said(dir: &Path) -> Option<bool> {
    let saved = fs::read(dir.join(FILE)).ok()?;
    let saved: Saved = serde_json::from_slice(&saved).ok()?;
    Some(saved.listens)
}

pub fn save(dir: &Path, listens: bool) -> Result<()> {
    saved::replace(&dir.join(FILE), &Saved { listens })
}

/// Whether this process has to do without columns and may speak, because of what the owner
/// said. Never for a program.
pub fn is_default(dir: &Path) -> bool {
    is_at_terminal() && said(dir) == Some(true)
}

fn is_at_terminal() -> bool {
    let (input, out, errors) = (std::io::stdin(), std::io::stdout(), std::io::stderr());
    input.is_terminal() && out.is_terminal() && errors.is_terminal()
}

pub(super) fn show_or_change(dir: &Path, action: Option<&ListeningAction>) -> Result<()> {
    if !is_at_terminal() {
        return Err(Error::Invalid(
            "only the owner sees and changes this, at a terminal".into(),
        ));
    }
    let listens = match action {
        Some(action) => {
            let listens = matches!(action, ListeningAction::On);
            save(dir, listens)?;
            listens
        }
        None => said(dir) == Some(true),
    };
    let line = if listens {
        Line::Listens
    } else {
        Line::DoesNotListen
    };
    Terminal::of_a_command().say(&line.into());
    Ok(())
}

/// Adds `--speak` for whoever listens, to the commands that have it. What was typed counts
/// more.
pub(super) fn speak_if_wanted(command: &mut Command, dir: &Path) {
    let speaks = match command {
        Command::Events {
            json: false,
            speak: None,
            no_speak: false,
        }
        | Command::Screen {
            summary: Some(_),
            speak: false,
            no_speak: false,
            ..
        } => is_default(dir),
        _ => false,
    };
    if !speaks {
        return;
    }
    // Nobody asked for it this time, so the command works without it too.
    if let Err(e) = Program::find() {
        eprintln!("warning: {e}");
        return;
    }
    match command {
        Command::Events { speak, .. } => *speak = Some(None),
        Command::Screen { speak, .. } => *speak = true,
        _ => {}
    }
}
