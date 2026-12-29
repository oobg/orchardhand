//! What the iPhone reads aloud, in the language of the request.

use serde::Serialize;

use super::Reply;
use crate::{
    cli::{
        reason::Code,
        setup::words::Language::{self, English, Korean},
    },
    serve::handover::LetGo,
};

/// For a shortcut that does different things. The words stay the same between versions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Everything was sent.
    Done,
    /// An agent answered, whatever it says.
    Answered,
    /// It goes on. "Status" says how.
    Started,
    /// No agent listens. It waits for one for 5 minutes.
    Kept,
    /// Nothing was done.
    Failed,
    /// Something may have been done.
    Unclear,
    /// The owner has control now.
    Stopped,
    /// An answer to "status" or "repeat".
    Told,
}

/// No `Debug`, because it can hold what an agent says about the request.
#[derive(Clone)]
pub enum Said {
    Nothing,
    TooLong,
    WrongKey,
    NotUnderstood,
    NoSettings,
    YouHaveControl,
    Several,
    Similar(String),
    Elsewhere,
    Unknown {
        near: Option<String>,
    },
    Full,
    Kept {
        near: Option<String>,
    },
    PassedOn,
    NobodyCame,
    Unclear,
    Agent(String),
    AgentWorks,
    /// The same was asked for before.
    StillWaits,
    TurnedOff,
    /// To stop everything, or a request.
    StopWhat,
    Waits(usize),
    Damaged(String),
    NeedsValue(String),
    SeveralValues(String),
    NotFitting(String),
    Pretend,
    Running(String),
    Busy(String),
    Done(String),
    Partly(String, Option<Code>),
    Unsure(String),
    Failed(String, Option<Code>),
    Stopped,
    Control(LetGo),
    NoControl {
        is_blocked: bool,
    },
    Last(String),
    NoLast,
    Idle,
}

impl Said {
    pub fn reply(&self, language: Language) -> Reply {
        Reply {
            state: self.state(),
            say: match language {
                English => self.in_english(),
                Korean => self.in_korean(),
            },
        }
    }

    fn state(&self) -> State {
        match self {
            Self::Done(_) => State::Done,
            Self::Agent(_) => State::Answered,
            Self::Running(_) | Self::PassedOn | Self::AgentWorks => State::Started,
            Self::Kept { .. } | Self::StillWaits | Self::Waits(_) => State::Kept,
            Self::Partly(..) | Self::Unsure(_) | Self::Unclear => State::Unclear,
            Self::NoControl { .. } => State::Unclear,
            Self::Stopped | Self::Control(_) => State::Stopped,
            Self::Last(_) | Self::NoLast | Self::Idle => State::Told,
            Self::Nothing
            | Self::TooLong
            | Self::WrongKey
            | Self::NotUnderstood
            | Self::NoSettings
            | Self::YouHaveControl
            | Self::Several
            | Self::Similar(_)
            | Self::Elsewhere
            | Self::Unknown { .. }
            | Self::Full
            | Self::NobodyCame
            | Self::TurnedOff
            | Self::StopWhat
            | Self::Damaged(_)
            | Self::NeedsValue(_)
            | Self::SeveralValues(_)
            | Self::NotFitting(_)
            | Self::Pretend
            | Self::Busy(_)
            | Self::Failed(..) => State::Failed,
        }
    }

