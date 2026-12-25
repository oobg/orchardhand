//! Compares two reports of the same screen, made at different times.
//!
//! A saved report has no names, because they can be private. So things are matched
//! by their kind, size and place, which can be wrong when a screen was rebuilt.

use serde::Serialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    App, FORMAT, Finding, Found, Language, NotJudged, Place, Report, Rule, Size, Unchecked,
    VERSION, english, is_ref, not_fully_judged, visible_json,
};

/// How far something can be from its old place, in points, and still be there.
const NEAR: f64 = 4.0;

/// Why two reports are not compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unlike {
    /// The file is not a report, or from another version of `ohand`.
    NotAReport,
    /// One of them did not get the whole screen.
    Incomplete,
    /// They are about different apps.
    OtherApp,
    /// The screens have different sizes, so no place means the same.
    OtherSize,
}

impl Unlike {
    pub fn plain(self, language: Language) -> &'static str {
        match language {
            Language::English => english::unlike(self),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    format: &'static str,
    version: u32,
    pub app: App,
    pub before: String,
    pub now: String,
    pub new: Vec<Finding>,
    pub still_there: Vec<Finding>,
    /// As they were before. Fixed, or not on the screen, or not judged this time.
    pub not_found: Vec<Finding>,
    /// Rules that only one of the two reports has.
    pub rules_not_compared: Vec<Rule>,
    /// How many elements at least one check could not judge before. What is new may have
    /// been one of them.
    pub not_fully_judged_before: usize,
    /// How many elements could be tapped before. Without any, little was judged.
    pub controls_before: usize,
    /// These are about the screen now.
    pub controls: usize,
    pub not_judged: Vec<NotJudged>,
    pub not_checked: Vec<Unchecked>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    pub(super) screen: Option<Size>,
}

/// Reads what [`Report::json`] made. Names are left out, if there are any.
pub fn read(text: &str) -> Result<Report, Unlike> {
    let report: Report = serde_json::from_str(text).map_err(|_| Unlike::NotAReport)?;
    let is_time = OffsetDateTime::parse(&report.captured_at, &Rfc3339).is_ok();
    let has_refs = |f: &Finding| !f.elements.is_empty() && f.elements.iter().all(|e| is_ref(&e.id));
    if report.format != FORMAT
        || report.version != VERSION
        || !is_time
        || !report.findings.iter().all(has_refs)
    {
        return Err(Unlike::NotAReport);
    }
    Ok(report.without_names())
}

/// Compares an older report with one from now.
pub fn compare(before: Report, now: Report) -> Result<Comparison, Unlike> {
    if !before.complete || !now.complete {
        return Err(Unlike::Incomplete);
    }
    let ids = [&before.app.bundle_id, &now.app.bundle_id];
    if ids[0].is_none() || ids[0] != ids[1] {
        return Err(Unlike::OtherApp);
    }
    if before.screen != now.screen {
        return Err(Unlike::OtherSize);
    }
    let (before, now) = (before.without_names(), now.without_names());
    let is_shared = |rule: &Rule| before.rules.contains(rule) && now.rules.contains(rule);
    let mut rules_not_compared: Vec<_> = before.rules.iter().chain(&now.rules).copied().collect();
    rules_not_compared.retain(|rule| !is_shared(rule));

    let shared = |findings: Vec<Finding>| -> Vec<_> {
        let findings = findings.into_iter().filter(|f| is_shared(&f.rule));
        findings.map(Some).collect()
    };
    let controls_before = before.controls;
    let not_fully_judged_before = before.not_fully_judged();
    let before_at = before.captured_at;
    let mut before = shared(before.findings);
    let mut after = shared(now.findings);
    let mut still = Vec::new();
    // What stayed in its place first, so that nothing else is taken for it.
    for is_same in [stayed, moved] {
        for (at, new) in after.iter_mut().enumerate() {
            let Some(found) = new else { continue };
            let old = before
                .iter_mut()
                .find(|old| old.as_ref().is_some_and(|old| is_same(old, found)));
            if let Some(old) = old {
                *old = None;
                still.extend(new.take().map(|found| (at, found)));
            }
        }
    }
    still.sort_by_key(|(at, _)| *at);
    Ok(Comparison {
        format: "ohand.check_comparison",
        version: VERSION,
        app: now.app,
        before: before_at,
        now: now.captured_at,
        new: after.into_iter().flatten().collect(),
        still_there: still.into_iter().map(|(_, found)| found).collect(),
        not_found: before.into_iter().flatten().collect(),
        rules_not_compared,
        not_fully_judged_before,
        controls_before,
        controls: now.controls,
        not_judged: now.not_judged,
        not_checked: now.not_checked,
        warnings: now.warnings,
        screen: now.screen,
    })
}

impl Comparison {
    /// One thing per line, the result first. For a screen reader.
    pub fn plain(&self, language: Language) -> String {
        match language {
            Language::English => english::comparison(self),
        }
    }

    /// How many elements at least one check could not judge now.
    pub fn not_fully_judged(&self) -> usize {
        not_fully_judged(&self.not_judged)
    }

    pub fn json(&self) -> String {
        visible_json(self)
    }
}

/// The same problem at the same place. Its size may be better now.
fn stayed(old: &Finding, new: &Finding) -> bool {
    let is_near = |old: Option<Place>, new: Option<Place>| {
        let (Some(old), Some(new)) = (old, new) else {
            return false;
        };
        (old.x - new.x).abs() <= NEAR && (old.y - new.y).abs() <= NEAR
    };
    is_alike(old, new)
        && match old.rule {
            // One of them is enough, because others may have been added.
            Rule::SameName => old
                .elements
                .iter()
                .any(|old| new.elements.iter().any(|new| is_near(old.at, new.at))),
            _ => is_near(old.elements[0].at, new.elements[0].at),
        }
}

/// The same problem further up or down, for example after a new line above it.
fn moved(old: &Finding, new: &Finding) -> bool {
    let is_same = |old: f64, new: f64| (old - new).abs() <= NEAR;
    let is_moved = |old: &Found, new: &Found| {
        let size = match (old.size, new.size) {
            (Some(old), Some(new)) => {
                is_same(old.width, new.width) && is_same(old.height, new.height)
            }
            (old, new) => old == new,
        };
        let column = match (old.at, new.at) {
            (Some(old), Some(new)) => is_same(old.x, new.x),
            // Neither has a place. Otherwise the same screen would have changed.
            (old, new) => old == new,
        };
        old.kind == new.kind && size && column
    };
    let (old_ones, new_ones) = (&old.elements, &new.elements);
    is_alike(old, new)
        && match old.rule {
            // One of them is enough, because others may have come or gone at the edge.
            Rule::SameName => old_ones
                .iter()
                .any(|old| new_ones.iter().any(|new| is_moved(old, new))),
            _ => {
                old_ones.len() == new_ones.len()
                    && old_ones
                        .iter()
                        .zip(new_ones)
                        .all(|(old, new)| is_moved(old, new))
            }
        }
}

fn is_alike(old: &Finding, new: &Finding) -> bool {
    old.rule == new.rule
        && (old.rule == Rule::SameName || old.elements[0].kind == new.elements[0].kind)
}
