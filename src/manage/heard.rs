//! What the owner has to know after a command that gives something away or ends it.
//! Agents and scripts get the English lines. The Korean ones are whole sentences,
//! because they may be read aloud.

use orchardhand::{
    cli::setup::words::Language::{self, English, Korean},
    serve::state::Rights,
};

pub fn give(language: Language) -> String {
    match language {
        English => "Let agents use your iPhone again? [y/N] ",
        Korean => {
            "에이전트가 아이폰을 다시 쓰게 할까요? 허용하려면 y를 입력하고 Return을 누르세요. "
        }
    }
    .into()
}

pub fn guide(language: Language) -> String {
    match language {
        English => "Let agents open Settings and read part of it? [y/N] ",
        Korean => "에이전트가 설정 앱을 열고 일부를 읽게 할까요? 허용하려면 y를 입력하고 Return을 누르세요. ",
    }.into()
}

pub fn remove(app: &str, language: Language) -> String {
    match language {
        English => format!("Stop protecting {app} and let agents use it? [y/N] "),
        Korean => format!(
            "{app} 앱의 보호를 풀고 에이전트가 쓰게 할까요? 허용하려면 y를 입력하고 Return을 누르세요. "
        ),
    }
}

/// Before the key, which is on the next line.
pub fn shortcut_key(language: Language) -> &'static str {
    match language {
        English => {
            "The next line is the key for the shortcut. It can only take control. It is shown once, \
             and any key from before no longer works."
        }
        Korean => {
            "다음 줄은 단축어에 넣을 키입니다. 이 키로는 아이폰을 되찾는 것만 할 수 있습니다. 키는 \
             지금 한 번만 나오고, 전에 만든 키는 이제 쓸 수 없습니다."
        }
    }
}

/// After the key. `where_to` is the address of the server for this, or why there is none.
pub fn shortcut(where_to: Result<&str, &Why>, language: Language) -> String {
    match language {
        English => {
            let place = match where_to {
                Ok(address) => format!("The shortcut sends a POST to {address}"),
                Err(Why::Closed(why)) => format!(
                    "But {why}. Solve that and start `ohand serve` again, which then prints the \
                     address. The shortcut sends a POST to it"
                ),
                Err(Why::NoServer(why)) => format!(
                    "{why}. It prints the address that ends in /take when it starts. The \
                     shortcut sends a POST to it"
                ),
            };
            format!(
                "\n{place}, and the header\n  Authorization: Bearer <key>\nDo not \
                 share the shortcut, because the key is in it."
            )
        }
        Korean => {
            let place = match where_to {
                Ok(address) => format!("단축어는 {address} 주소로 POST 요청을 보냅니다."),
                Err(Why::Closed(why)) => format!(
                    "주의: 지금은 단축어로 아이폰을 되찾을 수 없습니다. 이유는 영어로 이렇습니다. \
                     {why}.\n이것을 해결하고 `ohand serve` 명령을 다시 실행하면 주소가 나옵니다. \
                     단축어는 그 주소로 POST 요청을 보냅니다."
                ),
                Err(Why::NoServer(why)) => format!(
                    "주의: 지금은 서버에 연결할 수 없습니다. 이유는 영어로 이렇습니다. {why}.\n\
                     서버가 시작할 때 /take로 끝나는 주소가 나옵니다. 단축어는 그 주소로 POST \
                     요청을 보냅니다."
                ),
            };
            format!(
                "\n{place}\n요청 헤더에는 Authorization: Bearer를 \
                 쓰고, 한 칸 띄어 키를 넣으세요.\n단축어 안에 키가 있으니 단축어를 다른 사람과 \
                 공유하지 마세요."
            )
        }
    }
}

/// Why the shortcut has no address yet.
pub enum Why {
    Closed(String),
    NoServer(String),
}

pub fn shortcut_off(had_key: bool, language: Language) -> &'static str {
    match (language, had_key) {
        (English, true) => "The shortcut no longer works.",
        (English, false) => "There was no key.",
        (Korean, true) => "이제 단축어로 아이폰을 되찾을 수 없습니다.",
        (Korean, false) => "지울 키가 없습니다.",
    }
}

