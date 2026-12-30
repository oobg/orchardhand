//! What is different between two recordings of the same steps.

use std::collections::BTreeMap;

use serde::Serialize;

use super::report::{Ended, Report, Request, State, VERSION, time};
use crate::check::visible_json;

pub const FORMAT: &str = "ohand.net.compare";
/// A request has to take this much longer to count as slower, in milliseconds, and half as
/// long again. Less is usual from one time to the next.
const SLOWER: u64 = 200;

/// The requests with one method and address in one recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Side {
    pub count: usize,
    /// Each one once. Without those that had not ended.
    pub results: Vec<String>,
    /// The middle one of several.
    pub ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    /// The method and the address, without its query.
    pub request: String,
    pub before: Option<Side>,
    pub now: Option<Side>,
}

/// One request can be in several of these lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Compared {
    format: &'static str,
    version: u32,
    pub new: Vec<Change>,
    pub missing: Vec<Change>,
    pub other_result: Vec<Change>,
    pub slower: Vec<Change>,
    pub other_count: Vec<Change>,
    /// How many are the same in all of this.
    pub same: usize,
    /// Why a difference may mean nothing.
    pub notes: Vec<String>,
}

fn sides(report: &Report) -> BTreeMap<String, (usize, Vec<&Request>)> {
    let mut sides = BTreeMap::new();
    for (at, request) in report.requests.iter().enumerate() {
        let side: &mut (usize, Vec<_>) = sides
            .entry(request.name())
            .or_insert_with(|| (at, Vec::new()));
        side.1.push(request);
    }
    sides
}

impl Side {
    fn of(requests: &[&Request]) -> Self {
        let mut results = Vec::new();
        for request in requests {
            if matches!(request.state, State::Running | State::Left) {
                continue;
            }
            // From the cache or not is no difference in what the page got.
            let result = match request.status {
                Some(304) => "200 OK".into(),
                _ => request.result().join(", "),
            };
            if !results.contains(&result) {
                results.push(result);
            }
        }
        results.sort();
        let mut times: Vec<_> = requests.iter().filter_map(|r| r.ms).collect();
        times.sort_unstable();
        Self {
            count: requests.len(),
            results,
            ms: times.get(times.len() / 2).copied(),
        }
    }

    fn results(&self) -> String {
        match self.results.is_empty() {
            true => "not finished".into(),
            false => self.results.join(" and "),
        }
    }
}

/// Call it on [`Report::to_share`] of both, so that a hidden part of an address is the same
/// in both. An error says why nothing can be compared.
pub fn compare(before: &Report, now: &Report) -> Result<Compared, String> {
    for (which, report) in [("first", before), ("second", now)] {
        if !report.heard {
            return Err(format!(
                "the {which} recording heard nothing of the network"
            ));
        }
    }
    let mut notes = Vec::new();
    for (which, report) in [("first", before), ("second", now)] {
        if report.ended != Ended::TimeOver {
            notes.push(format!("the {which} recording ended early."));
        }
        if report.counts.not_kept > 0 || report.counts.moved > 0 {
            notes.push(format!("requests may be missing in the {which} recording."));
        }
    }
    if before.tab.title != now.tab.title {
        notes.push("the recordings are of tabs with different servers.".into());
    }
    let (old, new) = (sides(before), sides(now));
    let mut names: Vec<_> = new.iter().map(|(name, (at, _))| ((0, *at), name)).collect();
    let gone = old.iter().filter(|(name, _)| !new.contains_key(*name));
    names.extend(gone.map(|(name, (at, _))| ((1, *at), name)));
    names.sort();
    let mut compared = Compared {
        format: FORMAT,
        version: VERSION,
        new: Vec::new(),
        missing: Vec::new(),
        other_result: Vec::new(),
        slower: Vec::new(),
        other_count: Vec::new(),
        same: 0,
        notes,
    };
    for (_, name) in names {
        let side = |of: &BTreeMap<_, (usize, Vec<_>)>| of.get(name).map(|(_, all)| Side::of(all));
        let change = Change {
            request: name.clone(),
            before: side(&old),
            now: side(&new),
        };
        let (Some(was), Some(is)) = (&change.before, &change.now) else {
            match change.before {
                Some(_) => compared.missing.push(change),
                None => compared.new.push(change),
            }
            continue;
        };
        let has_other_result =
            !was.results.is_empty() && !is.results.is_empty() && was.results != is.results;
        let is_slower = was
            .ms
            .zip(is.ms)
            .is_some_and(|(was, is)| is >= was + SLOWER && is >= was + was / 2);
        let has_other_count = was.count != is.count;
        if !has_other_result && !is_slower && !has_other_count {
            compared.same += 1;
        }
        for (is_so, list) in [
            (has_other_result, &mut compared.other_result),
            (is_slower, &mut compared.slower),
            (has_other_count, &mut compared.other_count),
        ] {
            if is_so {
                list.push(change.clone());
            }
        }
    }
    Ok(compared)
}

impl Compared {
    pub fn json(&self) -> String {
        visible_json(self)
    }

