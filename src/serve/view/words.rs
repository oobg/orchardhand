//! Every word of the owner's page in each language, side by side. It may only be heard, so
//! these are whole sentences where something happens. Names that apps chose stand where no
//! Korean particle has to follow them.

use crate::{
    cli::{cause::Cause, setup::words::Language},
    serve::health::Why,
};

/// Its name in the page or its script, English and Korean. `{name}` in a text is filled in
/// by the script.
const WORDS: &[(&str, &str, &str)] = &[
    (
        "exposure",
        "This computer will show your iPhone screen in this tab. Anyone who can see it may see notifications, even from protected apps. No microphone audio is included.",
        "이 컴퓨터의 이 탭에 아이폰 화면이 나옵니다. 화면을 보는 사람에게 보호하는 앱의 알림도 보일 수 있습니다. 마이크 소리는 보내지 않습니다.",
    ),
    (
        "scope",
        "Stopping the picture leaves activity and agent permissions unchanged. To stop agents here, choose Take control.",
        "화면 보기를 중단해도 활동 내역은 계속 보이고 에이전트 권한은 그대로입니다. 에이전트를 멈추려면 아이폰 되찾기를 누르세요.",
    ),
    ("start_view", "Start viewing", "화면 보기 시작"),
    ("stop_view", "Stop viewing", "화면 보기 중단"),
    ("off", "Screen viewing off", "화면 보기 꺼짐"),
    ("starting", "Starting screen viewing", "화면 보기 시작 중"),
    (
        "viewing",
        "Screen viewing on. Esc stops viewing.",
        "화면 보기 켜짐. Esc 키로 중단할 수 있습니다.",
    ),
    // The buttons.
    ("take", "Take control", "아이폰 되찾기"),
    ("give", "Give control back", "에이전트가 다시 쓰게 하기"),
    (
        "take_failed",
        "That did not work. Run ohand take in a terminal.",
        "되찾지 못했습니다. 터미널에서 ohand take 명령을 실행하세요.",
    ),
    (
        "give_failed",
        "That did not work. Run ohand give in a terminal.",
        "바꾸지 못했습니다. 터미널에서 ohand give 명령을 실행하세요.",
    ),
    // Who has control.
    ("connecting", "Connecting", "연결하고 있습니다"),
    ("ended", "This page has ended", "이 페이지는 끝났습니다"),
    (
        "ended_next",
        "Run ohand view to get a new address.",
        "새 주소를 받으려면 터미널에서 ohand view 명령을 실행하세요.",
    ),
    (
        "lost",
        "Connection to ohand lost",
        "ohand와 연결이 끊겼습니다",
    ),
    (
        "lost_next",
        "Reconnecting for activity only. To take control now, run ohand take.",
        "활동 내역만 다시 연결하고 있습니다. 지금 아이폰을 되찾으려면 터미널에서 ohand take 명령을 실행하세요.",
    ),
    (
        "blocked",
        "Agents are blocked",
        "에이전트가 아이폰을 쓸 수 없습니다",
    ),
    (
        "blocked_why",
        "ohand cannot read its settings, so it refuses everything.",
        "ohand가 설정을 읽지 못해서 모두 거절합니다.",
    ),
    ("mine", "You have control", "아이폰을 되찾았습니다"),
    (
        "stopping",
        "Stopping what was running.",
        "하고 있던 일을 멈추고 있습니다.",
    ),
    (
        "released",
        "Nothing is held down.",
        "눌린 채로 남은 것은 없습니다.",
    ),
    (
        "maybe_held",
        "A finger or key may still be held down.",
        "손가락이나 키가 아직 눌려 있을 수 있습니다.",
    ),
    (
        "may_have_arrived",
        "The action that was running may have arrived.",
        "하고 있던 입력은 이미 들어갔을 수 있습니다.",
    ),
    (
        "first_steps",
        "Only the first of the running steps were sent.",
        "하고 있던 여러 단계 중 앞의 것만 보냈습니다.",
    ),
    (
        "cancelled",
        "Waiting actions were cancelled.",
        "기다리던 작업은 취소했습니다.",
    ),
    (
        "theirs",
        "Agents have control",
        "에이전트가 아이폰을 쓸 수 있습니다",
    ),
    (
        "nobody_works",
        "No agent is doing anything right now.",
        "지금은 아무 일도 하고 있지 않습니다.",
    ),
    (
        "somebody_works",
        "An agent is using your iPhone",
        "에이전트가 아이폰을 쓰고 있습니다",
    ),
    (
        "agent_works",
        "Agent {name} is using your iPhone",
        "지금 아이폰을 쓰는 에이전트: {name}",
    ),
    (
        "command_works",
        "Your command is using your iPhone",
        "내 명령이 아이폰을 쓰고 있습니다",
    ),
    ("waiting", "{count} waiting", "{count}개 기다림"),
    (
        "held",
        "A finger or key may still be held down on the iPhone. If you cannot see the screen, restart the iPhone. Otherwise look at it. Once nothing is pressed, run ohand take --checked in a terminal, and then give control back.",
        "아이폰에서 손가락이나 키가 아직 눌려 있을 수 있습니다. 화면을 볼 수 없으면 아이폰을 다시 시작하세요. 볼 수 있으면 아이폰을 직접 확인하세요. 눌린 것이 없으면 터미널에서 ohand take --checked 명령을 실행하고, 그다음 에이전트가 다시 쓰게 하세요.",
    ),
    // The connection to the iPhone.
    (
        "cut_off",
        "ohand cannot reach the iPhone right now.",
        "지금은 아이폰과 연결되지 않습니다.",
    ),
    (
        "back",
        "ohand reaches the iPhone again.",
        "아이폰이 다시 연결됐습니다.",
    ),
    // What was last seen on the screen.
    ("front_home", "Home Screen", "홈 화면"),
    ("front_switcher", "App switcher", "앱 전환 화면"),
    ("control_center", "Control Center", "제어 센터"),
    ("notification_center", "Notification Center", "알림 센터"),
    ("system_alert", "an alert", "시스템 알림"),
    ("siri", "Siri", "시리"),
    (
        "covered_by",
        "{name}, covered by {cover}",
        "{name}, {cover}에 가려짐",
    ),
    ("front_locked", "Locked", "잠김"),
    (
        "front_hidden",
        "An app that is not shown here",
        "여기에 보여 주지 않는 앱",
    ),
    (
        "covered",
        "{name}, covered by something of iOS",
        "{name}, 아이폰이 띄운 것에 가려짐",
    ),
    ("korean_keys", "Korean keyboard", "한국어 키보드"),
    ("english_keys", "English keyboard", "영어 키보드"),
    ("other_keys", "Another keyboard", "다른 키보드"),
    (
        "no_change",
        "nothing has changed since",
        "그 뒤로 바뀐 것 없음",
    ),
    ("seconds_ago", "{count} s ago", "{count}초 전"),
    ("minutes_ago", "{count} min ago", "{count}분 전"),
    // A question.
    (
        "question",
        "Allow this change?",
        "이렇게 바꾸는 것을 허용할까요?",
    ),
    (
        "asking",
        "Waiting for your answer",
        "답을 기다리고 있습니다",
    ),
    (
        "asking_next",
        "The agent goes on once you have decided.",
        "답하시면 에이전트가 이어서 합니다.",
    ),
    (
        "change",
        "It is {from} now, and would be {to}.",
        "지금은 {from}, 허용하면 {to}.",
    ),
    ("asked_by", "Asked by {name}", "요청한 에이전트: {name}"),
    (
        "written_by",
        "Written by {name}, not checked",
        "확인하지 않은 글입니다. 쓴 에이전트: {name}",
    ),
    ("refuse", "Refuse", "거절하기"),
    ("allow", "Allow once", "이번만 허용하기"),
    (
        "left",
        "{time} left. No answer means no.",
        "남은 시간 {time}. 답하지 않으면 거절합니다.",
    ),
    (
        "not_answered",
        "Your answer did not arrive, so nothing was allowed.",
        "답이 전해지지 않아서 아무것도 허용하지 않았습니다.",
    ),
    // What happened.
    ("now", "Now", "지금"),
    ("latest", "Latest actions", "최근에 한 일"),
    ("empty", "Nothing yet.", "아직 없습니다."),
    ("refused", "Not sent", "보내지 않은 일"),
    ("queued", "Waiting", "기다림"),
    ("sending", "Sending", "보내는 중"),
    ("sent", "Sent", "보냄"),
    ("not_sent", "Not sent", "보내지 않음"),
    ("partly_sent", "Partly sent", "일부만 보냄"),
    ("unknown", "May have arrived", "들어갔을 수 있음"),
    ("times", "{state}, {count} times", "{state}, {count}번"),
    ("tap", "Tap", "누르기"),
    ("top_left", "top left", "왼쪽 위"),
    ("top", "top", "위쪽 가운데"),
    ("top_right", "top right", "오른쪽 위"),
    ("at_left", "left", "왼쪽"),
    ("middle", "middle", "한가운데"),
    ("at_right", "right", "오른쪽"),
    ("bottom_left", "bottom left", "왼쪽 아래"),
    ("bottom", "bottom", "아래쪽 가운데"),
    ("bottom_right", "bottom right", "오른쪽 아래"),
    ("scroll", "Scroll", "화면 넘기기"),
    ("swipe", "Swipe", "쓸어넘기기"),
    ("key", "Press a key or button", "키나 버튼 누르기"),
    ("open", "Open app", "앱 열기"),
    ("letter", "Type 1 character", "글자 1개 입력"),
    ("letters", "Type {count} characters", "글자 {count}개 입력"),
    ("step", "1 step at once", "1단계 한꺼번에 하기"),
    (
        "steps",
        "{count} steps at once",
        "{count}단계 한꺼번에 하기",
    ),
    ("took", "You took control", "아이폰을 되찾음"),
    ("gave", "You gave control back", "에이전트가 다시 쓰게 함"),
    ("agent", "Agent {name}", "에이전트 {name}"),
    ("command", "Your command", "내 명령"),
    // The picture.
    ("screen", "iPhone screen", "아이폰 화면"),
    (
        "picture",
        "Picture of the iPhone's screen. What is on it is not read out.",
        "아이폰 화면을 보여 주는 그림입니다. 그림 안의 글은 읽어 드리지 못합니다.",
    ),
    (
        "picture_back",
        "The picture of the screen is back.",
        "화면 그림이 다시 나옵니다.",
    ),
    ("closed", "The page is closed.", "페이지가 닫혔습니다."),
    (
        "no_picture",
        "The iPhone screen is unavailable. Everything else here works.",
        "아이폰 화면을 볼 수 없습니다. 나머지는 모두 쓸 수 있습니다.",
    ),
    (
        "locked",
        "The screen is hidden while the iPhone is locked.",
        "아이폰이 잠겨 있어서 화면을 보여 주지 않습니다.",
    ),
    (
        "password",
        "A login is running, so the screen is not shown here until it has ended.",
        "로그인하는 중이라 끝날 때까지 화면을 보여 주지 않습니다.",
    ),
    (
        "protected",
        "You protect the app that is in front, so it is not shown here.",
        "보호하는 앱이 열려 있어서 화면을 보여 주지 않습니다.",
    ),
    (
        "undated",
        "Since the last login, only pictures that say when they were made are shown here. The iPhone does not say it now.",
        "마지막 로그인 뒤로는 언제 만든 화면인지 알 수 있을 때만 보여 줍니다. 지금은 아이폰이 그 시각을 알려 주지 않습니다.",
    ),
    (
        "switcher",
        "The app switcher may be open. It can show protected apps, so it is not shown here. An agent can open an app to leave it.",
        "앱 전환 화면이 열려 있을 수 있습니다. 거기에는 보호하는 앱도 나올 수 있어서 화면을 보여 주지 않습니다. 에이전트가 앱을 열면 그 화면에서 나갑니다.",
    ),
    (
        "unclear",
        "ohand cannot tell which app is in front. It could be a protected one, so it is not shown here.",
        "어떤 앱이 열려 있는지 알 수 없습니다. 보호하는 앱일 수 있어서 화면을 보여 주지 않습니다.",
    ),
    (
        "ios_asks",
        "iOS asks something. Answer it on the iPhone, because ohand never does. Until then there is no picture, and agents can do nothing.",
        "아이폰이 무언가를 묻고 있습니다. ohand는 대신 답하지 않으니 아이폰에서 직접 답해 주세요. 그때까지는 화면을 보여 주지 않고, 에이전트도 아무것도 할 수 없습니다.",
    ),
    (
        "taken",
        "While you have control, the iPhone sends no picture.",
        "아이폰을 되찾은 동안에는 아이폰이 화면을 보내지 않습니다.",
    ),
    (
        "not_connected",
        "ohand connects to the iPhone once you give control back.",
        "에이전트가 다시 쓰게 하면 그때 아이폰에 연결합니다.",
    ),
    (
        "late",
        "While you protect any app, the picture is 2 to 3 seconds late.",
        "보호하는 앱이 있으면 화면이 2초에서 3초 늦게 나옵니다.",
    ),
    (
        "stills",
        "This browser cannot play the iPhone's video. The page asks for a still picture about every 3 seconds.",
        "이 브라우저는 아이폰 영상을 재생할 수 없어 약 3초마다 새 화면을 요청합니다.",
    ),
];

