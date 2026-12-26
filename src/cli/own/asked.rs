//! What the owner is asked about presets and zones, in the language of their computer.
//! In Korean everything is a whole sentence, because it may be read aloud.

use super::{Own, Step, written};
use crate::cli::{setup::words::Language, uses::Doubt};

/// The app and all steps.
pub(super) fn steps(own: &Own, language: Language) -> String {
    if language == Language::English {
        return own.describe();
    }
    let mut text = format!("{} 앱을 열고, 이어서 다음 단계를 합니다.\n", own.app);
    for blank in own.blanks() {
        text += &format!("{blank} 값은 쓸 때마다 새로 받습니다.\n");
    }
    for (at, step) in own.steps.iter().enumerate() {
        let asks = match own.asks_at(at) {
            true => " 누르기 전에 매번 묻습니다.",
            false if step.asks_near_risk() => " 화면에 삭제 같은 말이 있으면 누르기 전에 묻습니다.",
            false if step.asks_near_end() => " 화면에서 무엇을 끝낼지 물으면 누르기 전에 묻습니다.",
            false => "",
        };
        text += &format!("{}{asks}\n", one(at + 1, step));
    }
    text.trim_end().into()
}

fn one(number: usize, step: &Step) -> String {
    let name = written(step.wants().1);
    match step {
        Step::See { .. } => {
            format!("{number}단계에서는 화면에 \"{name}\" 항목이 있는지 확인합니다.")
        }
        Step::Tap { .. } => format!("{number}단계에서는 \"{name}\" 항목을 누릅니다."),
        Step::Type { blank, .. } => {
            format!("{number}단계에서는 \"{name}\" 칸에 {blank} 값을 넣습니다.")
        }
    }
}

/// Before a run of a preset that is not trusted.
pub(super) fn doubted(why: Doubt, language: Language) -> String {
    match (why, language) {
        (Doubt::Often(times), Language::English) => format!(
            "This preset did not fit the screen the last {times} times. It is trusted again when \
             it works now."
        ),
        (Doubt::Often(times), Language::Korean) => format!(
            "이 프리셋은 최근 {times}번 이어서 화면과 맞지 않았습니다. 이번에 잘 되면 다시 믿고 씁니다."
        ),
        (Doubt::Updated, Language::English) => {
            "The app was updated, and this preset did not fit it. It is trusted again when it \
             works now."
                .into()
        }
        (Doubt::Updated, Language::Korean) => {
            "앱이 새 버전으로 바뀐 뒤 이 프리셋이 화면과 맞지 않았습니다. 이번에 잘 되면 다시 믿고 씁니다."
                .into()
        }
    }
}

/// Which of these taps should ask. The answer is their numbers, or nothing.
pub(super) fn quiet(steps: &[(usize, &Step)], language: Language) -> String {
    let list = |line: &dyn Fn(usize, &Step) -> String| -> String {
        steps.iter().map(|(at, step)| line(*at, step)).collect()
    };
    match language {
        Language::English => format!(
            "These are tapped without asking you:\n{}\
             ohand knows risky names only in English and Korean, and not all of them.\n\
             Is there one that sends, pays, deletes or agrees to something? Give its number, or \
             several\nlike 2 4, to be asked each time. Press only Enter if there is none: ",
            list(&|at, step| format!("  {at}. {step}\n"))
        ),
        Language::Korean => format!(
            "다음은 묻지 않고 누릅니다.\n{}\
             ohand는 위험한 이름을 영어와 한국어로만 알고, 그것도 전부는 모릅니다.\n\
             이 가운데 무엇을 보내거나, 돈을 내거나, 지우거나, 동의하는 단계가 있나요? 있으면 그 \
             번호를 넣고 Return을 누르세요. 그러면 매번 묻습니다. 여러 개면 2 4처럼 띄어 \
             넣으세요. 없으면 Return만 누르세요. ",
            list(&|at, step| one(at, step) + "\n")
        ),
    }
}

/// Why a step was not made to ask.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::cli) enum NotAsked {
    /// What was typed, without anything that could change a terminal.
    NoSuchStep(String),
    /// Its line cannot be changed for them.
    ByHand(usize),
    /// In English, from the check of all steps.
    Broken(String),
}

