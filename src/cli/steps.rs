//! The steps of the task that is being done, so that `ohand skill draft` can make a preset of
//! them. They are only in the memory of the process that has the connection, and never with a
//! typed text.
//!
//! A name leaves this process only if it is one of [`ORDINARY`]. Any other could be the name of
//! a person, so a draft has a blank there. Only the owner, who accepts the draft at a terminal,
//! gets to see it again: [`Steps::kept`].
//!
//! Nothing here knows how a step was asked for. [`Trail::command`] is for the commands, and
//! others who send inputs can note their steps too, each in a [`Steps`] of their own.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::{
    answer::{Answer, Ending, Go, Key, Keyboard, Move, Press, Request},
    own,
};
use crate::{
    control::tree::names_a_secret,
    elements::{Kind, Named},
    risk::{Asks, asks, is_vague},
};

/// As many as a preset may have.
pub(super) const MOST: usize = 30;
/// How many drafts are remembered with their names, and for how long.
const DRAFTS: usize = 8;
/// How many names of taps are remembered. Nobody listens longer than for so many.
const TAPPED: usize = 1000;
const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);

/// The only names that a draft holds, in small letters. A whole name has to be here, because
/// "Call" is a button and "Call Mina" says whom somebody knows. No word that is also a name of
/// people, such as "Mark".
const ORDINARY: [&str; 166] = [
    "about",
    "accept",
    "account",
    "add",
    "albums",
    "alarms",
    "all",
    "allow",
    "apply",
    "archive",
    "back",
    "block",
    "body",
    "bookmarks",
    "browse",
    "buy",
    "calendar",
    "call",
    "camera",
    "cancel",
    "cart",
    "change",
    "chats",
    "checkout",
    "clear",
    "close",
    "comment",
    "comments",
    "compose",
    "contacts",
    "copy",
    "create",
    "delete",
    "directions",
    "display & brightness",
    "download",
    "downloads",
    "drafts",
    "edit",
    "explore",
    "favorites",
    "files",
    "filter",
    "folders",
    "follow",
    "forward",
    "general",
    "help",
    "history",
    "home",
    "inbox",
    "insert",
    "library",
    "like",
    "list",
    "location",
    "log in",
    "log out",
    "map",
    "menu",
    "message",
    "messages",
    "more",
    "move",
    "music",
    "new",
    "new folder",
    "new message",
    "new note",
    "note",
    "notes",
    "notifications",
    "open",
    "order",
    "pause",
    "pay",
    "phone",
    "photos",
    "play",
    "post",
    "print",
    "privacy & security",
    "profile",
    "recents",
    "refresh",
    "reload",
    "remove",
    "rename",
    "reply",
    "save",
    "search",
    "select",
    "send",
    "settings",
    "share",
    "sort",
    "start",
    "stop",
    "subject",
    "text message",
    "title",
    "today",
    "wi-fi",
    "검색",
    "결제",
    "계정",
    "공유",
    "구매",
    "길찾기",
    "내보내기",
    "다운로드",
    "닫기",
    "달력",
    "답장",
    "댓글",
    "더 보기",
    "더보기",
    "뒤로",
    "등록",
    "로그아웃",
    "로그인",
    "메뉴",
    "메모",
    "메시지",
    "메시지 입력",
    "목록",
    "보관함",
    "보내기",
    "복사",
    "사진",
    "삭제",
    "새 메시지",
    "새 메모",
    "새로고침",
    "새로운 메모",
    "선택",
    "설정",
    "시작",
    "알림",
    "연락처",
    "열기",
    "오늘",
    "이름 변경",
    "이메일",
    "일반",
    "입력",
    "저장",
    "전송",
    "전체",
    "전화",
    "정렬",
    "정지",
    "제목",
    "주문",
    "즐겨찾기",
    "지도",
    "지우기",
    "채팅",
    "추가",
    "취소",
    "친구",
    "카메라",
    "편집",
    "프로필",
    "필터",
    "홈",
];

/// Whether this name says nothing about the person who uses the iPhone.
fn is_ordinary(name: &str) -> bool {
    let name = name.to_lowercase();
    ORDINARY.contains(&name.as_str())
}

// --- What was done ---