/// The address has the key in it. Without `is_copied` it was just printed.
pub fn asking(is_copied: bool, language: Language) -> &'static str {
    match (language, is_copied) {
        (English, true) => {
            "The address is on the clipboard. Paste it into the action Get Contents of URL. Do not \
             share it or the shortcut, because the key is in it. Any address from before no \
             longer works."
        }
        (English, false) => {
            "Paste this address into the action Get Contents of URL. It is shown once. Do not \
             share it or the shortcut, because the key is in it. Any address from before no \
             longer works."
        }
        (Korean, true) => {
            "주소를 클립보드에 복사했습니다. 단축어의 URL 콘텐츠 가져오기 동작에 붙여 넣으세요. \
             주소에 키가 들어 있으니 주소와 단축어를 다른 사람과 공유하지 마세요. 전에 만든 \
             주소는 이제 쓸 수 없습니다."
        }
        (Korean, false) => {
            "이 주소를 단축어의 URL 콘텐츠 가져오기 동작에 붙여 넣으세요. 주소는 지금 한 번만 \
             나옵니다. 주소에 키가 들어 있으니 주소와 단축어를 다른 사람과 공유하지 마세요. 전에 \
             만든 주소는 이제 쓸 수 없습니다."
        }
    }
}

pub fn asking_on_iphone(language: Language) -> &'static str {
    match language {
        English => {
            "In Safari, choose Copy shortcut address within two minutes. Wait for confirmation before pasting it into Get Contents of URL. Keep it private. Copy something else before running `ohand give`."
        }
        Korean => {
            "2분 안에 Safari에서 단축어 주소 복사하기를 선택하세요. 복사 확인을 들은 뒤 URL 콘텐츠 가져오기에 붙여 넣으세요. 주소는 공유하지 말고, 다른 글을 복사한 뒤에 `ohand give`를 실행하세요."
        }
    }
}

/// While agents may act.
pub fn asking_untaken(language: Language) -> &'static str {
    match language {
        English => {
            "warning: agents may use the iPhone now, and could read the address while you copy it \
             there. Run `ohand take` first, and `ohand give` when something else is on the clipboard."
        }
        Korean => {
            "주의: 지금 에이전트가 아이폰을 쓸 수 있어서, 주소를 옮기는 동안 읽을 수도 있습니다. 먼저 \
             `ohand take` 명령을 실행하고, 다른 글을 복사한 뒤에 `ohand give` 명령을 실행하세요."
        }
    }
}

/// The question, with what it means before it.
pub fn asking_allow(name: &str, language: Language) -> String {
    match language {
        English => format!(
            "The agent calls itself \"{name}\".\n\
             It gets voice requests that do not match a preset, including ambiguous text.\n\
             The service behind it gets that too.\n\
             To allow it, type yes: "
        ),
        Korean => format!(
            "에이전트가 밝힌 이름은 \"{name}\"입니다.\n\
             맞는 프리셋이 없거나 입력할 글을 받을 프리셋이 여러 개면 이 에이전트가 부탁 전체를 받습니다.\n\
             에이전트 뒤의 서비스도 그 내용을 받습니다.\n\
             허락하려면 영어로 yes를 입력하고 Return 키를 누르세요. "
        ),
    }
}

pub fn asking_off(had_key: bool, language: Language) -> &'static str {
    match (language, had_key) {
        (English, true) => {
            "The shortcut can no longer ask for anything. What waited is dropped, a preset that was \
             started by voice stops, and no agent is allowed any more. An agent that already has a \
             request may go on. `ohand take` stops it."
        }
        (English, false) => "There was no key.",
        (Korean, true) => {
            "이제 단축어로 부탁할 수 없습니다. 기다리던 부탁은 지우고, 말로 시작한 프리셋은 멈추고, \
             에이전트에게 준 허락도 지웠습니다. 부탁을 이미 받은 에이전트는 계속할 수 있습니다. \
             `ohand take` 명령으로 멈추세요."
        }
        (Korean, false) => "지울 키가 없습니다.",
    }
}

pub fn asking_allowed(name: &str, language: Language) -> String {
    match language {
        English => format!(
            "\"{name}\" gets what you ask for by voice, and so does the service behind it. Tell it \
             to wait for request.waiting."
        ),
        Korean => format!(
            "이제 말로 한 부탁을 \"{name}\" 에이전트와 그 서비스가 받습니다. 에이전트에게 \
             request.waiting 이벤트를 기다리라고 하세요."
        ),
    }
}