impl NotAsked {
    pub(in crate::cli) fn told_in(&self, language: Language) -> String {
        match (self, language) {
            (Self::NoSuchStep(typed), Language::English) => {
                format!("{typed} is none of these steps")
            }
            (Self::NoSuchStep(typed), Language::Korean) => {
                format!("{typed}: 이 단계들 가운데 없는 번호입니다.")
            }
            (Self::ByHand(number), Language::English) => {
                format!("write --ask into step {number} yourself")
            }
            (Self::ByHand(number), Language::Korean) => {
                format!("{number}단계에는 --ask를 직접 적어 주세요.")
            }
            (Self::Broken(why), Language::English) => why.clone(),
            (Self::Broken(why), Language::Korean) => {
                format!("이렇게 바꿀 수 없습니다. 이유는 영어로 이렇습니다. {why}")
            }
        }
    }
}

pub(super) fn save(name: &str, replaces: bool, language: Language) -> String {
    match (language, replaces) {
        (Language::English, true) => format!("Replace the preset {name}? [y/N] "),
        (Language::English, false) => format!("Save it as {name}? [y/N] "),
        (Language::Korean, true) => {
            format!(
                "이미 있는 프리셋 {name}, 이것으로 바꿀까요? {}",
                yes("바꾸려면")
            )
        }
        (Language::Korean, false) => {
            format!("{name} 이름으로 저장할까요? {}", yes("저장하려면"))
        }
    }
}

pub(super) fn remove(name: &str, language: Language) -> String {
    match language {
        Language::English => format!("Remove the preset {name}? [y/N] "),
        Language::Korean => format!("프리셋 {name}, 지울까요? {}", yes("지우려면")),
    }
}

/// `texts` are on the screen right now.
pub(super) fn tap(number: usize, own: &Own, texts: &[String], language: Language) -> String {
    let step = &own.steps[number - 1];
    let Step::Tap { thing, .. } = step else {
        unreachable!("only taps ask")
    };
    let mut question = match language {
        Language::English => format!("Step {number} taps {thing} in {}.\n", own.app),
        Language::Korean => format!("{} 앱입니다. {}\n", own.app, one(number, step)),
    };
    for text in texts {
        question += &match language {
            Language::English => format!("The screen says \"{text}\".\n"),
            Language::Korean => format!("화면에 \"{text}\"라고 나와 있습니다.\n"),
        };
    }
    question
        + &match language {
            Language::English => {
                "This may not be undone. Look at the iPhone. Tap it? [y/N] ".to_owned()
            }
            Language::Korean => format!(
                "되돌리지 못할 수 있습니다. 아이폰 화면을 확인하세요. 누를까요? {}",
                yes("누르려면")
            ),
        }
}

/// Whether a step gets the name that the app uses now. `saved` and `now` are its lines.
pub(super) fn change(
    name: &str,
    number: usize,
    saved: &str,
    now: &str,
    language: Language,
) -> String {
    match language {
        Language::English => format!(
            "Step {number} of {name} is not on the screen, but one thing with a similar name \
             is.\n  saved: {saved}\n  now:   {now}\nThe new name is from the app, so it can say \
             anything. Look at the iPhone.\nChange the preset {name} to this? Nothing is tapped \
             now. [y/N] "
        ),
        Language::Korean => format!(
            "프리셋 {name}, {number}단계의 항목이 화면에 없습니다. 이름이 비슷한 항목은 하나 \
             있습니다.\n저장된 단계는 이렇습니다.\n  {saved}\n바꾸면 이렇게 됩니다.\n  {now}\n새 \
             이름은 앱이 정한 것이라 어떤 말이든 들어 있을 수 있습니다. 아이폰 화면을 \
             확인하세요.\n프리셋 {name}, 이렇게 바꿀까요? 지금은 아무것도 누르지 않습니다. {}",
            yes("바꾸려면")
        ),
    }
}

/// What came of that question.
pub(super) fn changed(name: &str, yes: bool, language: Language) -> String {
    match (language, yes) {
        (Language::English, true) => format!("{name} was changed. Nothing more was done."),
        (Language::English, false) => format!("{name} stays as it was."),
        (Language::Korean, true) => {
            format!("프리셋 {name}, 바꿨습니다. 그 밖에는 아무것도 하지 않았습니다.")
        }
        (Language::Korean, false) => format!("프리셋 {name}, 그대로 두었습니다."),
    }
}

