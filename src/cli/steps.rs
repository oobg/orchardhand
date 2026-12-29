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
    collections::{VecDeque, hash_map::RandomState},
    hash::BuildHasher,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::{
    answer::{Answer, Ending, Go, Key, Keyboard, Move, Press, Request},
    history::Since,
    own,
};
use crate::{
    control::tree::names_a_secret,
    elements::{Kind, Named, OF_A_CODE, may_be_of_a_code},
    risk::{Asks, asks, is_vague},
};

/// As many as a preset may have.
pub(super) const MOST: usize = 30;
/// How many drafts of each maker are remembered with their names, and for how long.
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

/// Three times is no accident any more. Chosen, not measured.
const OFTEN: u32 = 3;
/// One tap is no routine.
const LEAST: usize = 2;
/// How many tasks are remembered for that.
const TASKS: usize = 50;

/// Which tasks were done several times, so that one can be offered as a preset. Only in
/// memory, and only marks that nobody can turn back into names.
#[derive(Clone, Default)]
pub(crate) struct Repeated(Arc<Mutex<Counted>>);

#[derive(Default)]
struct Counted {
    marks: RandomState,
    /// `None` while the history is off, and then nothing counts.
    since: Option<Since>,
    /// The one that was done last comes first.
    tasks: VecDeque<Task>,
}

struct Task {
    mark: u64,
    count: u32,
    /// Once is enough.
    is_offered: bool,
}

impl Repeated {
    fn counted(&self) -> MutexGuard<'_, Counted> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// With another time, it begins again.
    fn count_since(&self, since: Option<Since>) {
        let mut counted = self.counted();
        if counted.since != since {
            counted.since = since;
            counted.tasks.clear();
        }
    }

    /// This task is over.
    fn done(&self, task: &Kept) {
        if task.draft.lines.len() < LEAST {
            return;
        }
        let mut counted = self.counted();
        let mark = counted
            .marks
            .hash_one((&task.draft.app, &task.draft.lines, &task.names));
        let known = counted.tasks.iter().position(|task| task.mark == mark);
        let mut task = known
            .and_then(|at| counted.tasks.remove(at))
            .unwrap_or(Task {
                mark,
                count: 0,
                is_offered: false,
            });
        task.count = task.count.saturating_add(1);
        counted.tasks.push_front(task);
        counted.tasks.truncate(TASKS);
    }

    /// How often it was done with this time, when that is to be said now.
    fn offers(&self, task: &Kept) -> Option<u32> {
        let mut counted = self.counted();
        let mark = counted
            .marks
            .hash_one((&task.draft.app, &task.draft.lines, &task.names));
        let known = counted.tasks.iter_mut().find(|task| task.mark == mark)?;
        let count = known.count.saturating_add(1);
        let offers = count >= OFTEN && !std::mem::replace(&mut known.is_offered, count >= OFTEN);
        offers.then_some(count)
    }
}

/// The steps since an app was opened.
#[derive(Default)]
pub(crate) struct Trail {
    repeated: Repeated,
    /// What counted when the app was opened. A task from before that does not count.
    since: Option<Since>,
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
pub(crate) const SWIPED: &str = "a preset cannot swipe";
pub(crate) const IN_BATCH: &str = "it was in a batch";
const ELSEWHERE: &str = "a preset stays in one app, and this step does not";

impl Trail {
    /// These steps are not the whole way any more, because someone else used the iPhone.
    pub fn forget(&mut self) {
        // What was done until then worked, if it can be a draft.
        if self.counts()
            && let Ok(task) = self.draft("")
        {
            self.repeated.done(&task);
        }
        *self = Self {
            repeated: self.repeated.clone(),
            ..Self::default()
        };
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
        self.since = self.repeated.counted().since;
        self.app = app;
    }