pub fn asking_denied(language: Language) -> &'static str {
    match language {
        English => {
            "This agent gets no more spoken requests. If it already has one, it may go on. \
             `ohand take` stops it."
        }
        Korean => {
            "이제 이 에이전트는 말로 한 부탁을 받지 않습니다. 이미 받은 부탁이 있으면 계속할 수 \
             있으니 `ohand take` 명령으로 멈추세요."
        }
    }
}

/// After a protected app in the list.
pub fn may_open(language: Language) -> &'static str {
    match language {
        English => "(agents may open it)",
        Korean => "에이전트가 열 수 있습니다.",
    }
}

/// Before the address, which is on the next line.
pub fn view(language: Language) -> &'static str {
    match language {
        English => {
            "The next line is an address. Open it in a browser on this computer within 2 minutes. It \
             works once. Whoever has that page can see the iPhone and return control to the agents."
        }
        Korean => {
            "다음 줄은 주소입니다. 이 컴퓨터의 브라우저에서 2분 안에 여세요. 주소는 한 번만 쓸 수 \
             있습니다. 그 페이지를 연 사람은 아이폰 화면을 보고, 에이전트가 다시 아이폰을 쓰게 할 \
             수 있습니다."
        }
    }
}

pub fn view_closed(had_server: bool, language: Language) -> &'static str {
    match (language, had_server) {
        (English, true) => "Every page closes now. `ohand view` prints a new address.",
        (English, false) => "`ohand serve` is not running, so no page is open.",
        (Korean, true) => {
            "열린 페이지를 모두 닫습니다. `ohand view` 명령으로 새 주소를 받을 수 있습니다."
        }
        (Korean, false) => "`ohand serve`가 실행 중이 아니어서 열린 페이지가 없습니다.",
    }
}

/// Before the text for the agent.
pub fn invited(rights: Rights, language: Language) -> String {
    match language {
        English => format!(
            "Give the text that comes next to one agent. Whoever has it can do this with your \
             iPhone: {rights}. It works once and for 10 minutes.\n"
        ),
        Korean => format!(
            "이제 나오는 글을 에이전트 하나에게만 주세요. 글은 한 번만, 10분 동안 쓸 수 있습니다.\n\
             글을 가진 쪽은 {}.\n",
            rights.in_korean()
        ),
    }
}

/// After the text for the agent, whose end nobody hears otherwise.
pub fn after_the_invitation(name: &str, language: Language) -> String {
    match language {
        English => format!(
            "\nThat was the end of the text. Once it is used, `ohand connections` shows the agent as \
             \"{name}\". To end the invitation earlier, run `ohand disconnect --all`. That \
             disconnects your other agents too."
        ),
        Korean => format!(
            "\n에이전트에게 줄 글은 여기까지입니다.\n연결되면 `ohand connections` 명령에서 이 \
             에이전트는 \"{name}\" 이름으로 나옵니다.\n초대를 더 일찍 끝내려면 `ohand disconnect \
             --all` 명령을 실행하세요. 그러면 다른 에이전트의 연결도 모두 끊깁니다."
        ),
    }
}

pub fn plain_http(language: Language) -> &'static str {
    match language {
        English => {
            "warning: the server uses plain HTTP, so another program that takes its address could \
             get this invitation."
        }
        Korean => {
            "주의: 서버가 암호화하지 않는 HTTP를 씁니다. 다른 프로그램이 서버의 주소를 가로채면 이 \
             초대를 가져갈 수 있습니다."
        }
    }
}

pub fn certificate_replaced(gone: usize, language: Language) -> String {
    match language {
        English => format!(
            "The certificate has a new key, also for a server that is running. Disconnected: \
             {gone}. Agents need a new invitation: `ohand invite`."
        ),
        Korean => format!(
            "인증서의 키를 새로 만들었습니다. 실행 중인 서버도 새 키를 씁니다. 연결을 끊은 \
             에이전트는 {gone}개입니다. 에이전트를 다시 초대하려면 `ohand invite` 명령을 \
             실행하세요."
        ),
    }
}

