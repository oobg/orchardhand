//! Ties requests to the tap that came before them. This is only their order in time: a page
//! never says why it sends something.

use serde::{Deserialize, Serialize};

use super::report::{Report, Request, time};

/// A page can react while the finger is still down, but only the lift has a known time.
const FINGER_DOWN: u64 = 100;
/// What comes later than this is not tied to a tap any more.
pub const AFTER_TAP: u64 = 5000;

/// A tap that `ohand` made in Safari while it listened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tap {
    pub number: usize,
    /// `None` when it was a place, or when the name may say something about a person.
    pub name: Option<String>,
    /// Since listening began.
    pub at_ms: u64,
}

/// Something that `ohand` sent to the iPhone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// With the name, if it may be shown.
    Tap { at_ms: u64, name: Option<String> },
    /// Anything else, which can cause requests of its own.
    Other { at_ms: u64 },
}

impl Input {
    /// From when on a request can come from it.
    fn begins(&self) -> u64 {
        match self {
            Self::Tap { at_ms, .. } => at_ms.saturating_sub(FINGER_DOWN),
            Self::Other { at_ms } => *at_ms,
        }
    }
}

impl Report {
    /// Ties every request to the last tap before it, unless something else was sent to the
    /// iPhone after that tap or too much time went by.
    pub fn tie(&mut self, mut inputs: Vec<Input>) {
        inputs.sort_by_key(Input::begins);
        self.taps.clear();
        // From when to when which tap counts.
        let mut spans = Vec::new();
        for input in inputs {
            let begins = input.begins();
            let Input::Tap { at_ms, name } = input else {
                spans.push((begins, begins, None));
                continue;
            };
            let number = self.taps.len() + 1;
            spans.push((begins, at_ms + AFTER_TAP, Some(number)));
            self.taps.push(Tap {
                number,
                name,
                at_ms,
            });
        }
        for request in &mut self.requests {
            request.after_tap = request.cause_ms.and_then(|at| {
                let (_, until, tap) = spans.iter().rfind(|(begins, ..)| *begins <= at)?;
                tap.filter(|_| at <= *until)
            });
        }
    }

    /// The taps with this number, or with this name in any case.
    pub fn taps_called(&self, wanted: &str) -> Vec<&Tap> {
        let wanted = wanted.trim();
        let number = wanted.parse::<usize>().ok();
        let is_it = |tap: &&Tap| {
            let is_name = |name: &String| name.to_lowercase() == wanted.to_lowercase();
            Some(tap.number) == number || tap.name.as_ref().is_some_and(is_name)
        };
        self.taps.iter().filter(is_it).collect()
    }

    pub fn requests_after(&self, tap: &Tap) -> Vec<&Request> {
        let is_after = |r: &&Request| r.after_tap == Some(tap.number);
        self.requests.iter().filter(is_after).collect()
    }
}

impl Tap {
    /// Such as `Tap 2, "Pay"`.
    pub(super) fn title(&self) -> String {
        match &self.name {
            Some(name) => format!("Tap {}, \"{name}\"", self.number),
            None => format!("Tap {}, name not kept", self.number),
        }
    }