    /// Whether the history was on all the time since the app was opened.
    fn counts(&self) -> bool {
        self.since.is_some() && self.since == self.repeated.counted().since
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

    /// Nobody can tell whether it arrived, or only a part of it did.
    pub fn unclear(&mut self) {
        self.other(UNCLEAR);
    }

    /// It led to another app.
    pub fn elsewhere(&mut self) {
        self.other(ELSEWHERE);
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
        if let Request::Link { .. } | Request::Follow { .. } = request {
            return self.forget();
        }
        if answer.outcome != Ending::Sent {
            return self.other(UNCLEAR);
        }
        match request {
            Request::TapNamed { press, .. }
            | Request::Pick { press, .. }
            | Request::TapSpot { press, .. } => self.tapped(*press),
            Request::Type {
                multiline: true, ..
            }
            | Request::Type { paste: true, .. } => {
                self.other("a preset cannot press Return or replace the clipboard")
            }
            Request::Type { keyboard, .. } => self.typed(*keyboard),
            Request::TypeRead { .. } => self.typed(None),
            Request::Tap { .. } | Request::TapBeside { .. } => {
                self.other("it tapped a place. Tap by name instead, with `ohand tap --name`");
            }
            Request::TapInside { .. } => self.other("a preset does not know your zones"),
            Request::Swipe { .. } | Request::SwipeRead { .. } => self.other(SWIPED),
            Request::Slide { .. } => self.other("a preset cannot move a slider"),
            Request::Login { .. } => self.other("a preset never types a password"),
            Request::Go { to: Go::Home, .. }
            | Request::Key {
                key: Key::Home | Key::Lock,
                ..
            } => self.left(),
            Request::Go { .. } => self.other(ELSEWHERE),
            Request::Key { .. } => self.other("a preset cannot press keys"),
            Request::Batch { steps, .. } | Request::Taps { steps, .. } => self.batch(steps),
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
                Move::Swipe { .. } => self.other(SWIPED),
                // A new kind of step may not go missing either.
                _ => self.other(IN_BATCH),
            }
        }
    }

    /// The app of the task, by which the owner can protect it.
    pub fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// `how` says how a task begins.
    fn draft(&self, how: &str) -> Result<Kept, String> {
        if self.is_open {
            return Err("the last command still runs, or was stopped halfway".into());
        }
        let app = self.app.clone().filter(|_| !self.steps.is_empty());
        let app = app.ok_or_else(|| format!("there are no steps to keep. {how}"))?;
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
            if matches!(did, Did::Tap(..)) && may_be_of_a_code(Some(&app), name) {
                return Err(not(OF_A_CODE));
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

impl Kept {
    /// With the names in them.
    fn lines(&self) -> Vec<String> {
        let fill = |line: &String| {
            let names = self.names.iter().enumerate();
            names.fold(line.clone(), |line, (at, name)| {
                line.replace(&quoted(&blank(at)), &quoted(name))
            })
        };
        self.draft.lines.iter().map(fill).collect()
    }
}

/// It can end up in a log, so the names stay out.
impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = self.names.len();
        write!(f, "Kept({:?}, {names} names)", self.draft)
    }
}

#[derive(Default)]
struct Inner {
    trail: Trail,
    /// Ordinary names of taps, with the numbers of their inputs.
    tapped: VecDeque<(u64, String)>,
    drafts: VecDeque<Remembered>,
}

/// A draft with its names.
struct Remembered {
    name: String,
    /// The connection of the agent that made it. `None` for the commands.
    maker: Option<String>,
    since: Instant,
    kept: Kept,
}

const BY_COMMAND: &str = "Begin a task with `ohand open`, tap with `ohand tap --name`, and make the \
                          draft right after the task";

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