/// One step, or why no preset can do it. The reason never says what was on the screen.
enum Did {
    Tap(Kind, String),
    /// Never with the text.
    Type(Kind, String, Keyboard),
    Other(&'static str),
}

/// The steps since an app was opened.
#[derive(Default)]
pub(crate) struct Trail {
    app: Option<String>,
    steps: Vec<Did>,
    /// An input is under way. It may be given up, and then nobody says how it ended.
    is_open: bool,
    /// The task ended on the Home Screen, or the iPhone was locked.
    is_over: bool,
    /// Where the input goes: the app and, for a tap by name, the element.
    aim: Option<(Option<String>, Option<Named>)>,
}

const UNCLEAR: &str = "nobody knows whether it arrived";
const ELSEWHERE: &str = "a preset stays in one app, and this step does not";

impl Trail {
    /// These steps are not the whole way any more, because someone else used the iPhone.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Right before an input. If nobody says how it ended, the draft knows that too.
    pub fn begins(&mut self) {
        if std::mem::replace(&mut self.is_open, true) {
            self.other(UNCLEAR);
        }
        self.aim = None;
    }

    /// The input goes to this app, and to this element if it was found by its name.
    pub fn aims(&mut self, app: Option<String>, named: Option<Named>) {
        self.aim = Some((app, named));
    }

    /// The input is over. `false` when none was under way.
    pub fn ends(&mut self) -> bool {
        std::mem::take(&mut self.is_open)
    }

    /// `None` when it is not certain that an app is in front now.
    pub fn opened(&mut self, app: Option<String>) {
        self.forget();
        self.app = app;
    }

    pub fn left(&mut self) {
        self.is_over = true;
    }

    pub fn other(&mut self, why: &'static str) {
        self.add(Did::Other(why));
    }

    fn add(&mut self, did: Did) {
        // One more than a preset may have tells that there were too many.
        if self.app.is_some() && self.steps.len() <= MOST {
            self.steps.push(did);
        }
    }

    /// The element of the last aim, if the app is still the one that was opened.
    fn aimed(&mut self) -> Result<Option<Named>, Did> {
        let (app, named) = self.aim.take().unwrap_or_default();
        match !self.is_over && app == self.app {
            true => Ok(named),
            false => Err(Did::Other(ELSEWHERE)),
        }
    }

    /// Something was tapped by its name.
    pub fn tapped(&mut self, press: Press) {
        let did = match self.aimed() {
            Err(elsewhere) => elsewhere,
            Ok(_) if press != Press::Once => {
                Did::Other("a preset taps only once, and not for longer")
            }
            Ok(Some(named)) if named.name.trim().is_empty() => {
                Did::Other("a preset needs a name, and what was tapped has none")
            }
            Ok(Some(Named {
                number: None,
                kind: Some(kind),
                name,
                ..
            })) => Did::Tap(kind, name),
            Ok(_) => Did::Other("several things on the screen had that type and name"),
        };
        self.add(did);
    }

    pub fn typed(&mut self, keyboard: Option<Keyboard>) {
        let did = match (self.aimed(), self.steps.last(), keyboard) {
            (Err(elsewhere), ..) => elsewhere,
            (_, _, None) => {
                Did::Other("it did not say which keyboard was there. Add --keyboard to `type`")
            }
            (
                _,
                Some(
                    Did::Tap(kind @ (Kind::TextField | Kind::SearchField), name)
                    | Did::Type(kind, name, _),
                ),
                Some(keyboard),
            ) => Did::Type(*kind, name.clone(), keyboard),
            _ => Did::Other(
                "it typed into a field that is not known. Tap the field by its name right before",
            ),
        };
        self.add(did);
    }