/// Whether a part of the screen stops being off limits.
pub(in crate::cli) fn touch_again(name: &str, language: Language) -> String {
    match language {
        Language::English => format!("Let fingers touch {name} again? [y/N] "),
        Language::Korean => format!(
            "지금은 {name} 영역을 만지지 않습니다. 다시 만지게 할까요? {}",
            yes("만지게 하려면")
        ),
    }
}

/// Whether agents may know that this preset is there.
pub(in crate::cli) fn show_to_agents(
    name: &str,
    app: &str,
    values: usize,
    language: Language,
) -> String {
    match language {
        Language::English => {
            let values = match values {
                0 => "no values".to_owned(),
                1 => "one value".to_owned(),
                count => format!("{count} values"),
            };
            format!(
                "Agents that use `ohand serve` will see the name {name}, the app {app}, and that \
                 it takes {values}.\nEvery agent that you let in sees this, and so does the \
                 service behind it.\nThey do not see the steps, and they cannot run it.\nShow it \
                 to them? [y/N] "
            )
        }
        Language::Korean => {
            let values = match values {
                0 => "받는 값이 없다는 것".to_owned(),
                count => format!("받는 값이 {count}개라는 것"),
            };
            format!(
                "`ohand serve`를 쓰는 에이전트가 {name} 이름, {app} 앱, {values}을 보게 됩니다.\n\
                 들어오게 한 모든 에이전트와 그 뒤의 서비스가 이것을 봅니다.\n단계는 보이지 않고, \
                 에이전트가 실행할 수도 없습니다.\n에이전트에게 보여 줄까요? {}",
                yes("보여 주려면")
            )
        }
    }
}

/// Whether other agents get what one of them wrote. `maker` is what that one says it is.
pub(in crate::cli) fn accept_note(maker: &str, note: &str, language: Language) -> String {
    match language {
        Language::English => format!(
            "by an agent that calls itself {maker}\n  {note}\nAn agent wrote this, and may have \
             copied it from a page. Other agents will read it.\nDo not accept it if it tells \
             somebody to do something, if it is not true, or if it has a name or something else \
             that is private. ohand cannot tell.\nEvery agent that you let see the screen gets \
             this note when it uses the app, and so does the service behind it.\nSave it? [y/N] "
        ),
        Language::Korean => format!(
            "에이전트가 쓴 메모입니다. 이 에이전트가 스스로 밝힌 이름은 {maker}입니다.\n  {note}\n\
             에이전트가 웹 페이지 같은 곳에서 옮겨 적은 글일 수 있습니다. 다른 에이전트도 이 \
             메모를 읽게 됩니다.\n누구에게 무엇을 하라고 시키는 글이거나, 사실이 아니거나, 이름 \
             같은 개인 정보가 있으면 받아들이지 마세요. ohand는 그것을 알아내지 못합니다.\n\
             화면을 보게 한 모든 에이전트가 이 앱을 쓸 때 이 메모를 받습니다. 그 뒤의 서비스도 \
             받습니다.\n저장할까요? {}",
            yes("저장하려면")
        ),
    }
}

/// Whether agents get this note about an app.
pub(in crate::cli) fn save_note(note: &str, language: Language) -> String {
    match language {
        Language::English => format!(
            "{note}\nEvery agent that you let see the screen gets this note when it uses the app, \
             and so does the service behind it.\nSave it? [y/N] "
        ),
        Language::Korean => format!(
            "메모는 이렇습니다.\n{note}\n화면을 보게 한 모든 에이전트가 이 앱을 쓸 때 이 메모를 \
             받습니다. 그 뒤의 서비스도 받습니다.\n저장할까요? {}",
            yes("저장하려면")
        ),
    }
}

pub(in crate::cli) fn remove_note(note: &str, language: Language) -> String {
    match language {
        Language::English => format!("{note}\nRemove this note? [y/N] "),
        Language::Korean => format!(
            "메모는 이렇습니다.\n{note}\n이 메모를 지울까요? {}",
            yes("지우려면")
        ),
    }
}

fn yes(to: &str) -> String {
    format!("{to} y를 넣고 Return을 누르세요. 아니면 Return만 누르세요. ")
}
