//! Keeps the lists of the owner short: what nobody used for long leaves them, and a full
//! one takes nothing new. Nothing is removed for that, because the owner decides.

use std::path::Path;

use super::history;
use crate::phone::{Error, Result};

const DAY: u64 = 24 * 60 * 60;
const AWAY: u64 = 90 * DAY;
/// How many of the least used ones a message names.
const MOST_NAMED: usize = 3;

/// `unused` is in seconds, or `None` if nobody knows.
pub fn is_away(unused: Option<u64>) -> bool {
    unused.is_some_and(|unused| unused >= AWAY)
}

/// Says that there is more than a list shows. `what` is one of them, such as "preset".
pub fn hint(what: &str, count: usize) -> Option<String> {
    let were = match count {
        0 => return None,
        1 => format!("1 {what} was"),
        count => format!("{count} {what}s were"),
    };
    Some(format!(
        "{were} not used for 90 days and put away. `ohand {what} list --away` shows them."
    ))
}

/// One list, without what was put away.
pub struct Room {
    /// One of them, which is also the command.
    pub what: &'static str,
    pub most_for_app: usize,
    pub most: usize,
}

/// Something in the list.
pub struct Listed {
    pub name: String,
    /// `None` when it cannot be read.
    pub app: Option<String>,
    pub unused: Option<u64>,
}

impl Room {
    /// Whether one more for this app fits.
    pub fn check(&self, dir: &Path, app: &str, others: Vec<Listed>) -> Result<()> {
        let what = self.what;
        // What an agent proposes has the app in small letters.
        let is_same = |other: &&Listed| {
            let other = other.app.as_deref();
            other.is_some_and(|other| other.eq_ignore_ascii_case(app))
        };
        let for_app = others.iter().filter(is_same).count();
        let (count, full): (_, Vec<_>) = if for_app >= self.most_for_app {
            let full = others.iter().filter(is_same).collect();
            (format!("{for_app} {what}s for {app}"), full)
        } else if others.len() >= self.most {
            (format!("{} {what}s", others.len()), others.iter().collect())
        } else {
            return Ok(());
        };
        let known = full.into_iter();
        let mut known: Vec<_> = known
            .filter_map(|one| Some((one.unused?, &one.name)))
            .collect();
        known.sort_by(|a, b| b.cmp(a));
        let named = known.iter().take(MOST_NAMED).map(|(unused, name)| {
            let days = unused / DAY;
            format!("{name} ({days} {})", if days == 1 { "day" } else { "days" })
        });
        let named: Vec<_> = named.collect();
        let longest = match named.is_empty() {
            false => format!("Not used for the longest time: {}", named.join(", ")),
            true if !history::is_on(dir) => {
                "The history is off, so nobody knows which ones are not used".into()
            }
            true => format!("`ohand {what} list` shows them"),
        };
        Err(Error::Invalid(format!(
            "you have {count} already, and more would be hard to keep apart. Nothing was saved \
             or removed. {longest}. Remove one that you do not need with `ohand {what} remove \
             NAME`, and then try again"
        )))
    }
}