    /// How a command ended.
    pub fn command(&mut self, request: &Request, answer: &Answer) {
        if !self.ends() || answer.outcome == Ending::NotSent {
            return;
        }
        if let Request::Open { .. } = request {
            // With a reason, it is not certain that the app is in front.
            let is_there = answer.outcome == Ending::Sent && answer.reason.is_none();
            return self.opened(answer.app.clone().filter(|_| is_there));
        }
        // It leads to a screen that `ohand open` alone does not.
        if let Request::Link { .. } = request {
            return self.forget();
        }
        if answer.outcome != Ending::Sent {
            return self.other(UNCLEAR);
        }
        match request {
            Request::TapNamed { press, .. }
            | Request::Pick { press, .. }
            | Request::TapSpot { press, .. } => self.tapped(*press),
            Request::Type { keyboard, .. } => self.typed(*keyboard),
            Request::Tap { .. } | Request::TapBeside { .. } => {
                self.other("it tapped a place. Tap by name instead, with `ohand tap --name`");
            }
            Request::TapInside { .. } => self.other("a preset does not know your zones"),
            Request::Swipe { .. } => self.other("a preset cannot swipe"),
            Request::Slide { .. } => self.other("a preset cannot move a slider"),
            Request::Go { to: Go::Home, .. }
            | Request::Key {
                key: Key::Home | Key::Lock,
                ..
            } => self.left(),
            Request::Go { .. } => self.other(ELSEWHERE),
            Request::Key { .. } => self.other("a preset cannot press keys"),
            Request::Batch { steps, .. } => self.batch(steps),
            // A new kind of input may not go missing without a word.
            _ => self.other("a preset cannot do this"),
        }
    }

    fn batch(&mut self, steps: &[Move]) {
        for step in steps {
            match step {
                // The answer does not say which app this one was.
                Move::Open { .. } => self.forget(),
                Move::Go { to: Go::Home } => self.left(),
                Move::Go { .. } => self.other(ELSEWHERE),
                Move::Wait { .. } => {}
                Move::Swipe { .. } => self.other("a preset cannot swipe"),
                // A new kind of step may not go missing either.
                _ => self.other("it was in a batch"),
            }
        }
    }

    fn draft(&self) -> Result<Kept, String> {
        if self.is_open {
            return Err("the last command still runs, or was stopped halfway".into());
        }
        let app = self.app.clone().filter(|_| !self.steps.is_empty());
        let app = app.ok_or(
            "there are no steps to keep. Begin a task with `ohand open`, tap with `ohand tap \
             --name`, and make the draft right after the task",
        )?;
        if self.steps.len() > MOST {
            return Err(format!(
                "there were more than {MOST} steps since the app was opened"
            ));
        }
        let (mut lines, mut names, mut texts) = (Vec::new(), Vec::new(), 0);
        for (did, number) in self.steps.iter().zip(1..) {
            let not = |why: &str| format!("step {number} after `open` cannot be kept: {why}");
            let (kind, name) = match did {
                Did::Tap(kind, name) | Did::Type(kind, name, _) => (*kind, name),
                Did::Other(why) => return Err(not(why)),
            };
            if matches!(kind, Kind::PasswordField | Kind::Unknown)
                || names_a_secret(name) != Some(false)
            {
                return Err(not("it was about something that may be secret"));
            }
            let shown = match is_ordinary(name) {
                true => name.clone(),
                false => {
                    let known = names.iter().position(|other| other == name);
                    blank(known.unwrap_or_else(|| {
                        names.push(name.clone());
                        names.len() - 1
                    }))
                }
            };
            let what = format!("--type {} {}", own::word(kind), quoted(&shown));
            lines.push(match did {
                Did::Type(_, _, keyboard) => {
                    texts += 1;
                    let keyboard = match keyboard {
                        Keyboard::Korean => "korean",
                        Keyboard::English => "english",
                    };
                    format!("type {{text{texts}}} {what} --keyboard {keyboard}")
                }
                _ if is_vague(name) => {
                    return Err(not(
                        "a button like OK or Next does not say what it does, so a preset needs \
                         the question on the screen too, and a draft keeps no texts of the \
                         screen. The owner can write both with `ohand preset save`",
                    ));
                }
                // The name says so here, and a blank does not.
                _ if asks(name) == Asks::Always => format!("tap --ask {what}"),
                _ => format!("tap {what}"),
            });
        }
        Ok(Kept {
            draft: Draft { app, lines },
            names,
        })
    }
}

/// Stands for a name that was left out.
pub(super) fn blank(at: usize) -> String {
    format!("{{name{}}}", at + 1)
}

/// A name in a line of a draft.
pub(super) fn quoted(name: &str) -> String {
    let name = name.replace('\\', "\\\\").replace('"', "\\\"");
    format!("--name=\"{name}\"")
}

/// The steps as the lines of a preset, with blanks for every name that could be private.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub(super) app: String,
    pub(super) lines: Vec<String>,
}

