//! What agents do through `ohand serve`, in sentences from this file.
//!
//! The server is another process. It writes down what happens in its activity log, which
//! never has the name of an app on the iPhone, typed text or anything from the screen.
//! Of the names in there, only those of the tools are looked at.

use std::{io, time::Duration};

use tokio::time::sleep;

use super::{News, Words};
use crate::{
    elements::Language,
    serve::{
        journal::{Entry, Recent},
        state::Store,
    },
};

/// How often the log is looked at. Nothing is read while it stays the same.
const LOOK: Duration = Duration::from_millis(300);
/// How often it may fail before somebody has to know, which is a few seconds.
const FAILURES: usize = 10;
/// Stands in the log for the commands of the owner, and for no agent.
const COMMANDS: &str = "-";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Tap,
    Scroll,
    Open,
    Type,
    /// Several steps at once, or what this version does not know.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ended {
    Sent,
    Partly,
    Unclear,
    NotSent,
    Refused,
}

impl News {
    /// `None` for looks, which agents do all the time, and for what the owner ended by
    /// taking control, because that is said already.
    pub fn of_entry(entry: &Entry) -> Option<Self> {
        let result = entry.result.as_str();
        if result.contains("may still be pressed") {
            return Some(Self::Refused(Words::new(
                "A finger may still be down. Look after it.",
                "손가락이 아직 눌려 있을 수 있습니다. 아이폰을 확인하세요.",
            )));
        }
        if result.contains("taken over") {
            return None;
        }
        let ended = match result {
            "sent in part" => Ended::Partly,
            "not_sent" | "not sent" | "failed" => Ended::NotSent,
            "no_permission" => Ended::Refused,
            _ if result.starts_with("unknown") => Ended::Unclear,
            _ => match result.strip_prefix("sent")?.trim().split_once(" of ") {
                Some((done, all)) if done != all => Ended::Partly,
                _ => Ended::Sent,
            },
        };
        if entry.connection == COMMANDS {
            return Some(match ended {
                Ended::Sent => Self::Done,
                Ended::Partly => Self::Partial,
                Ended::Unclear => Self::Unclear,
                Ended::NotSent | Ended::Refused => Self::Failed,
            });
        }
        let act = match entry.action.as_str() {
            "iphone_tap" => Act::Tap,
            "iphone_scroll" => Act::Scroll,
            "iphone_open_app" => Act::Open,
            "iphone_enter_text" | "iphone_login" => Act::Type,
            _ => Act::Other,
        };
        Some(Self::Agent(act, ended))
    }
}

/// What agents did since the last time that something was said about it.
#[derive(Default)]
pub struct Acts(Vec<(Act, Ended)>);