    /// First the numbers, then one difference per line.
    pub fn plain(&self) -> String {
        let one = |side: &Option<Side>| {
            let Some(side) = side else {
                return String::new();
            };
            let mut parts = vec![side.results()];
            parts.extend(side.ms.map(time));
            if side.count > 1 {
                parts.push(format!("{} times", side.count));
            }
            parts.join(", ")
        };
        let both = |change: &Change, what: &dyn Fn(&Side) -> String| {
            let what = |side: &Option<Side>| side.as_ref().map(what).unwrap_or_default();
            format!("before {}, now {}", what(&change.before), what(&change.now))
        };
        let mut out = format!(
            "{} with another result, {} new, {} missing, {} slower, {} called more or less \
             often, {} the same.\n",
            self.other_result.len(),
            self.new.len(),
            self.missing.len(),
            self.slower.len(),
            self.other_count.len(),
            self.same,
        );
        let ms = |side: &Side| side.ms.map(time).unwrap_or_default();
        let times = |side: &Side| match side.count {
            1 => "once".into(),
            n => format!("{n} times"),
        };
        type Tell<'a> = &'a dyn Fn(&Change) -> String;
        let lists: [(&str, &[Change], Tell); 5] = [
            ("Another result", &self.other_result, &|c| {
                both(c, &Side::results)
            }),
            ("New", &self.new, &|c| one(&c.now)),
            ("Missing", &self.missing, &|c| {
                format!("before {}", one(&c.before))
            }),
            ("Slower", &self.slower, &|c| both(c, &ms)),
            ("Called more or less often", &self.other_count, &|c| {
                both(c, &times)
            }),
        ];
        for (title, changes, tell) in lists {
            if !changes.is_empty() {
                out += &format!("{title}:\n");
            }
            for change in changes {
                out += &format!("{}: {}.\n", change.request, tell(change));
            }
        }
        for note in &self.notes {
            out += &format!("Note: {note}\n");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::taps::tests::report;

    /// Finished requests: the path, the status and the time.
    fn recording(requests: &[(&str, u16, u64)]) -> Report {
        let mut recording = report(&vec![0; requests.len()]);
        for (request, (path, status, ms)) in recording.requests.iter_mut().zip(requests) {
            request.method = Some("GET".into());
            request.address = format!("https://shop.example/{path}");
            request.state = State::Finished;
            (request.status, request.ms) = (Some(*status), Some(*ms));
        }
        recording.to_share()
    }

    #[test]
    fn each_compared_method_fits_on_one_line() {
        let before = recording(&[("home", 200, 10)]);
        let mut now = recording(&[("cart", 200, 10)]);
        now.requests[0].method = Some("GET\x1b[31m\r\nextra\u{2028}".into());
        let file = serde_json::to_vec(&now).unwrap();
        let compared = compare(&before, &Report::read(&file).unwrap()).unwrap();
        let name = &compared.new[0].request;
        assert!(!name.chars().any(crate::check::is_hidden), "{name:?}");
        assert!(name.ends_with("shop.example/cart"));
    }

    #[test]
    fn tells_what_is_different() {
        let before = recording(&[
            ("home", 200, 100),
            ("cart?id=1", 200, 100),
            ("items", 200, 1000),
            ("pay", 200, 300),
            ("search", 200, 100),
        ]);
        let now = recording(&[
            // From the cache, and a little slower.
            ("home", 304, 290),
            ("cart?id=2", 500, 100),
            ("items", 200, 1400),
            ("pay", 200, 1400),
            ("pay", 200, 1500),
            ("order", 404, 90),
        ]);
        let compared = compare(&before, &now).unwrap();
        assert_eq!(
            compared.plain(),
            "1 with another result, 1 new, 1 missing, 1 slower, 1 called more or less often, 2 the same.\n\
             Another result:\n\
             GET shop.example/cart: before 200 OK, now 500 server error.\n\
             New:\n\
             GET shop.example/order: 404 not found, 90 milliseconds.\n\
             Missing:\n\
             GET shop.example/search: before 200 OK, 100 milliseconds.\n\
             Slower:\n\
             GET shop.example/pay: before 300 milliseconds, now 1.5 seconds.\n\
             Called more or less often:\n\
             GET shop.example/pay: before once, now 2 times.\n"
        );
        let json: serde_json::Value = serde_json::from_str(&compared.json()).unwrap();
        assert_eq!(json["format"], FORMAT);
        assert_eq!(json["new"][0]["now"]["results"][0], "404 not found");
    }

    #[test]
    fn what_is_not_certain_is_said() {
        let before = recording(&[("home", 200, 100)]);
        let mut now = before.clone();
        // It had not ended, which is no other result.
        now.requests[0].state = State::Running;
        (now.requests[0].status, now.requests[0].ms) = (None, None);
        now.ended = Ended::Stopped;
        let compared = compare(&before, &now).unwrap();
        assert_eq!((compared.same, compared.notes.len()), (1, 1));
        assert!(
            compared
                .plain()
                .contains("Note: the second recording ended early.")
        );
        now.heard = false;
        assert!(compare(&before, &now).unwrap_err().contains("second"));
        assert!(compare(&now, &before).unwrap_err().contains("first"));
    }
}
