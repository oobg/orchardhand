//! Why a command of the owner did not work, in both languages.
//!
//! Errors are made in English, because agents and scripts read them too. Those that are
//! made from this list are found in it again when the owner has to hear them in Korean.

use std::io::IsTerminal;

use super::{setup::words::Language, terminal::Terminal};
use crate::phone::Error;

/// `{0}` and `{1}` are filled in, and stand in this order in the English text.
#[derive(Debug, PartialEq, Eq)]
pub struct Why {
    english: &'static str,
    korean: &'static str,
}

macro_rules! whys {
    ($($name:ident $english:literal $korean:literal;)*) => {
        $(pub const $name: Why = Why { english: $english, korean: $korean };)*
        const ALL: &[Why] = &[$($name,)*];
    };
}

whys! {
    NO_SERVER
        "`ohand serve` is not running. Start it first"
        "`ohand serve`가 실행 중이 아닙니다. 먼저 실행하세요.";
    SERVER_STARTS
        "`ohand serve` is still starting. Try again in a moment"
        "`ohand serve`가 아직 시작하는 중입니다. 잠시 뒤에 다시 하세요.";
    OTHER_SERVER
        "`ohand serve` runs, but another version of it. Stop it and start it again"
        "실행 중인 `ohand serve`의 버전이 다릅니다. 멈추고 다시 실행하세요.";
    SERVER_CHANGED
        "nobody was invited, because `ohand serve` just started for another iPhone. Try again"
        "방금 `ohand serve`가 다른 아이폰으로 시작해서 아무도 초대하지 않았습니다. 다시 하세요.";
    OTHER_IPHONE
        "`ohand serve` runs for another iPhone than the saved one. Stop it and try again. If it starts at login with its own --host or --fake, those arguments were kept. Install the autostart again with the ones you want"
        "`ohand serve`가 저장한 아이폰이 아닌 다른 아이폰으로 실행 중입니다. 멈추고 다시 하세요. 로그인할 때 --host나 --fake로 시작하게 했다면 그 설정이 남아 있습니다. 자동 시작을 원하는 설정으로 다시 설치하세요.";
    NOT_LET_IN
        "no agent was let in"
        "들어온 에이전트가 없습니다.";
    INVITING_LOCKED
        "nobody was invited, because another program keeps {0} locked. End it and try again"
        "다른 프로그램이 {0} 파일을 잠그고 있어서 아무도 초대하지 않았습니다. 그 프로그램을 끝내고 다시 하세요.";
    NO_CONNECTION
        "there is no connection with this ID"
        "이 ID의 연결이 없습니다. ID는 `ohand connections` 명령으로 볼 수 있습니다.";
    BAD_NAME
        "a name has 1 to 60 letters and is on one line"
        "이름은 한 줄로, 1자에서 60자까지 쓸 수 있습니다.";
    NO_PAGE_WAITS
        "no page waits with this number. It may have expired. Connect again"
        "이 숫자로 기다리는 페이지가 없습니다. 시간이 지났을 수 있습니다. 다시 연결하세요.";
    ANSWERED
        "this number was answered already"
        "이 숫자에는 이미 답했습니다.";
    NOT_ASKED_FOR
        "the app did not ask for this"
        "앱이 이 권한을 요청하지 않았습니다.";
    NO_ACTIVITY
        "cannot read the activity log: {0}"
        "활동 기록을 읽지 못했습니다. 이유는 영어로 이렇습니다. {0}";
    CANNOT_SAVE
        "cannot save {0}: {1}"
        "{0} 파일을 저장하지 못했습니다. 이유는 영어로 이렇습니다. {1}";
    NOT_PROTECTED
        "this app is not protected"
        "이 앱은 보호하고 있지 않습니다.";
    ONLY_SETTINGS
        "only the Settings app can be opened this way: {0}"
        "이렇게 열 수 있는 앱은 설정 앱뿐입니다. 설정 앱의 번들 ID는 {0}입니다.";
    NEEDS_BUNDLE_ID
        "give the app's bundle ID, e.g. com.example.bank"
        "com.example.bank처럼 앱의 번들 ID를 넣으세요. `ohand apps` 명령으로 볼 수 있습니다.";
    LINK_SCHEME
        "give the scheme of the link, which is what is before the colon, e.g. notes-example"
        "notes-example처럼 링크의 스킴을 넣으세요. 스킴은 링크에서 콜론 앞에 있는 부분입니다.";
    LINK_WEB
        "web addresses cannot be allowed, and browsers get no link"
        "웹 주소는 허용할 수 없고, 브라우저에서는 어떤 링크도 열지 않습니다.";
    LINK_NEEDS_PERSON
        "only the owner allows links, at a terminal, because this asks a question"
        "링크는 폰 주인이 터미널에서만 허용할 수 있습니다. 답해야 하는 질문이 있기 때문입니다.";
    LINK_DECLINED
        "nothing was allowed, because the answer was not yes"
        "yes라고 답하지 않아서 아무것도 허용하지 않았습니다.";
    LINKS_DAMAGED
        "{0} is damaged or from another version, so agents can open no links. Repair or delete it"
        "{0} 파일이 망가졌거나 다른 버전의 것이라서 에이전트가 링크를 열 수 없습니다. 파일을 고치거나 지우세요.";
    LINK_NEVER
        "links with {0} cannot be allowed in this app, because they can start something by themselves"
        "이 앱에서 {0} 링크는 허용할 수 없습니다. 이런 링크는 저절로 무언가를 시작할 수 있습니다.";
    LINK_NOT_ALLOWED
        "this app and scheme are not on the list. See `ohand links list`"
        "이 앱과 스킴은 목록에 없습니다. `ohand links list` 명령으로 확인하세요.";
    SHORTCUT_ON
        "agents could change the shortcut that takes control. Turn it off first: ohand shortcut off"
        "보호를 풀면 에이전트가 제어권을 가져오는 단축어를 바꿀 수 있습니다. 먼저 `ohand shortcut off` 명령으로 단축어를 끄세요.";
    SHORTCUTS_OPEN
        "agents could read or change the shortcut. Protect the Shortcuts app first: ohand protected add {0}"
        "에이전트가 단축어를 읽거나 바꿀 수 있습니다. 먼저 `ohand protected add {0}` 명령으로 단축어 앱을 보호하세요.";
    NO_HOOK
        "there is no hook with this number"
        "이 번호의 훅이 없습니다. 번호는 `ohand hook list` 명령으로 볼 수 있습니다.";
    MANY_HOOKS
        "there are {0} hooks already. Remove one first"
        "훅이 이미 {0}개 있습니다. 먼저 하나를 지우세요.";
    NO_PROGRAM
        "there is no program {0}"
        "{0} 프로그램이 없습니다.";
    HOOKS_DAMAGED
        "{0} is damaged, so no hook runs. Correct or delete it"
        "{0} 파일이 망가져서 훅이 실행되지 않습니다. 파일을 고치거나 지우세요.";
    NO_CERTIFICATE
        "there is no certificate yet. `ohand serve` makes it when it starts"
        "아직 인증서가 없습니다. `ohand serve`를 처음 실행할 때 만들어집니다.";
    CERTIFICATE_DAMAGED
        "{0} in the settings folder is damaged. `ohand certificate replace` makes a new one and disconnects every agent"
        "설정 폴더의 {0} 파일이 망가졌습니다. `ohand certificate replace` 명령으로 새로 만들 수 있습니다. 그러면 모든 에이전트의 연결이 끊깁니다.";
    CERTIFICATE_NEEDED
        "nothing was changed. `ohand serve` runs for {0}, and no agent could connect with a certificate without that name. Add --allow-host {1}, or stop the server first"
        "아무것도 바꾸지 않았습니다. `ohand serve`가 {0} 이름으로 실행 중이라, 그 이름이 없는 인증서로는 에이전트가 연결할 수 없습니다. --allow-host {1} 옵션을 더하거나 먼저 서버를 멈추세요.";
    EDITED_UNREADABLE
        "nothing was changed, because what you wrote cannot be read. It is still in {0}: {1}. Save it as UTF-8 text, and use it with `ohand preset save`"
        "아무것도 바꾸지 않았습니다. 편집기에서 쓴 내용을 읽을 수 없습니다. 쓴 내용은 {0} 파일에 그대로 있습니다. UTF-8 텍스트로 다시 저장하고 `ohand preset save` 명령으로 쓰세요. 이유는 영어로 이렇습니다. {1}";
    MARK_STAYS
        "you still have control, because {0} cannot be deleted: {1}. Delete it yourself, and run `ohand give` again"
        "제어권은 아직 나에게 있습니다. {0} 파일을 지우지 못했기 때문입니다. 그 파일을 직접 지우고 `ohand give` 명령을 다시 실행하세요. 지우지 못한 이유는 영어로 이렇습니다. {1}";
    TAKEN_AGAIN
        "you took control again meanwhile, so you still have it. Run `ohand give` once more to return it"
        "그사이 제어권을 다시 가져왔으므로 아직 나에게 있습니다. 돌려주려면 `ohand give` 명령을 한 번 더 실행하세요.";
}

