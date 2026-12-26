//! Optional checks on the same network iPhone as the connection check.
//! No reading, app name or raw error goes into the status report.

use std::path::Path;

use serde::Serialize;

use crate::cli::{
    Asker,
    answer::{Answer, Ending, Request},
    saved::Address,
    setup::words::{Language, Line},
    terminal::{Terminal, is_yes},
};

#[derive(Debug, Default, Serialize)]
pub struct Checks {
    screen: Screen,
    input: Input,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "snake_case")]
enum Screen {
    #[default]
    Unchecked,
    NeedsNetworkPairing,
    Blocked,
    Unconfirmed,
    Read,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "snake_case")]
enum Input {
    #[default]
    Unchecked,
    NeedsOwner,
    NotSent,
    Unconfirmed,
    Verified,
}

impl Checks {
    pub async fn run(dir: &Path, address: &Address, try_seven: bool, terminal: &Terminal) -> Self {
        let mut asker = Asker::new(dir, address);
        let screen = match asker.ask(&Request::CheckScreen).await {
            Ok(Answer {
                outcome: Ending::Ok,
                reason: None,
                ..
            }) => Screen::Read,
            Ok(answer)
                if answer.reason.as_ref().is_some_and(|why| {
                    matches!(
                        why.code.as_str(),
                        "protected" | "taken_over" | "rules_unreadable"
                    )
                }) =>
            {
                Screen::Blocked
            }
            _ => Screen::Unconfirmed,
        };
        let mut checks = Self {
            screen,
            input: Input::Unchecked,
        };
        if !try_seven || !matches!(checks.screen, Screen::Read) {
            return checks;
        }
        let saved = || Address::load(dir).ok().flatten().as_ref() == Some(address);
        if !terminal.is_there() || !saved() {
            checks.input = Input::NeedsOwner;
            return checks;
        }
        terminal.forget_lines().await;
        terminal.say(&Line::TrySeven.into());
        if terminal.line().await.is_some_and(|line| is_yes(&line)) && saved() {
            checks.input = match asker.ask(&Request::TrySeven).await {
                Ok(Answer {
                    outcome: Ending::Sent,
                    done: Some(1),
                    calculator_changed: Some(true),
                    reason: None,
                    ..
                }) => Input::Verified,
                Ok(Answer {
                    outcome: Ending::NotSent,
                    ..
                }) => Input::NotSent,
                _ => Input::Unconfirmed,
            };
        }
        checks
    }

    pub fn unsupported() -> Self {
        Self {
            screen: Screen::NeedsNetworkPairing,
            ..Self::default()
        }
    }

    pub(super) fn lines(&self, language: Language) -> [String; 2] {
        let say = |en: &str, ko: &str| match language {
            Language::English => en.to_owned(),
            Language::Korean => ko.to_owned(),
        };
        let screen = match self.screen {
            Screen::Unchecked => say(
                "Screen reading not checked.",
                "화면 읽기는 확인하지 않았습니다.",
            ),
            Screen::Read => say(
                "This computer read the app screen.",
                "이 컴퓨터에서 앱 화면을 읽었습니다.",
            ),
            Screen::NeedsNetworkPairing => say(
                "Screen reading not checked. Use the paired iPhone over Tailscale without a runner.",
                "화면 읽기는 확인하지 않았습니다. 러너 없이 Tailscale로 페어링한 아이폰을 사용하세요.",
            ),
            Screen::Blocked => say(
                "Screen reading blocked. Check who has control and which apps you protect.",
                "화면 읽기가 차단됐습니다. 아이폰 사용을 멈춰 두었는지, 보호한 앱이 열려 있는지 확인하세요.",
            ),
            Screen::Unconfirmed => say(
                "Screen reading unconfirmed. Unlock the iPhone and open an unprotected app.",
                "화면 읽기를 확인하지 못했습니다. 잠금을 풀고 보호하지 않은 앱을 여세요.",
            ),
        };
        let input = match self.input {
            Input::Unchecked => say("Input not checked.", "실제 조작은 확인하지 않았습니다."),
            Input::NeedsOwner => say(
                "Input not checked. Run this in a terminal for the saved iPhone.",
                "실제 조작은 확인하지 않았습니다. 저장된 아이폰으로 터미널에서 실행하세요.",
            ),
            Input::NotSent => say(
                "No tap sent. Check that Calculator is open at zero with no calculation in progress.",
                "누르지 않았습니다. 계산기에 진행 중인 계산이 없고 0이 표시되는지 확인하세요.",
            ),
            Input::Unconfirmed => say(
                "Tap unconfirmed. Check Calculator before doing anything else.",
                "누른 결과를 확인하지 못했습니다. 먼저 계산기를 확인하세요.",
            ),
            Input::Verified => say(
                "After one tap, Calculator changed from zero to seven.",
                "한 번 누른 뒤 계산기 표시가 0에서 7로 바뀌었습니다.",
            ),
        };
        [screen, input]
    }
}