    fn in_english(&self) -> String {
        let near = |near: &Option<String>| {
            let near = near
                .as_ref()
                .map(|name| format!(" You have a preset called {name}."));
            near.unwrap_or_default()
        };
        match self {
            Self::Nothing => "I heard nothing.".into(),
            Self::TooLong => "That was too long. Say it in one or two sentences.".into(),
            Self::WrongKey => "Nothing was done. The address in this shortcut is not valid any \
                               more. Run ohand ask on at the computer."
                .into(),
            Self::NotUnderstood => "Nothing was done. This shortcut does not send the text the \
                                    right way."
                .into(),
            Self::NoSettings => "Nothing was done. ohand cannot read its settings. Check the \
                                 computer."
                .into(),
            Self::YouHaveControl => "You have control, so ohand does nothing. Run ohand give at \
                                     the computer to go on."
                .into(),
            Self::Elsewhere => "You already asked. Say status in the other shortcut.".into(),
            Self::Similar(name) => format!("Did you mean {name}? Say the full name. Nothing ran."),
            Self::Several => "Nothing was done. Several presets have this name.".into(),
            Self::Unknown { near: name } => format!(
                "Nothing was done. No preset has this name, and you have chosen no agent for \
                 other requests.{}",
                near(name)
            ),
            Self::Full => "Nothing was done. Too many requests are waiting already.".into(),
            Self::Kept { near: name } => format!(
                "No agent is listening. I keep this for 5 minutes. Open your assistant and ask it \
                 to check for requests.{}",
                near(name)
            ),
            Self::PassedOn => "Your agent was told. Ask for the status to hear more.".into(),
            Self::NobodyCame => "Nothing was done. No agent came for your request in time.".into(),
            Self::Unclear => {
                "The agent did not say how it ended. I do not know whether it was done.".into()
            }
            Self::Agent(text) => marked(text, MARKS[0]),
            Self::AgentWorks => "Your agent is working on it.".into(),
            Self::StopWhat => "Nothing was stopped, and nobody was told. To stop, say only: stop. \
                               If you want something else, say it in other words, such as: turn \
                               off the music."
                .into(),
            Self::StillWaits => "You asked for this already. It still waits for an agent.".into(),
            Self::TurnedOff => "This request was dropped, because asking by voice was turned off \
                                or has a new address."
                .into(),
            Self::Waits(1) => "One request is waiting for an agent.".into(),
            Self::Waits(count) => format!("{count} requests are waiting for an agent."),
            Self::Damaged(name) => format!("Nothing was done. The preset {name} is damaged."),
            Self::NeedsValue(name) => {
                format!("Nothing was done. Say {name} followed by the text to type.")
            }
            Self::SeveralValues(name) => format!(
                "Nothing was done. {name} needs more than one text. Run it at the computer."
            ),
            Self::NotFitting(name) => format!(
                "Nothing was done. {name} did not fit its app the last times. Run it once at the \
                 computer. When it works there, it works by voice again."
            ),
            Self::Pretend => "Nothing was done. The server uses a pretend iPhone.".into(),
            Self::Running(name) => {
                format!("{name} is running. Ask for the status, or say stop.")
            }
            Self::Busy(name) => format!("Nothing was done, because {name} is still running."),
            Self::Done(name) => format!("{name}: all steps were done."),
            Self::Partly(name, code) => {
                format!("{name}: only a part was done.{}", why_english(*code))
            }
            Self::Unsure(name) => {
                format!("{name}: I do not know whether it was done. Check the iPhone.")
            }
            Self::Failed(name, code) => {
                format!("{name}: no step was done.{}", why_english(*code))
            }
            Self::Stopped => "It was stopped. A part may have been done.".into(),
            Self::Control(let_go) => {
                let rest = match let_go {
                    LetGo::Released => "Nothing is held down.",
                    LetGo::NotConfirmed => "But a finger or key may still be held down.",
                    LetGo::NoAnswer
                    | LetGo::NoServer
                    | LetGo::NoAnswerFromCommands
                    | LetGo::Unknown => "But the last action may not have stopped yet.",
                };
                format!(
                    "Stopped. You have control. {rest} Run ohand give at the computer to go on."
                )
            }
            Self::NoControl { is_blocked: true } => "You do not have control yet, but agents can \
                                                     send nothing now. Check the computer."
                .into(),
            Self::NoControl { is_blocked: false } => {
                "You may not have control. Agents may go on. Check the computer.".into()
            }
            Self::Last(text) => format!("Nothing is running. The last answer was: {text}"),
            Self::NoLast => "There is nothing to repeat.".into(),
            Self::Idle => "Nothing is running.".into(),
        }
    }