    /// How long after it a request was sent.
    pub(super) fn gap(&self, request: &Request) -> Option<String> {
        let at = request.at_ms?;
        Some(match at.checked_sub(self.at_ms) {
            None | Some(0) => "Sent during the tap.".into(),
            Some(ms) => format!("Sent {} after the tap.", time(ms)),
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::network::{Counts, Ended, FORMAT, Tab, VERSION};

    pub fn report(times: &[u64]) -> Report {
        let requests = times.iter().zip(1..).map(|(at, number)| Request {
            at_ms: Some(*at),
            cause_ms: Some(*at),
            address: "https://shop.example/api".into(),
            ..Request::new(number)
        });
        Report {
            format: FORMAT,
            version: VERSION,
            tab: Tab {
                number: 1,
                title: "Shop".into(),
                address: "https://shop.example/".into(),
                taken: false,
            },
            seconds: 20.0,
            started: None,
            ended: Ended::TimeOver,
            heard: true,
            requests: requests.collect(),
            taps: Vec::new(),
            cookies: None,
            counts: Counts::default(),
            notes: Vec::new(),
            unfamiliar: Vec::new(),
        }
    }

    fn tap(at_ms: u64, name: &str) -> Input {
        let name = Some(name.to_owned()).filter(|name| !name.is_empty());
        Input::Tap { at_ms, name }
    }

    #[test]
    fn a_request_belongs_to_the_last_tap_before_it() {
        let (pay, other) = (|| tap(1000, "Pay"), |at_ms| Input::Other { at_ms });
        let cases: [(Vec<Input>, u64, Option<usize>); 13] = [
            (vec![], 1000, None),
            (vec![pay()], 899, None),
            // The finger was still down.
            (vec![pay()], 900, Some(1)),
            (vec![pay()], 6000, Some(1)),
            (vec![pay()], 6001, None),
            (vec![pay(), tap(2000, "")], 1899, Some(1)),
            (vec![pay(), tap(2000, "")], 1900, Some(2)),
            // In any order.
            (vec![tap(2000, ""), pay()], 1500, Some(1)),
            // Nor does an older tap get it.
            (vec![pay(), tap(2000, "")], 7001, None),
            (vec![pay(), other(2000)], 1999, Some(1)),
            (vec![pay(), other(2000)], 2000, None),
            (vec![other(500), pay()], 1500, Some(1)),
            // Right after listening began.
            (vec![tap(50, "")], 0, Some(1)),
        ];
        for (inputs, at, tap) in cases {
            let mut report = report(&[at]);
            report.tie(inputs.clone());
            assert_eq!(report.requests[0].after_tap, tap, "{inputs:?} {at}");
        }
    }

    #[test]
    fn taps_are_found_by_number_and_by_name() {
        let mut report = report(&[]);
        report.tie(vec![tap(1, "Pay"), tap(200, ""), tap(400, "pay")]);
        let found = |wanted| -> Vec<_> {
            let taps = report.taps_called(wanted);
            taps.iter().map(|tap| tap.number).collect()
        };
        assert_eq!(found("PAY"), [1, 3]);
        assert_eq!(found("2"), [2]);
        assert!(found("Pa").is_empty() && found("").is_empty() && found("4").is_empty());
    }

    #[test]
    fn what_came_after_a_tap_is_told_in_words() {
        let mut report = report(&[500, 1300, 2500]);
        let before = report.plain();
        report.tie(Vec::new());
        assert_eq!(report.plain(), before);

        report.requests[2].status = Some(500);
        report.tie(vec![tap(1000, "Pay"), tap(9000, "")]);
        let plain = report.plain();
        let taps = "\nTaps by ohand: 2.\n\
            Tap 1, \"Pay\", 1.0 seconds after listening began: 2 requests, 1 failed.\n\
            Tap 2, name not kept, 9.0 seconds after listening began: no requests.\n\
            Failed:\n";
        assert!(plain.contains(taps), "{plain}");
        assert_eq!(
            report.after_tap(&report.taps[0]),
            "Tap 1, \"Pay\", 1.0 seconds after listening began: 2 requests, 1 failed.\n\
             Failed:\n\
             3. shop.example/api: 500 server error, not finished yet. Sent 1.5 seconds after the tap.\n\
             The others, in order:\n\
             2. shop.example/api: not finished yet. Sent 300 milliseconds after the tap.\n"
        );
        let details = report.requests[1].details(3);
        assert!(details.contains("\nAfter: tap 1\n"), "{details}");
        let details = report.requests[0].details(3);
        assert!(!details.contains("After:"), "{details}");
    }

    #[test]
    fn a_recording_of_an_older_version_is_still_read() {
        let mut json = serde_json::to_value(report(&[5])).unwrap();
        json.as_object_mut().unwrap().remove("taps");
        let request = json["requests"][0].as_object_mut().unwrap();
        request.remove("at_ms").unwrap();
        request.remove("after_tap").unwrap();
        let old: Report = serde_json::from_value(json).unwrap();
        assert!(old.taps.is_empty() && old.requests[0].at_ms.is_none());
    }
}