/// Why something of an agent was not sent, as [`super::super::desk::for_owner`] says it.
const REASONS: &[(&str, &str)] = &[
    (
        "You disconnected this agent.",
        "이 에이전트의 연결을 끊으셨습니다.",
    ),
    (
        "You did not give this agent that permission.",
        "이 에이전트에게 그 권한을 주지 않으셨습니다.",
    ),
    (
        "The screen had changed to another app.",
        "그사이 다른 앱이 열렸습니다.",
    ),
    (
        "The agent's picture of the screen was too old.",
        "에이전트가 본 화면이 너무 오래됐습니다.",
    ),
    (
        "The agent's picture of the screen was out of date.",
        "에이전트가 본 화면이 최신이 아닙니다.",
    ),
    (
        "The agent had not looked at the screen since you gave control back.",
        "아이폰을 다시 쓰게 된 뒤로 에이전트가 화면을 확인하지 않았습니다.",
    ),
    (
        "The agent had not checked whether its last action arrived.",
        "에이전트가 앞서 한 일이 들어갔는지 확인하지 않았습니다.",
    ),
    (
        "The agent left before it learned what its last action did, and has not looked since.",
        "에이전트가 앞서 한 일의 결과를 듣기 전에 떠났고, 그 뒤로 화면을 확인하지 않았습니다.",
    ),
    (
        "The screen did not have exactly one thing with the name that the agent gave.",
        "에이전트가 말한 이름이 화면에 없거나 여러 개 있었습니다.",
    ),
    (
        "The screen changed before the tap.",
        "누르기 전에 화면이 바뀌었습니다.",
    ),
    (
        "The screen changed before the text.",
        "글을 넣기 전에 화면이 바뀌었습니다.",
    ),
    (
        "The agent chose from a screen that it had read too long ago.",
        "에이전트가 너무 오래전에 읽은 화면에서 골랐습니다.",
    ),
    (
        "Two things on the screen are in the same place, so it was not clear which one a tap would reach.",
        "화면에서 두 가지가 같은 자리에 있어서 어느 것이 눌릴지 알 수 없었습니다.",
    ),
    (
        "No single installed app has this name.",
        "이 이름의 앱이 없거나 여러 개 있습니다.",
    ),
    (
        "Somebody else logged in to this app, so this agent may not use it.",
        "다른 쪽에서 이 앱에 로그인했으므로 이 에이전트는 쓸 수 없습니다.",
    ),
    (
        "You protect the app that is in front.",
        "보호하는 앱이 열려 있습니다.",
    ),
    ("You protect this app.", "보호하는 앱입니다."),
    (
        "Agents may only show you the way in the app that is in front.",
        "지금 열린 앱에서는 에이전트가 길 안내만 할 수 있습니다.",
    ),
    (
        "You protect this app, and this would do more than open another screen.",
        "보호하는 앱이고, 이 일은 다른 화면을 여는 것으로 끝나지 않습니다.",
    ),
    (
        "The screen changed before the scroll.",
        "넘기기 전에 화면이 바뀌었습니다.",
    ),
    (
        "You protect this app, and scrolling there could change a setting.",
        "보호하는 앱이고, 거기서 넘기면 설정이 바뀔 수 있습니다.",
    ),
    (
        "You protect this app, and it may be you who opened it.",
        "보호하는 앱이고, 직접 여신 것일 수 있습니다.",
    ),
    (
        "You protect this app, and the agent has not read it for a while.",
        "보호하는 앱이고, 에이전트가 한동안 그 화면을 읽지 않았습니다.",
    ),
    (
        "The iPhone does not say which app is in front.",
        "아이폰이 어떤 앱이 열려 있는지 알려 주지 않습니다.",
    ),
    (
        "It is not clear which app is in front.",
        "어떤 앱이 열려 있는지 분명하지 않습니다.",
    ),
    (
        "iOS asked something about the location.",
        "아이폰이 위치 사용에 관해 물었습니다.",
    ),
    ("iOS asked something.", "아이폰이 무언가를 물었습니다."),
    (
        "The app was opened, but something else is in front.",
        "앱을 열었지만 다른 것이 앞에 있습니다.",
    ),
    (
        "The agent chose a number that its list does not have.",
        "에이전트가 목록에 없는 번호를 골랐습니다.",
    ),
    (
        "The iPhone did not say which way its screen is turned.",
        "아이폰이 화면의 방향을 알려 주지 않았습니다.",
    ),
    ("The iPhone is locked.", "아이폰이 잠겨 있습니다."),
    (
        "The agent sent too many requests at once.",
        "에이전트가 한꺼번에 너무 많이 요청했습니다.",
    ),
    (
        "It is not known which app was open before.",
        "앞서 어떤 앱이 열려 있었는지 알 수 없습니다.",
    ),
    (
        "The agent's steps did nothing.",
        "에이전트의 단계에 할 일이 없었습니다.",
    ),
    (
        "The agent did not say which picture of the screen it used.",
        "에이전트가 어느 화면을 보고 정했는지 말하지 않았습니다.",
    ),
    (
        "The iPhone did not confirm that the finger or key was lifted",
        "손가락이나 키를 뗐는지 아이폰에서 확인되지 않았습니다.",
    ),
];