    fn in_korean(&self) -> String {
        let near = |near: &Option<String>| {
            let near = near
                .as_ref()
                .map(|name| format!(" 비슷한 이름으로 {name} 프리셋이 있어요."));
            near.unwrap_or_default()
        };
        match self {
            Self::Nothing => "들린 말이 없어요.".into(),
            Self::TooLong => "너무 길어요. 한두 문장으로 말해 주세요.".into(),
            Self::WrongKey => "아무것도 하지 않았어요. 단축어의 주소를 이제 쓸 수 없어요. \
                               컴퓨터에서 ohand ask on을 실행해 주세요."
                .into(),
            Self::NotUnderstood => {
                "아무것도 하지 않았어요. 단축어가 말을 보내는 방식이 맞지 않아요.".into()
            }
            Self::NoSettings => {
                "아무것도 하지 않았어요. ohand 설정을 읽을 수 없어요. 컴퓨터를 확인해 주세요."
                    .into()
            }
            Self::YouHaveControl => "지금은 직접 쓰는 중이라 ohand가 아무것도 하지 않아요. 다시 \
                                     맡기려면 컴퓨터에서 ohand give를 실행해 주세요."
                .into(),
            Self::Elsewhere => "이미 부탁한 일이에요. 다른 단축어에서 상태를 물어보세요.".into(),
            Self::Similar(name) => {
                format!("{name}을 뜻하셨나요? 이름을 다시 말해 주세요. 실행하지 않았어요.")
            }
            Self::Several => "아무것도 하지 않았어요. 이름이 같은 프리셋이 여러 개예요.".into(),
            Self::Unknown { near: name } => format!(
                "아무것도 하지 않았어요. 이 이름의 프리셋이 없고, 다른 부탁을 맡을 에이전트도 \
                 정하지 않았어요.{}",
                near(name)
            ),
            Self::Full => "아무것도 하지 않았어요. 기다리는 부탁이 너무 많아요.".into(),
            Self::Kept { near: name } => format!(
                "듣고 있는 에이전트가 없어요. 5분 동안 갖고 있을게요. 비서 앱을 열어 부탁을 \
                 확인하라고 해 주세요.{}",
                near(name)
            ),
            Self::PassedOn => "에이전트에게 알렸어요. 상태라고 말하면 더 알려 드려요.".into(),
            Self::NobodyCame => {
                "아무것도 하지 않았어요. 시간 안에 부탁을 가져간 에이전트가 없어요.".into()
            }
            Self::Unclear => "에이전트가 결과를 알려 주지 않아서, 끝났는지 알 수 없어요.".into(),
            Self::Agent(text) => marked(text, MARKS[1]),
            Self::AgentWorks => "에이전트가 하고 있어요.".into(),
            Self::StopWhat => {
                "아무것도 멈추지 않았고, 부탁도 전하지 않았어요. 멈추려면 멈춰 라고만 \
                               말하세요. 다른 부탁이면 음악 꺼 줘처럼 다르게 말해 주세요."
                    .into()
            }
            Self::StillWaits => "이미 부탁한 일이에요. 아직 에이전트를 기다려요.".into(),
            Self::TurnedOff => "말로 부탁하기를 끄거나 주소를 바꿔서, 이 부탁은 지웠어요.".into(),
            Self::Waits(count) => format!("부탁 {count}개가 에이전트를 기다려요."),
            Self::Damaged(name) => {
                format!("아무것도 하지 않았어요. {name} 프리셋이 손상됐어요.")
            }
            Self::NeedsValue(name) => {
                format!("아무것도 하지 않았어요. {name} 뒤에 입력할 글을 이어서 말해 주세요.")
            }
            Self::SeveralValues(name) => format!(
                "아무것도 하지 않았어요. {name}에는 입력할 글이 여러 개예요. 컴퓨터에서 실행해 주세요."
            ),
            Self::NotFitting(name) => format!(
                "아무것도 하지 않았어요. {name} 프리셋이 요즘 앱 화면과 맞지 않았어요. 컴퓨터에서 한 번 \
                 실행해 주세요. 잘 되면 다시 말로 할 수 있어요."
            ),
            Self::Pretend => "아무것도 하지 않았어요. 서버가 가짜 아이폰을 쓰고 있어요.".into(),
            Self::Running(name) => {
                format!("{name}, 하고 있어요. 상태를 물어보거나 멈추라고 할 수 있어요.")
            }
            Self::Busy(name) => {
                format!("아무것도 하지 않았어요. {name} 프리셋이 아직 끝나지 않았어요.")
            }
            Self::Done(name) => format!("{name}, 모든 단계를 마쳤어요."),
            Self::Partly(name, code) => format!("{name}, 일부만 했어요.{}", why_korean(*code)),
            Self::Unsure(name) => {
                format!("{name}, 끝났는지 알 수 없어요. 아이폰을 확인해 주세요.")
            }
            Self::Failed(name, code) => {
                format!("{name}, 한 단계도 하지 못했어요.{}", why_korean(*code))
            }
            Self::Stopped => "멈췄어요. 일부는 이미 됐을 수 있어요.".into(),
            Self::Control(let_go) => {
                let rest = match let_go {
                    LetGo::Released => "눌린 채로 남은 것은 없어요.",
                    LetGo::NotConfirmed => "하지만 손가락이나 키가 아직 눌려 있을 수 있어요.",
                    LetGo::NoAnswer
                    | LetGo::NoServer
                    | LetGo::NoAnswerFromCommands
                    | LetGo::Unknown => "하지만 마지막 동작은 아직 안 멈췄을 수 있어요.",
                };
                format!(
                    "멈췄어요. 이제 직접 쓸 수 있어요. {rest} 다시 맡기려면 컴퓨터에서 ohand give를 \
                     실행해 주세요."
                )
            }
            Self::NoControl { is_blocked: true } => "아직 아이폰을 되찾지 못했지만, 에이전트도 \
                                                     아무것도 할 수 없어요. 컴퓨터를 확인해 주세요."
                .into(),
            Self::NoControl { is_blocked: false } => "못 멈췄을 수 있어요. 에이전트가 계속할 수 \
                                                      있으니 컴퓨터를 확인해 주세요."
                .into(),
            Self::Last(text) => format!("지금 하는 일은 없어요. 마지막 답은 이거였어요. {text}"),
            Self::NoLast => "다시 말할 답이 없어요.".into(),
            Self::Idle => "지금 하는 일은 없어요.".into(),
        }
    }
}