impl Why {
    pub fn text(&self, parts: &[&str]) -> String {
        fill(self.english, parts)
    }

    pub fn error(&self, parts: &[&str]) -> Error {
        Error::Invalid(self.text(parts))
    }

    /// What was filled in, if this text was made from it.
    fn parts<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let mut fixed = self.english.split('{');
        let mut rest = text.strip_prefix(fixed.next()?)?;
        let mut fixed = fixed
            .map(|part| part.split_once('}').map_or(part, |(_, after)| after))
            .peekable();
        let mut parts = Vec::new();
        while let Some(after) = fixed.next() {
            let end = match fixed.peek() {
                None => rest.strip_suffix(after)?.len(),
                Some(_) => rest.find(after)?,
            };
            parts.push(&rest[..end]);
            rest = &rest[end + after.len()..];
        }
        rest.is_empty().then_some(parts)
    }
}

fn fill(text: &str, parts: &[&str]) -> String {
    let mut pieces = text.split('{');
    let mut filled = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let (number, after) = piece.split_once('}').unwrap_or(("", piece));
        let part = number.parse().ok().and_then(|n: usize| parts.get(n));
        filled += part.copied().unwrap_or_default();
        filled += after;
    }
    filled
}

/// The whole line for whoever ran the command.
fn told_in(error: &Error, language: Language) -> String {
    let text = error.to_string();
    if language == Language::English {
        return format!("error: {text}");
    }
    // Some were made for the owner already.
    if text.ends_with("다.") || text.ends_with("요.") {
        return format!("오류: {text}");
    }
    let known = ALL
        .iter()
        .find_map(|why| Some(fill(why.korean, &why.parts(&text)?)));
    if let Some(known) = known {
        return format!("오류: {known}");
    }
    let what = match error {
        Error::Connect(_) => "아이폰에 연결하지 못했습니다.",
        Error::Device(_) => "아이폰이 요청을 거절했습니다.",
        Error::Uncertain(_) => "아이폰이 이것을 했는지 알 수 없습니다.",
        Error::Unsupported(..) | Error::Invalid(_) => "명령을 하지 못했습니다.",
    };
    format!("오류: {what} 이유는 영어로 이렇습니다. {text}")
}