fn all(language: Language) -> impl Iterator<Item = (&'static str, &'static str)> {
    WORDS
        .iter()
        .map(move |(name, english, korean)| match language {
            Language::English => (*name, *english),
            Language::Korean => (*name, *korean),
        })
}

/// The page itself, with all of its words.
pub fn page(language: Language) -> String {
    let lang = match language {
        Language::English => "en",
        Language::Korean => "ko",
    };
    let page = include_str!("page.html").replace("{lang}", lang);
    all(language).fold(page, |page, (name, text)| {
        page.replace(&format!("{{{name}}}"), text)
    })
}

/// The same words for its script.
pub fn script(language: Language) -> String {
    let words: serde_json::Map<_, _> = all(language)
        .map(|(name, text)| (name.to_owned(), text.into()))
        .collect();
    format!("export default {};\n", serde_json::Value::Object(words))
}

/// What is not known here stays English, and the page marks it as that.
pub fn reason(why: String, language: Language) -> String {
    match language {
        Language::English => why,
        Language::Korean => in_korean(&why).unwrap_or(why),
    }
}

/// Why the iPhone cannot be reached and what to do. Never the message itself, because that
/// can hold an address.
pub fn cause(cause: Cause, language: Language) -> Why {
    let why = Why::from(cause);
    match language {
        Language::English => why,
        Language::Korean => {
            let (message, next) = cause.without_message_in_korean();
            Why {
                message: message.into(),
                next: next.into(),
                ..why
            }
        }
    }
}