/// The same with the names that were left out, in the order of the blanks. Never for a file
/// or for an agent.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub(super) draft: Draft,
    pub(crate) names: Vec<String>,
}

#[derive(Default)]
struct Inner {
    trail: Trail,
    /// Ordinary names of taps, with the numbers of their inputs.
    tapped: VecDeque<(u64, String)>,
    drafts: VecDeque<(String, Instant, Kept)>,
}

/// What one user of the iPhone did, for everybody who has to know about it.
#[derive(Clone, Default)]
pub(crate) struct Steps(Arc<Mutex<Inner>>);

impl Steps {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn note(&self, what: impl FnOnce(&mut Trail)) {
        what(&mut self.inner().trail);
    }

    /// The input with this number was a tap at the last aim. The name is only kept if anybody
    /// may see it.
    pub fn tapped(&self, input: Option<u64>) {
        let mut inner = self.inner();
        let aim = inner.trail.aim.as_ref();
        let name = aim.and_then(|(_, named)| Some(named.as_ref()?.name.clone()));
        if let (Some(input), Some(name)) = (input, name.filter(|name| is_ordinary(name))) {
            inner.tapped.truncate(TAPPED - 1);
            inner.tapped.push_front((input, name));
        }
    }

    /// The name of what this input tapped, if anybody may see it.
    pub fn name_of(&self, input: u64) -> Option<String> {
        let inner = self.inner();
        let found = inner.tapped.iter().find(|(other, _)| *other == input);
        found.map(|(_, name)| name.clone())
    }

    /// A draft of the steps so far, or why there can be none.
    pub fn draft(&self, name: &str) -> Result<Draft, String> {
        let mut inner = self.inner();
        let kept = inner.trail.draft()?;
        let draft = kept.draft.clone();
        inner.drafts.retain(|(other, ..)| other != name);
        inner.drafts.truncate(DRAFTS - 1);
        inner.drafts.push_front((name.into(), Instant::now(), kept));
        Ok(draft)
    }