impl Acts {
    pub fn add(&mut self, act: Act, ended: Ended) {
        self.0.push((act, ended));
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn went_wrong(&self) -> bool {
        self.0.iter().any(|(_, ended)| *ended != Ended::Sent)
    }

    pub fn words(&self, language: Language) -> Vec<String> {
        let sent = self.0.iter().filter(|(_, ended)| *ended == Ended::Sent);
        let sent: Vec<_> = sent.map(|(act, _)| *act).collect();
        let mut said = Vec::new();
        if let Some(first) = sent.first() {
            let act = match sent.iter().all(|act| act == first) {
                true => *first,
                false => Act::Other,
            };
            said.push(match language {
                Language::English => in_english(act, sent.len()),
                Language::Korean => in_korean(act, sent.len()),
            });
        }
        for (wanted, words) in [
            (
                Ended::Partly,
                Words::new(
                    "An agent did only a part of its steps.",
                    "에이전트가 여러 단계 중 일부만 했습니다.",
                ),
            ),
            (
                Ended::Unclear,
                Words::new(
                    "It is unclear if something from an agent arrived.",
                    "에이전트가 보낸 것이 도착했는지 알 수 없습니다.",
                ),
            ),
            (
                Ended::NotSent,
                Words::new(
                    "Something from an agent was not sent.",
                    "에이전트가 하려던 일이 아이폰에 보내지지 않았습니다.",
                ),
            ),
            (
                Ended::Refused,
                Words::new(
                    "An agent was refused. It has no permission.",
                    "권한이 없는 에이전트를 거절했습니다.",
                ),
            ),
        ] {
            if self.0.iter().any(|(_, ended)| *ended == wanted) {
                said.push(words.told_in(language).into());
            }
        }
        said
    }
}

fn in_english(act: Act, times: usize) -> String {
    match (act, times) {
        (Act::Tap, 1) => "An agent tapped.".into(),
        (Act::Tap, _) => format!("Agents tapped {times} times."),
        (Act::Scroll, 1) => "An agent scrolled.".into(),
        (Act::Scroll, _) => format!("Agents scrolled {times} times."),
        (Act::Open, 1) => "An agent opened an app.".into(),
        (Act::Open, _) => format!("Agents opened apps {times} times."),
        (Act::Type, 1) => "An agent typed.".into(),
        (Act::Type, _) => format!("Agents typed {times} times."),
        (Act::Other, 1) => "An agent did several steps.".into(),
        (Act::Other, _) => format!("Agents did {times} things."),
    }
}

fn in_korean(act: Act, times: usize) -> String {
    let times = match times {
        1 if act == Act::Other => return "에이전트가 여러 단계를 했습니다.".into(),
        times if act == Act::Other => return format!("에이전트가 {times}가지 일을 했습니다."),
        1 => "한".into(),
        times => times.to_string(),
    };
    let did = match act {
        Act::Tap => "눌렀습니다",
        Act::Scroll => "화면을 넘겼습니다",
        Act::Open => "앱을 열었습니다",
        Act::Type | Act::Other => "글자를 입력했습니다",
    };
    let space = if times == "한" { " " } else { "" };
    format!("에이전트가 {times}{space}번 {did}.")
}

/// Tells what comes from now on. Only ends when the log cannot be read any more.
pub async fn follow(store: &Store, mut hear: impl FnMut(News)) -> io::Result<()> {
    let mut recent = Recent::from_now(store)?;
    let mut failures = 0;
    loop {
        sleep(LOOK).await;
        let entries = match recent.new_entries(store) {
            Err(_) if failures < FAILURES => {
                failures += 1;
                continue;
            }
            entries => entries?,
        };
        failures = 0;
        entries
            .iter()
            .filter_map(News::of_entry)
            .for_each(&mut hear);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn news(connection: &str, action: &str, result: &str) -> Option<News> {
        News::of_entry(&Entry {
            time: 1,
            connection: connection.into(),
            app: "SECRET".into(),
            action: action.into(),
            result: result.into(),
            times: 1,
        })
    }

    #[test]
    fn looks_are_not_told_and_actions_are() {
        let agent = |act, ended| Some(News::Agent(act, ended));
        for (action, result, told) in [
            ("iphone_read_screen", "ok", None),
            ("iphone_tap", "sent", agent(Act::Tap, Ended::Sent)),
            ("iphone_tap", "not_sent", agent(Act::Tap, Ended::NotSent)),
            ("iphone_tap", "not_sent (taken over)", None),
            ("iphone_open_app", "sent", agent(Act::Open, Ended::Sent)),
            (
                "iphone_enter_text",
                "unknown",
                agent(Act::Type, Ended::Unclear),
            ),
            (
                "iphone_scroll",
                "no_permission",
                agent(Act::Scroll, Ended::Refused),
            ),
            (
                "iphone_batch",
                "sent 3 of 3",
                agent(Act::Other, Ended::Sent),
            ),
            (
                "iphone_batch",
                "sent 2 of 3",
                agent(Act::Other, Ended::Partly),
            ),
            (
                "iphone_batch",
                "unknown after 1 of 3",
                agent(Act::Other, Ended::Unclear),
            ),
            ("SECRET", "SECRET", None),
        ] {
            assert_eq!(news("a", action, result), told, "{action} {result}");
        }
        let pressed = news("a", "iphone_tap", "unknown (may still be pressed)");
        assert!(matches!(pressed, Some(News::Refused(_))));
        assert_eq!(news(COMMANDS, "tap", "sent"), Some(News::Done));
        assert_eq!(news(COMMANDS, "tap", "not sent"), Some(News::Failed));
        assert_eq!(news(COMMANDS, "screen", "ok"), None);
    }

    #[test]
    fn several_are_told_together() {
        let words_in = |language, all: &[(Act, Ended)]| {
            let mut acts = Acts::default();
            all.iter().for_each(|(act, ended)| acts.add(*act, *ended));
            acts.words(language).join(" ")
        };
        let words = |all: &[_]| words_in(Language::English, all);
        let tap = (Act::Tap, Ended::Sent);
        assert_eq!(words(&[]), "");
        assert_eq!(words(&[tap]), "An agent tapped.");
        assert_eq!(words(&[tap, tap]), "Agents tapped 2 times.");
        let typed = (Act::Type, Ended::Sent);
        let lost = (Act::Tap, Ended::NotSent);
        assert_eq!(
            words(&[tap, typed, lost, lost]),
            "Agents did 2 things. Something from an agent was not sent."
        );
        let korean = |all: &[_]| words_in(Language::Korean, all);
        assert_eq!(korean(&[]), "");
        assert_eq!(korean(&[tap]), "에이전트가 한 번 눌렀습니다.");
        assert_eq!(
            korean(&[typed, typed]),
            "에이전트가 2번 글자를 입력했습니다."
        );
        assert_eq!(
            korean(&[tap, typed, lost, lost]),
            "에이전트가 2가지 일을 했습니다. 에이전트가 하려던 일이 아이폰에 보내지지 않았습니다."
        );
    }
}