/// Something about the finger may follow the first sentence.
fn in_korean(why: &str) -> Option<String> {
    let (mut said, mut rest) = (Vec::new(), why);
    while !rest.is_empty() {
        let mut all = REASONS.iter();
        let (korean, after) =
            all.find_map(|(english, korean)| Some((*korean, rest.strip_prefix(english)?)))?;
        said.push(korean);
        rest = after.trim_start();
    }
    Some(said.join(" "))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use regex::Regex;

    use super::*;
    use crate::serve::desk;

    const SCRIPT: &str = include_str!("page.js");

    fn found<'a>(pattern: &str, text: &'a str) -> BTreeSet<&'a str> {
        let pattern = Regex::new(pattern).unwrap();
        let all = pattern.captures_iter(text);
        all.map(|found| found.get(1).unwrap().as_str()).collect()
    }

    #[test]
    fn both_languages_say_the_same() {
        let hangul = Regex::new("[가-힣]").unwrap();
        for (name, english, korean) in WORDS {
            let filled = |text| found(r"\{(\w+)\}", text);
            assert_eq!(filled(english), filled(korean), "{name}");
            assert!(hangul.is_match(korean), "{name}");
            assert_eq!(english.ends_with('.'), korean.ends_with('.'), "{name}");
            for command in ["ohand take", "ohand take --checked", "ohand view"] {
                assert_eq!(
                    english.contains(command),
                    korean.contains(command),
                    "{name}"
                );
            }
        }
        let names: BTreeSet<_> = WORDS.iter().map(|(name, ..)| name).collect();
        assert_eq!(names.len(), WORDS.len());
    }

    #[test]
    fn the_page_has_every_word_that_it_uses() {
        let known: BTreeSet<_> = WORDS.iter().map(|(name, ..)| *name).collect();
        let markup = found(r"\{(\w+)\}", include_str!("page.html"));
        let script = found(r"\bT\.(\w+)", SCRIPT);
        let used: BTreeSet<_> = markup.union(&script).copied().collect();
        let missing: Vec<_> = used.difference(&known).filter(|n| **n != "lang").collect();
        assert!(missing.is_empty(), "not in words.rs: {missing:?}");
        let unused: Vec<_> = known.difference(&used).collect();
        assert!(unused.is_empty(), "nobody says {unused:?}");
        for language in [Language::English, Language::Korean] {
            assert!(!page(language).contains('{'), "{}", page(language));
        }
        assert!(page(Language::Korean).contains(r#"<html lang="ko">"#));
        assert!(script_of("take").contains("아이폰 되찾기"));
    }

    #[test]
    fn the_owner_hears_what_will_be_visible_before_starting() {
        for (language, details) in [
            (
                Language::English,
                ["this tab", "notifications", "microphone"],
            ),
            (Language::Korean, ["이 탭", "알림", "마이크"]),
        ] {
            let page = page(language);
            let (before, start) = page.split_once(r#"id="start""#).unwrap();
            assert!(
                start.starts_with(r#" type="button" aria-describedby="exposure scope" disabled"#)
            );
            assert!(details.iter().all(|word| before.contains(word)));
            assert!(before.contains(r#"id="view-state" role="status""#));
            assert!(before.contains(r#"id="stop" type="button" aria-keyshortcuts="Escape""#));
        }
    }

    fn script_of(name: &str) -> String {
        let script = super::script(Language::Korean);
        let json = script.strip_prefix("export default ").unwrap();
        let words: serde_json::Value =
            serde_json::from_str(json.trim_end().trim_end_matches(';')).unwrap();
        words[name].as_str().unwrap().into()
    }

    #[test]
    fn why_the_iphone_is_out_of_reach_is_korean_too() {
        let hangul = Regex::new("[가-힣]").unwrap();
        for known in Cause::ALL {
            let english = cause(*known, Language::English);
            assert_eq!(english, Why::from(*known));
            let korean = cause(*known, Language::Korean);
            assert_eq!(korean.code, english.code);
            assert!(hangul.is_match(&korean.message), "{korean:?}");
            assert!(hangul.is_match(&korean.next), "{korean:?}");
        }
    }

    #[test]
    fn the_reasons_of_agents_are_korean_too() {
        for why in desk::said_to_the_owner() {
            let korean = reason(why.into(), Language::Korean);
            assert_ne!(korean, why, "add it to REASONS in words.rs");
            assert_eq!(reason(why.into(), Language::English), why);
        }
        let both = format!("You protect this app. {}", desk::HELD);
        let korean = reason(both, Language::Korean);
        assert_eq!(korean.matches("니다.").count(), 2, "{korean}");
        let unknown = "You protect this app. And more";
        assert_eq!(reason(unknown.into(), Language::Korean), unknown);
    }
}