    /// The draft of this name with the names in it, while it is remembered.
    pub fn kept(&self, name: &str) -> Option<Kept> {
        let mut inner = self.inner();
        inner
            .drafts
            .retain(|(_, since, _)| since.elapsed() < LONGEST);
        let mut drafts = inner.drafts.iter();
        let found = drafts.find(|(other, ..)| other == name);
        found.map(|(_, _, kept)| kept.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "com.example.chat";
    const PRIVATE: &str = "Mina Park";

    /// Taps this in the app.
    fn tap(trail: &mut Trail, kind: Kind, name: &str) {
        aim(trail, APP, kind, name, None);
        trail.ends();
        trail.tapped(Press::Once);
    }

    fn aim(trail: &mut Trail, app: &str, kind: Kind, name: &str, number: Option<usize>) {
        trail.begins();
        let named = Named {
            name: name.into(),
            kind: Some(kind),
            number,
            screen: None,
        };
        trail.aims(Some(app.into()), Some(named));
    }

    fn write(trail: &mut Trail, keyboard: Option<Keyboard>) {
        trail.begins();
        trail.aims(Some(APP.into()), None);
        trail.ends();
        trail.typed(keyboard);
    }

    fn opened() -> Trail {
        let mut trail = Trail::default();
        trail.opened(Some(APP.into()));
        trail
    }

    #[test]
    fn only_ordinary_names_leave_and_the_same_name_has_the_same_blank() {
        let mut trail = opened();
        tap(&mut trail, Kind::Button, PRIVATE);
        tap(&mut trail, Kind::TextField, "Message");
        write(&mut trail, Some(Keyboard::English));
        write(&mut trail, Some(Keyboard::Korean));
        tap(&mut trail, Kind::Button, "Send");
        tap(&mut trail, Kind::Button, "Call Mina Park");
        tap(&mut trail, Kind::Button, PRIVATE);
        trail.left();
        let kept = trail.draft().ok().unwrap();
        assert_eq!(
            kept.draft.lines,
            [
                r#"tap --type button --name="{name1}""#,
                r#"tap --type text_field --name="Message""#,
                r#"type {text1} --type text_field --name="Message" --keyboard english"#,
                r#"type {text2} --type text_field --name="Message" --keyboard korean"#,
                r#"tap --ask --type button --name="Send""#,
                // The blank does not say that it calls somebody.
                r#"tap --ask --type button --name="{name2}""#,
                r#"tap --type button --name="{name1}""#,
            ]
        );
        assert_eq!(kept.names, [PRIVATE, "Call Mina Park"]);
        own::Own::read(APP, &kept.draft.lines.join("\n")).unwrap();
    }

    #[test]
    fn what_a_preset_cannot_do_makes_no_draft_and_the_reason_names_nothing() {
        type Do = fn(&mut Trail);
        let cases: [(Do, &str); 15] = [
            (|t| tap(t, Kind::SearchField, ""), "has none"),
            (|t| t.other("it tapped a place"), "place"),
            (|t| t.other(UNCLEAR), "arrived"),
            (|t| tap(t, Kind::Button, "OK"), "question"),
            (|t| tap(t, Kind::Button, "다음"), "question"),
            (|t| tap(t, Kind::PasswordField, PRIVATE), "secret"),
            (|t| tap(t, Kind::TextField, "Password"), "secret"),
            (|t| write(t, None), "--keyboard"),
            (|t| write(t, Some(Keyboard::English)), "field"),
            (
                |t| {
                    aim(t, APP, Kind::Button, PRIVATE, Some(2));
                    t.ends();
                    t.tapped(Press::Once);
                },
                "several",
            ),
            (
                |t| {
                    aim(t, APP, Kind::Button, PRIVATE, None);
                    t.ends();
                    t.tapped(Press::Twice);
                },
                "only once",
            ),
            (
                |t| {
                    aim(t, "com.example.other", Kind::Button, PRIVATE, None);
                    t.ends();
                    t.tapped(Press::Once);
                },
                "one app",
            ),
            (
                |t| {
                    t.left();
                    tap(t, Kind::Button, PRIVATE);
                },
                "one app",
            ),
            // Given up, and then something else.
            (
                |t| {
                    aim(t, APP, Kind::Button, PRIVATE, None);
                    tap(t, Kind::Button, PRIVATE);
                },
                "arrived",
            ),
            (|t| aim(t, APP, Kind::Button, PRIVATE, None), "halfway"),
        ];
        for (at, (more, why)) in cases.into_iter().enumerate() {
            let mut trail = opened();
            tap(&mut trail, Kind::Button, PRIVATE);
            more(&mut trail);
            let said = trail.draft().err().unwrap_or_default();
            assert!(said.contains(why), "{at}: {said:?}");
            assert!(!said.contains("Mina"), "{said}");
        }
    }

    #[test]
    fn a_draft_begins_where_the_app_was_opened() {
        let mut trail = Trail::default();
        tap(&mut trail, Kind::Button, "New");
        assert!(trail.draft().is_err());
        trail.opened(Some(APP.into()));
        assert!(trail.draft().is_err());
        tap(&mut trail, Kind::Button, "New");
        trail.opened(Some(APP.into()));
        tap(&mut trail, Kind::Button, "Edit");
        assert_eq!(trail.draft().ok().unwrap().draft.lines.len(), 1);
        for _ in 0..MOST {
            tap(&mut trail, Kind::Button, "Edit");
        }
        assert!(trail.draft().err().unwrap().contains("more than 30"));
        trail.forget();
        assert!(trail.draft().is_err());
    }

    #[test]
    fn every_ordinary_name_is_small_and_there_once() {
        for (at, name) in ORDINARY.iter().enumerate() {
            assert_eq!(*name, name.to_lowercase());
            assert!(!ORDINARY[..at].contains(name), "{name}");
            assert!(!is_vague(name), "{name}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn names_are_forgotten_after_a_day() {
        let steps = Steps::default();
        steps.note(|trail| {
            trail.opened(Some(APP.into()));
            tap(trail, Kind::Button, PRIVATE);
        });
        steps.draft("call").unwrap();
        steps.note(Trail::forget);
        assert_eq!(steps.kept("call").unwrap().names, [PRIVATE]);
        assert!(steps.kept("other").is_none());
        tokio::time::advance(LONGEST).await;
        assert!(steps.kept("call").is_none());
    }
}