/// Says it to the owner in the language of this computer, and to all others in English.
pub fn say(error: &Error) {
    let language = match std::io::stderr().is_terminal() {
        true => Terminal::of_a_command().language(),
        false => Language::English,
    };
    eprintln!("{}", told_in(error, language));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_is_found_again_and_whole_in_korean() {
        for why in ALL {
            let parts = ["/tmp/a b", "No such file (os error 2)"];
            let text = why.text(&parts);
            assert!(!text.contains(['{', '}']), "{text}");
            let count = why.english.matches('{').count();
            assert_eq!(why.parts(&text).as_deref(), Some(&parts[..count]), "{text}");
            let found = ALL.iter().find(|other| other.parts(&text).is_some());
            assert_eq!(found, Some(why), "{text}");

            let error = why.error(&parts);
            assert_eq!(told_in(&error, Language::English), format!("error: {text}"));
            let korean = told_in(&error, Language::Korean);
            assert!(!korean.contains("명령을 하지 못했습니다"), "{korean}");
            assert!(!korean.contains(['{', '}']), "{korean}");
            for part in &parts[..count] {
                assert!(korean.contains(part), "{korean}");
            }
            let end = why.korean.trim_end_matches(" {0}").trim_end_matches(" {1}");
            assert!(end.ends_with("다.") || end.ends_with("요."), "{end}");
        }
    }

    #[test]
    fn a_reason_without_korean_says_that_english_follows() {
        let odd = Error::Connect("nobody answered".into());
        assert_eq!(
            told_in(&odd, Language::Korean),
            "오류: 아이폰에 연결하지 못했습니다. 이유는 영어로 이렇습니다. cannot reach the iPhone: nobody answered"
        );
        let told = Error::Invalid("먼저 서버를 멈추세요.".into());
        assert_eq!(
            told_in(&told, Language::Korean),
            "오류: 먼저 서버를 멈추세요."
        );
    }
}