    /// The app of the task.
    pub fn app(&self) -> Option<String> {
        self.inner().trail.app().map(Into::into)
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

    /// Counts together with what this user did before.
    pub fn counting(repeated: &Repeated) -> Self {
        let steps = Self::default();
        steps.inner().trail.repeated = repeated.clone();
        steps
    }

    /// Before a step is noted: what the owner allows to be counted now.
    pub fn count_since(&self, since: Option<Since>) {
        self.inner().trail.repeated.count_since(since);
    }

    /// How often this task was done, right after its last step and only once for each task.
    /// `has` says whether there is a preset of these steps already.
    pub fn offers(&self, has: impl FnOnce(&str, &[String]) -> bool) -> Option<u32> {
        let trail = &self.inner().trail;
        if !trail.counts() {
            return None;
        }
        let task = trail.draft("").ok()?;
        let count = trail.repeated.offers(&task)?;
        (!has(&task.draft.app, &task.lines())).then_some(count)
    }

    /// A draft of the steps so far, or why there can be none.
    pub fn draft(&self, name: &str) -> Result<Draft, String> {
        let kept = self.kept_so_far(BY_COMMAND)?;
        Ok(self.remember(name, None, kept))
    }

    /// The same without remembering it.
    pub fn kept_so_far(&self, how: &str) -> Result<Kept, String> {
        self.inner().trail.draft(how)
    }

    /// Keeps the names for the owner, who may accept the draft. One maker cannot push out
    /// what another one made.
    pub fn remember(&self, name: &str, maker: Option<&str>, kept: Kept) -> Draft {
        let draft = kept.draft.clone();
        let mut inner = self.inner();
        inner.drafts.push_front(Remembered {
            name: name.into(),
            maker: maker.map(Into::into),
            since: Instant::now(),
            kept,
        });
        let (mut at, mut of_maker) = (0, 0);
        inner.drafts.retain(|draft| {
            at += 1;
            of_maker += usize::from(draft.maker.as_deref() == maker);
            let is_new = at == 1;
            let is_too_many = draft.maker.as_deref() == maker && of_maker > DRAFTS;
            is_new || draft.name != name && !is_too_many && draft.since.elapsed() < LONGEST
        });
        draft
    }

    /// The draft of this name with the names in it, while it is remembered.
    pub fn kept(&self, name: &str) -> Option<Kept> {
        let mut inner = self.inner();
        inner.drafts.retain(|draft| draft.since.elapsed() < LONGEST);
        let mut drafts = inner.drafts.iter();
        let found = drafts.find(|draft| draft.name == name);
        found.map(|draft| draft.kept.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::history;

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
        let kept = trail.draft(BY_COMMAND).ok().unwrap();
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
        let cases: [(Do, &str); 17] = [
            (|t| tap(t, Kind::SearchField, ""), "has none"),
            (|t| t.other("it tapped a place"), "place"),
            (|t| t.other(UNCLEAR), "arrived"),
            (|t| tap(t, Kind::Button, "OK"), "question"),
            (|t| tap(t, Kind::Button, "8"), "one digit"),
            (|t| tap(t, Kind::Key, " ８ "), "one digit"),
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
            let said = trail.draft(BY_COMMAND).err().unwrap_or_default();
            assert!(said.contains(why), "{at}: {said:?}");
            assert!(!said.contains("Mina"), "{said}");
        }
    }

    #[test]
    fn a_task_is_offered_once_when_it_was_done_three_times() {
        let steps = Steps::default();
        steps.count_since(Some(Since::ALWAYS));
        let step = |name: &str| {
            steps.note(|trail| tap(trail, Kind::Button, name));
            steps.offers(|_, _| false)
        };
        let begin = || steps.note(|trail| trail.opened(Some(APP.into())));
        let task = |person: &str| {
            begin();
            (step(person), step("Call"))
        };
        assert_eq!(task(PRIVATE), (None, None));
        // Another person is another task, and so is a part of it.
        assert_eq!(task("Somebody"), (None, None));
        begin();
        step(PRIVATE);
        // One that was not finished, and one in between that no preset can do.
        begin();
        step(PRIVATE);
        steps.note(|trail| {
            tap(trail, Kind::Button, "Call");
            trail.other(SWIPED);
        });
        assert_eq!(task(PRIVATE), (None, None));
        assert_eq!(task(PRIVATE), (None, Some(3)));
        assert_eq!(task(PRIVATE), (None, None));
        // Somebody else used the iPhone in between, which another task shares.
        steps.note(Trail::forget);
        assert_eq!(task("Somebody"), (None, None));
        let same = Steps::counting(&steps.inner().trail.repeated);
        steps.note(Trail::forget);
        same.note(|trail| {
            trail.opened(Some(APP.into()));
            tap(trail, Kind::Button, "Somebody");
            tap(trail, Kind::Button, "Call");
        });
        let mut there = Vec::new();
        let offer = same.offers(|app, lines| {
            assert_eq!(app, APP);
            there = lines.to_vec();
            true
        });
        assert_eq!(offer, None);
        assert_eq!(there[0], r#"tap --type button --name="Somebody""#);
    }

    #[test]
    fn nothing_is_counted_while_the_history_is_off() {
        let store = crate::serve::state::temporary();
        let dir = store.dir();
        let steps = Steps::default();
        let step = |name: &str| {
            steps.count_since(history::since(dir));
            steps.note(|trail| tap(trail, Kind::Button, name));
            steps.offers(|_, _| false)
        };
        let open = || {
            steps.count_since(history::since(dir));
            steps.note(|trail| trail.opened(Some(APP.into())));
        };
        let task = || {
            open();
            step("Search");
            step("Call")
        };
        assert_eq!([task(), task()], [None, None]);
        // Nobody did anything while it was off, and still it begins again.
        history::switch(dir, false).unwrap();
        history::switch(dir, true).unwrap();
        assert_eq!([task(), task(), task()], [None, None, Some(3)]);
        history::switch(dir, false).unwrap();
        assert_eq!([task(), task(), task(), task()], [None; 4]);
        // One that began before it was on does not count either.
        open();
        step("Search");
        history::switch(dir, true).unwrap();
        assert_eq!(step("Call"), None);
        assert_eq!([task(), task(), task()], [None, None, Some(3)]);
        // As often as that is, and however soon after another.
        for _ in 0..3 {
            history::clear(dir).unwrap();
            assert_eq!([task(), task(), task()], [None, None, Some(3)]);
        }
    }

    #[test]
    fn a_draft_holds_a_key_with_one_digit_only_in_calculator() {
        const CALCULATOR: &str = "com.apple.calculator";
        for (app, name, is_kept) in [
            (APP, "8", false),
            (APP, "3 items", true),
            (CALCULATOR, "8", true),
        ] {
            let mut trail = Trail::default();
            trail.opened(Some(app.into()));
            aim(&mut trail, app, Kind::Button, name, None);
            trail.ends();
            trail.tapped(Press::Once);
            let kept = trail.draft(BY_COMMAND);
            assert_eq!(kept.is_ok(), is_kept, "{app}: {name}");
            if let Err(why) = kept {
                assert!(why.contains("Ask the person"), "{why}");
                assert!(!why.contains('8'), "{why}");
            }
        }
    }

    #[test]
    fn a_draft_begins_where_the_app_was_opened() {
        let mut trail = Trail::default();
        tap(&mut trail, Kind::Button, "New");
        assert!(trail.draft(BY_COMMAND).is_err());
        trail.opened(Some(APP.into()));
        assert!(trail.draft(BY_COMMAND).is_err());
        tap(&mut trail, Kind::Button, "New");
        trail.opened(Some(APP.into()));
        tap(&mut trail, Kind::Button, "Edit");
        assert_eq!(trail.draft(BY_COMMAND).ok().unwrap().draft.lines.len(), 1);
        for _ in 0..MOST {
            tap(&mut trail, Kind::Button, "Edit");
        }
        assert!(
            trail
                .draft(BY_COMMAND)
                .err()
                .unwrap()
                .contains("more than 30")
        );
        trail.forget();
        assert!(trail.draft(BY_COMMAND).is_err());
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