pub fn certificate_saved(file: &str, language: Language) -> String {
    match language {
        English => format!(
            "Saved to {file}.\nGive it to the agent yourself. It must not fetch it from the server."
        ),
        Korean => format!(
            "인증서를 저장했습니다. 파일은 {file}입니다.\n에이전트에게 직접 주세요. 에이전트가 \
             서버에서 내려받게 하면 안 됩니다."
        ),
    }
}

/// `command` is the program and what it is given, as a list.
pub fn hook_added(number: u64, command: &str, event: &str, language: Language) -> String {
    match language {
        English => format!(
            "Hook {number} runs {command} at every {event}, while `ohand serve` or the connection \
             of the commands is open."
        ),
        Korean => format!(
            "훅 {number}번을 더했습니다. {event} 이벤트가 생길 때마다 {command} 프로그램을 \
             실행합니다. `ohand serve`나 명령의 연결이 열려 있을 때만 그렇습니다."
        ),
    }
}

pub fn hook_needs_a_reading(event: &str, language: Language) -> String {
    match language {
        English => format!(
            "It can miss {event} or run late. Readings, pictures, input checks and an open video can notice a turn."
        ),
        Korean => format!(
            "이 훅은 {event} 이벤트를 놓치거나 늦게 받을 수 있습니다. 화면을 읽거나 캡처할 때, 입력을 확인할 때, \
             열린 영상의 움직임이 멈출 때 회전을 확인합니다."
        ),
    }
}

pub fn hook_can_miss(event: &str, language: Language) -> String {
    match language {
        English => format!(
            "It can miss {event}: the iPhone only tells this for about 30 seconds after an \
             input."
        ),
        Korean => format!(
            "이 훅은 {event} 이벤트를 놓칠 수 있습니다. 아이폰은 명령이나 에이전트가 입력을 보낸 뒤 \
             30초쯤 동안만 이 소식을 알려 줍니다."
        ),
    }
}

pub fn link_allowed(language: Language) -> &'static str {
    match language {
        English => {
            "Agents can open every link of this kind in this app now. Some links do something at \
             once, and the iPhone does not ask."
        }
        Korean => {
            "이제 에이전트가 이 앱에서 이런 링크를 모두 열 수 있습니다. 어떤 링크는 바로 무언가를 하고, \
             아이폰이 먼저 묻지 않습니다."
        }
    }
}

pub fn no_hook(language: Language) -> &'static str {
    match language {
        English => "There is no hook.",
        Korean => "훅이 없습니다.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_korean_says_the_same_in_whole_sentences() {
        let address = "https://computer.example.ts.net:7717/take";
        let closed = Why::Closed("the reason".into());
        let stopped = Why::NoServer("another reason".into());
        let all = |l: Language| {
            vec![
                shortcut_key(l).into(),
                shortcut(Ok(address), l),
                shortcut(Err(&closed), l),
                shortcut(Err(&stopped), l),
                shortcut_off(true, l).into(),
                shortcut_off(false, l).into(),
                asking(true, l).into(),
                asking(false, l).into(),
                asking_untaken(l).into(),
                asking_off(true, l).into(),
                asking_off(false, l).into(),
                asking_allowed("Helper", l),
                asking_denied(l).into(),
                view(l).into(),
                view_closed(true, l).into(),
                view_closed(false, l).into(),
                invited(Rights::ALL, l),
                after_the_invitation("Helper", l),
                plain_http(l).into(),
                certificate_replaced(3, l),
                certificate_saved("/tmp/ca.pem", l),
                hook_added(7, "[\"say\"]", "control.taken", l),
                hook_can_miss("app.changed", l),
                hook_needs_a_reading("orientation.changed", l),
                no_hook(l).into(),
            ]
        };
        let same = [
            address,
            "the reason",
            "another reason",
            "/take",
            "Authorization: Bearer",
            "Helper",
            "`ohand view`",
            "`ohand take`",
            "`ohand give`",
            "`ohand connections`",
            "`ohand disconnect --all`",
            "`ohand invite`",
            "/tmp/ca.pem",
            "[\"say\"]",
            "control.taken",
            "request.waiting",
            "app.changed",
            "30",
        ];
        for (english, korean) in all(English).iter().zip(all(Korean)) {
            for part in same {
                assert!(
                    !english.contains(part) || korean.contains(part),
                    "{part}: {korean}"
                );
            }
            for line in korean.trim().lines() {
                assert!(line.ends_with('.'), "{line}");
            }
        }
    }
}