/// Before and after what an agent says. Nobody can see who says it, and an agent could say
/// that everything stopped.
const MARKS: [(&str, &str); 2] = [
    ("Your agent says:", "End of your agent's answer."),
    ("에이전트의 답이에요.", "여기까지가 에이전트의 답이에요."),
];

fn marked(text: &str, (before, after): (&str, &str)) -> String {
    let stop = match text.ends_with(['.', '!', '?', '。', '…']) {
        true => "",
        false => ".",
    };
    format!("{before} {text}{stop} {after}")
}

/// Whether an agent says one of the marks itself. Only what can be heard counts.
pub fn has_mark(text: &str) -> bool {
    let heard = |text: &str| -> String {
        let text = super::plain(text);
        text.chars().filter(|c| c.is_alphanumeric()).collect()
    };
    let text = heard(text);
    let mut marks = MARKS.iter().flat_map(|(before, after)| [before, after]);
    marks.any(|mark| text.contains(&heard(mark)))
}

/// An answer that nobody heard, when the same was asked for again.
pub fn before(reply: Reply, language: Language) -> Reply {
    let say = &reply.say;
    let say = match language {
        English => format!(
            "This is the answer from before. I did nothing again. Say it once more to do it \
             again. {say}"
        ),
        Korean => format!(
            "전에 부탁한 일의 답이에요. 다시 하지는 않았어요. 다시 하려면 한 번 더 말해 주세요. {say}"
        ),
    };
    Reply { say, ..reply }
}

/// With a space before it. Without anything from the screen.
fn why_english(code: Option<Code>) -> &'static str {
    match code {
        Some(Code::NeedsPerson) => {
            " A step asks you first, and that does not work by voice. Run it at the computer."
        }
        Some(Code::TakenOver | Code::Stopped) => " It was stopped.",
        Some(Code::ScreenDiffers) => " The app shows something else than the preset expects.",
        Some(Code::Locked) => " The iPhone is locked.",
        Some(Code::Protected) => " A protected app is in the way.",
        Some(Code::NotConnected | Code::Timeout) => " The iPhone does not answer.",
        _ => " Check the iPhone.",
    }
}

fn why_korean(code: Option<Code>) -> &'static str {
    match code {
        Some(Code::NeedsPerson) => {
            " 먼저 물어봐야 하는 단계가 있는데 말로는 허락할 수 없어요. 컴퓨터에서 실행해 주세요."
        }
        Some(Code::TakenOver | Code::Stopped) => " 도중에 멈췄어요.",
        Some(Code::ScreenDiffers) => " 앱 화면이 프리셋과 달라요.",
        Some(Code::Locked) => " 아이폰이 잠겨 있어요.",
        Some(Code::Protected) => " 보호된 앱이 열려 있어요.",
        Some(Code::NotConnected | Code::Timeout) => " 아이폰이 답하지 않아요.",
        _ => " 아이폰을 확인해 주세요.",
    }
}
