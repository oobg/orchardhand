//! Why a command of the owner did not work, in both languages.
//!
//! Errors are made in English, because agents and scripts read them too. Those that are
//! made from this list are found in it again when the owner has to hear them in Korean.

use std::io::IsTerminal;

use super::{cause::Cause, setup::words::Language, terminal::Terminal};
use crate::phone::Error;

/// `{0}` and `{1}` are filled in, and stand in this order in the English text. In the Korean
/// one, `{0!}` is a reason of its own, and is told in Korean too when it is known. `{0?}` is
/// one that `ohand status` gave.
#[derive(Debug, PartialEq, Eq)]
pub struct Why {
    english: &'static str,
    korean: &'static str,
}

macro_rules! whys {
    ($list:ident: $($name:ident $english:literal $korean:literal;)*) => {
        $(pub const $name: Why = Why { english: $english, korean: $korean };)*
        const $list: &[Why] = &[$($name,)*];
    };
}

whys! { ALL:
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
        "stopped checking this invitation"
        "이 초대의 확인을 멈췄습니다.";
    INVITING_LOCKED
        "nobody was invited, because another program keeps {0} locked. End it and try again"
        "다른 프로그램이 {0} 파일을 잠그고 있어서 아무도 초대하지 않았습니다. 그 프로그램을 끝내고 다시 하세요.";
    NO_CONNECTION
        "no agent has this number or ID. `ohand connections` lists them"
        "이 번호나 ID의 에이전트가 없습니다. 번호는 `ohand connections` 명령으로 볼 수 있습니다.";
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
    OWNER_AT_TERMINAL
        "the owner must confirm this at a terminal"
        "아이폰 주인이 터미널에서 직접 확인해야 합니다.";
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
        "보호를 풀면 에이전트가 아이폰을 되찾는 단축어를 바꿀 수 있습니다. 먼저 `ohand shortcut off` 명령으로 단축어를 끄세요.";
    ASKING_CLOSED
        "the iPhone cannot reach the server now: {0}"
        "지금은 아이폰이 서버에 연결할 수 없습니다. 이유는 영어로 이렇습니다. {0}";
    ASKING_ON
        "agents could change the shortcut that asks by voice. Turn it off first: ohand ask off"
        "보호를 풀면 에이전트가 음성으로 부탁하는 단축어를 바꿀 수 있습니다. 먼저 `ohand ask off` 명령으로 끄세요.";
    CANNOT_CONTROL
        "this agent may not control the iPhone, so it cannot do what you ask for"
        "이 에이전트에는 아이폰을 조작할 권한이 없어서 부탁한 일을 할 수 없습니다.";
    ASKING_ALLOWED_AT_TERMINAL
        "only the owner lets an agent get spoken requests, at a terminal, because this asks a question"
        "음성 부탁을 받을 에이전트는 주인만 터미널에서 정할 수 있습니다. 이 명령은 질문을 합니다.";
    NOT_AGREED
        "nothing was allowed"
        "허락하지 않았습니다.";
    GETS_NO_REQUESTS
        "this agent gets no spoken requests"
        "이 에이전트는 음성 부탁을 받고 있지 않습니다.";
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
        "아직 에이전트는 아이폰을 쓸 수 없습니다. {0} 파일을 지우지 못했기 때문입니다. 그 파일을 직접 지우고 `ohand give` 명령을 다시 실행하세요. 지우지 못한 이유는 영어로 이렇습니다. {1}";
    TAKEN_AGAIN
        "you took control again meanwhile, so you still have it. Run `ohand give` once more to return it"
        "그사이 아이폰을 다시 되찾아서, 아직 에이전트는 쓸 수 없습니다. 다시 쓰게 하려면 `ohand give` 명령을 한 번 더 실행하세요.";
    NEAR_COMMAND
        "there is no command or alias {0}. Did you mean `ohand {1}`?"
        "`{0}` 명령은 없습니다. 비슷한 명령은 `ohand {1}`입니다.";
    NO_COMMAND
        "there is no command or alias {0}. `ohand help` lists the commands, `ohand alias list` your own names"
        "`{0}` 명령은 없습니다. 모든 명령은 `ohand help` 명령으로 볼 수 있습니다.";
    PRESET_NOT_FITTING
        "nothing was sent, because this preset did not fit the screen the last {0} times. Run it once at a terminal. It is trusted again when it works"
        "이 프리셋이 최근 {0}번 이어서 화면과 맞지 않아 아무것도 보내지 않았습니다. 사람이 터미널에서 한 번 실행해 주세요. 잘 되면 다시 믿고 씁니다.";
    PRESET_APP_UPDATED
        "nothing was sent, because the app was updated and this preset does not fit it any more. Run it once at a terminal. It is trusted again when it works"
        "앱이 새 버전으로 바뀐 뒤 이 프리셋이 화면과 맞지 않아 아무것도 보내지 않았습니다. 사람이 터미널에서 한 번 실행해 주세요. 잘 되면 다시 믿고 씁니다.";
    POINT_HAS_TWO
        "a point has two numbers, such as 0.5 0.25"
        "점은 숫자 두 개로 씁니다. 예를 들어 `ohand tap 0.5 0.25`처럼 쓰세요.";
    SWIPE_WHERE
        "swipe up, down, or from X1 Y1 to X2 Y2"
        "어디로 쓸어 넘길지 `ohand swipe up`이나 `ohand swipe down`처럼 쓰세요. 두 점 사이라면 숫자 네 개를 쓰세요.";
}

// What a command says about the iPhone. These are made in other files, and a test looks for
// the English there.
whys! { ANSWERS:
    PHONE_TIMEOUT
        "the iPhone did not answer in time"
        "아이폰이 제시간에 응답하지 않았습니다.";
    SECOND_TAP_HELD
        "The second tap was held back. With not_sent, neither tap went out. With unknown, only the first tap went out. Check its result on the iPhone."
        "두 번째 탭을 보류했습니다. not_sent이면 두 번 모두 보내지 않았습니다. unknown이면 첫 번째 탭만 보냈습니다. 아이폰에서 결과를 확인하세요.";
    CHECK_NOT_LOOKED
        "the screen was not looked at, because the steps would end before this one"
        "그 전에 끝나게 되어 있어서 화면을 보지 않았습니다.";
    CHECK_LATER
        "an earlier step changes the screen first"
        "앞 단계가 먼저 화면을 바꿉니다.";
    CHECK_WAITS
        "it is not there now, and the steps would wait for it"
        "지금은 없고, 실제로 할 때는 나올 때까지 기다립니다.";
    CHECK_CONDITION
        "it depends on what the screen shows at that moment"
        "그때 화면에 무엇이 있는지에 따라 다릅니다.";
    CHECK_OPENS
        "only opening the app shows whether it opens"
        "앱이 열리는지는 열어 봐야 압니다.";
    CHECK_FIELD
        "the field is checked once more when the keyboard is connected"
        "키보드를 연결한 다음에 입력란을 한 번 더 확인합니다.";
    CHECK_SEARCH
        "only scrolling shows whether it comes up"
        "화면을 넘겨 봐야 나오는지 알 수 있습니다.";
    CHECK_PICTURE
        "a check takes no picture"
        "확인할 때는 사진을 찍지 않습니다.";
    CHECK_KEYBOARD
        "the keyboard for the last text is still connected, and hides a part of the screen. Check again in a minute"
        "마지막 글을 넣은 키보드가 아직 연결되어 있어서 화면의 일부가 보이지 않습니다. 1분 뒤에 다시 확인하세요.";
    CHECK_NOT_COMPARED
        "your last picture was used already, and only the run compares it with the screen"
        "마지막 사진은 이미 썼습니다. 사진과 화면은 실제로 할 때만 비교합니다.";
    CHECK_VAULT
        "the vault was not asked, so nobody knows yet whether it gives the password"
        "1Password에 묻지 않아서, 비밀번호를 줄지는 아직 모릅니다.";
    CHECKED_STEPS_OFTEN
        "steps were checked 20 times in the last 10 minutes, so nothing was checked"
        "10분 동안 단계를 20번 확인해서 이번에는 확인하지 않았습니다.";
    CHECKED_LOGINS_OFTEN
        "logins were checked 5 times in the last 10 minutes, so nothing was checked"
        "10분 동안 로그인을 5번 확인해서 이번에는 확인하지 않았습니다.";
    NO_SUCH_APP
        "it is not clear which app that is; use a bundle ID from `ohand apps`"
        "어느 앱인지 알 수 없습니다. `ohand apps` 명령으로 앱의 번들 ID를 찾아 넣으세요.";
    SIMILAR_APPS
        "it is not clear which app that is; use a bundle ID from `ohand apps`. Similar names: {0}"
        "어느 앱인지 알 수 없습니다. 이름이 비슷한 앱의 번들 ID를 넣으세요. 비슷한 앱은 이렇습니다. {0}";
    SAME_HOME_NAME
        "it is not clear which app that is; use a bundle ID from `ohand apps`. Apps with this name on the Home Screen: {0}"
        "홈 화면에 이름이 같은 앱이 여러 개 있습니다. 다음 중 원하는 앱의 번들 ID를 넣으세요. {0}";
    OPENED_BEHIND
        "the app was opened and is not in front. Something on the iPhone may be waiting for an answer; look at it with `ohand screen --image`"
        "앱을 열었지만 화면 맨 앞에 나오지 않았습니다. 아이폰에 답을 기다리는 창이 있을 수 있습니다. 아이폰 화면을 확인하세요.";
    OPENED_TWICE
        "the app was opened twice, the second time from the Home Screen, and is not in front. Something on the iPhone may be waiting for an answer; look at it with `ohand screen --image`"
        "앱을 두 번 열었고 두 번째는 홈 화면에서 열었지만, 화면 맨 앞에 나오지 않았습니다. 아이폰에 답을 기다리는 창이 있을 수 있습니다. 아이폰 화면을 확인하세요.";
    NOT_IN_FRONT
        "the app was opened, but it is not in front"
        "앱을 열었지만 화면 맨 앞에 나오지 않았습니다.";
    OPENED_UNCLEAR
        "the app was opened, but the iPhone does not clearly say which app is in front now, so nothing can be shown or pressed. `ohand home` still works"
        "앱을 열었지만, 지금 맨 앞에 있는 앱이 무엇인지 아이폰이 분명히 알려 주지 않습니다. 그래서 화면을 보여 주거나 누를 수 없습니다. `ohand home` 명령은 쓸 수 있습니다.";
    NOT_MOVED
        "the button went out, but the iPhone is still somewhere else"
        "버튼은 눌렀지만 아이폰이 그 화면으로 가지 않았습니다.";
    NO_EARLIER_APP
        "no earlier app has been seen in front; open the app by its name, or choose it in the app switcher (recents)"
        "전에 맨 앞에 있던 앱을 알 수 없습니다. 이름으로 앱을 열거나, 앱 전환기에서 고르세요.";
    PROTECTED_THAT
        "the owner protects that app"
        "주인이 보호한 앱입니다.";
    PROTECTED_THIS
        "the owner protects this app"
        "주인이 보호한 앱이라 열지 않았습니다.";
    CHECK_TARGET
        "give a link or the bundle ID of Settings for a check"
        "확인할 링크나 설정 앱의 번들 ID를 넣으세요.";
    GUIDE_NEEDED
        "the owner must allow guidance first. Only the owner changes settings"
        "주인이 먼저 설정 안내를 허용해야 합니다. 설정값은 주인만 바꿀 수 있습니다.";
    GUIDE_UNCHECKED
        "only the owner changes settings. The iPhone and the rows available for guidance were not checked"
        "설정값은 주인만 바꿀 수 있습니다. 아이폰 상태와 안내할 수 있는 항목은 확인하지 않았습니다.";
    LINK_UNCHECKED
        "the iPhone was not checked. Only the app can show whether it opens the link"
        "아이폰 상태는 확인하지 않았습니다. 링크가 열리는지는 앱에서 확인하세요.";
    PROTECTED_LINK
        "the owner protects this app, and it may only be opened without a link"
        "주인이 보호한 앱입니다. 링크 없이 여는 것만 됩니다.";
    PROTECTED_FRONT
        "the owner protects the app in front"
        "지금 맨 앞에 있는 앱은 주인이 보호한 앱입니다.";
    NO_SUCH_NAME
        "nothing on the screen has exactly this name"
        "화면에 정확히 이 이름을 가진 항목이 없습니다.";
    NO_SUCH_FIELD
        "no field of this type is on the screen"
        "화면에 이런 종류의 입력 칸이 없습니다.";
    SEVERAL_FIELDS
        "several fields of this type are on the screen, so give the name of one"
        "화면에 이런 종류의 입력 칸이 여러 개 있습니다. 하나의 이름을 넣으세요.";
    FEWER_NAMES
        "only {0} on the screen have this name"
        "화면에 이 이름을 가진 항목은 {0}개뿐입니다.";
    SEVERAL_NAMES
        "several have this name, so choose one by its number: {0}"
        "이 이름을 가진 항목이 여러 개입니다. 번호로 하나를 고르세요. 목록은 이렇습니다. {0}";
    NOT_TAPPABLE
        "it is turned off or not on the screen"
        "꺼져 있거나 화면에 보이지 않는 항목입니다.";
    PART_MISSING
        "a part of the screen did not arrive, so there may be another one with this name"
        "화면의 일부가 오지 않아서, 같은 이름의 항목이 더 있을 수 있습니다.";
    LOOKS_DIFFERENT
        "the screen does not look like your last picture any more, so nothing was sent"
        "화면이 마지막 사진과 달라져서 아무것도 보내지 않았습니다.";
    ELEMENT_MOVED
        "the element is no longer where it was"
        "항목이 있던 자리에 없습니다.";
    KEPT_CHANGING
        "the screen kept changing while it was read, so it is not clear which app the text is from. Try again"
        "읽는 동안 화면이 계속 바뀌어서 어느 앱의 글인지 알 수 없습니다. 다시 하세요.";
    APP_CHANGED
        "the app in front changed while the screen was read"
        "화면을 읽는 동안 맨 앞의 앱이 바뀌었습니다.";
    PICTURE_OUTDATED
        "something else came to the front while the picture was taken"
        "사진을 찍는 동안 다른 화면이 맨 앞에 나왔습니다.";
    OTHER_APP
        "the app in front is not the one that you looked at"
        "맨 앞에 있는 앱이 전에 본 앱이 아닙니다.";
    OLD_PICTURE
        "the last picture is too old or was already used"
        "마지막 사진이 오래되었거나 이미 한 번 썼습니다.";
    ARRIVED_OR_NOT
        "an earlier input may or may not have arrived"
        "앞서 보낸 입력이 아이폰에 닿았는지 알 수 없습니다.";
    OWNER_HAS_CONTROL
        "the owner has control. Only the owner returns it, with `ohand give`"
        "주인이 아이폰을 되찾아서, 지금은 에이전트가 쓸 수 없습니다. 주인만 `ohand give` 명령으로 다시 쓰게 할 수 있습니다.";
    OWNER_TOOK_CONTROL
        "the owner took control after this was asked for. Look again before you go on"
        "이 명령을 보낸 뒤에 주인이 아이폰을 되찾았습니다. 계속하기 전에 화면을 다시 확인하세요.";
    LOCKED
        "the iPhone is locked"
        "아이폰이 잠겨 있습니다.";
    ASKS_LOCATION
        "iOS asks something about the location. Answer it on the iPhone. Until then nothing can be shown or pressed"
        "iOS가 위치에 대해 묻고 있습니다. 아이폰에서 직접 답하세요. ohand는 대신 답하지 않고, 그때까지는 화면을 보거나 누를 수 없습니다.";
    ASKS_SOMETHING
        "iOS asks something. Answer it on the iPhone. Until then nothing can be shown or pressed"
        "iOS가 무언가를 묻고 있습니다. 아이폰에서 직접 답하세요. ohand는 대신 답하지 않고, 그때까지는 화면을 보거나 누를 수 없습니다.";
    TEXT_ADDED
        "the text is there, but the field already held something, and both are in it now"
        "글을 넣었지만 칸에 이미 다른 글이 있어서, 지금은 둘 다 들어 있습니다.";
    CHANGED_SINCE
        "the field holds something else than when the text was checked, so no key was pressed"
        "글을 확인한 뒤에 칸의 내용이 바뀌어서 키를 누르지 않았습니다.";
    LOCKED_THEN
        "the iPhone was locked in that picture"
        "그 사진을 찍을 때 아이폰이 잠겨 있었습니다.";
}

// What `ohand update` says. The first two hold another reason, so they come before it.
whys! { UPDATES:
    OLD_IS_KEPT
        "{0}. An earlier update was cut off. The version before it is in {1}"
        "업데이트하지 못했습니다. 전에 하던 업데이트도 중간에 끊겼고, 그 전 버전이 {1} 파일에 있습니다. {0!}";
    THIS_STAYS
        "{0}. This version is still there"
        "새 버전을 설치하지 못했습니다. 지금 버전은 그대로 있습니다. {0!}";
    IS_BACK
        "{0} does not work here, so ohand {1} is back: {2}"
        "새 버전이 여기서 되지 않아 전 버전으로 되돌렸습니다. 지금 버전은 {1}이고, 되지 않은 버전은 {0}입니다. {2!}";
    IS_BACK_AND_BAD
        "{0} does not work here: {1}. ohand {2} is back, but it does not work now either: {3}"
        "새 버전이 여기서 되지 않아 전 버전으로 되돌렸지만, 지금은 전 버전도 되지 않습니다. 새 버전은 {0}, 전 버전은 {2}입니다. 먼저 새 버전이 되지 않은 이유를 말합니다. {1!} 다음은 전 버전입니다. {3!}";
    NOT_BACK
        "{0} does not work here: {1}. The old version could not be put back: {2}. It is in {3}"
        "새 버전이 여기서 되지 않는데, 전 버전으로 되돌리지도 못했습니다. 전 버전은 {3} 파일에 있습니다. 새 버전은 {0}입니다. 먼저 새 버전이 되지 않은 이유를 말합니다. {1!} 다음은 되돌리지 못한 이유입니다. {2!}";
    NOT_NEWER
        "nothing was changed, because {0} is not newer than {1}"
        "아무것도 바꾸지 않았습니다. 지금 버전 {1}, 새로 나온 {0}보다 낮지 않습니다.";
    NO_ANSWER_ON_NEW
        "cannot look for a new version: {0}"
        "새 버전이 있는지 확인하지 못했습니다. {0!}";
    CANNOT_GET
        "nothing was changed. Cannot get {0}: {1}"
        "새 버전을 내려받지 못해 아무것도 바꾸지 않았습니다. {1!}";
    NOT_PROVEN
        "the file may have been tampered with, so nothing was changed. This cannot prove who built {0}: {1}. Check the release signature yourself at {2} or build from trusted source"
        "파일이 변조되었을 수 있습니다. 새 버전을 누가 만들었는지 확인하지 못해 아무것도 바꾸지 않았습니다. {2}에서 서명을 직접 확인하거나 신뢰할 수 있는 소스 코드로 빌드하세요. {1!}";
    CANNOT_UNPACK
        "nothing was changed. Cannot unpack it"
        "내려받은 파일을 풀지 못해 아무것도 바꾸지 않았습니다.";
    NOT_REACHED
        "nothing was changed. ohand does not reach the iPhone now, so this could not tell whether the new version works: {0}"
        "아무것도 바꾸지 않았습니다. 지금 아이폰에 연결되지 않아서, 새 버전이 잘 되는지 확인할 수 없습니다. 아이폰이 연결되면 다시 하세요. {0!}";
    OTHER_VERSION
        "nothing was changed, because the installed ohand does not say that it is {0}"
        "아무것도 바꾸지 않았습니다. 설치된 ohand의 버전이 {0}인지 확인하지 못했습니다.";
    STILL_IN_USE
        "nothing was changed, because the iPhone is still in use. Try again later"
        "아이폰에서 하던 일이 끝나지 않아 아무것도 바꾸지 않았습니다. 나중에 다시 하세요.";
    SERVED_ELSEWHERE
        "nothing was changed, because `ohand serve` runs in another terminal. End it there with Control-C, run `ohand update` again, and start it afterwards"
        "아무것도 바꾸지 않았습니다. 다른 터미널에서 `ohand serve`가 실행 중입니다. 그 터미널에서 Control-C로 멈추고 `ohand update` 명령을 다시 실행하세요. 끝나면 서버를 다시 시작하세요.";
    OTHER_FOLDER
        "nothing was changed. The server that starts at login uses the usual settings folder, so leave OHAND_STATE_DIR out"
        "아무것도 바꾸지 않았습니다. 로그인할 때 시작하는 서버는 보통 설정 폴더를 씁니다. OHAND_STATE_DIR 변수를 빼고 다시 하세요.";
    GIVE_FIRST
        "nothing was changed. You have control, and until you return it the server does not connect again. Run `ohand give` first"
        "아무것도 바꾸지 않았습니다. 아이폰을 되찾은 동안에는 서버가 다시 연결하지 않습니다. 먼저 `ohand give` 명령을 실행하세요.";
    MAY_STILL_MOVE
        "nothing was changed. You have control now, but this cannot tell whether everything stopped. Look at the iPhone, and return control with `ohand give`"
        "새 버전을 설치하지 않았습니다. 아이폰은 되찾았지만 모두 멈췄는지는 알 수 없습니다. 아이폰을 확인하고, 에이전트가 다시 쓰게 하려면 `ohand give` 명령을 실행하세요.";
    ALSO_CHANGING
        "nothing was changed, because another ohand has been changing {0} for more than {1} seconds. It may be suspended with Ctrl-Z. Let it go on with fg, or end it, and try again"
        "다른 ohand가 {1}초 넘게 {0} 파일을 바꾸고 있어서 아무것도 바꾸지 않았습니다. 그 ohand가 Ctrl-Z로 멈춰 있을 수 있습니다. fg 명령으로 이어 가게 하거나 끝내고 다시 하세요.";
    TOOK_TOO_LONG
        "it took too long"
        "너무 오래 걸렸습니다.";
    NO_GITHUB
        "GitHub was not reached"
        "GitHub에 연결하지 못했습니다. 이 컴퓨터의 인터넷 연결을 확인하세요.";
    GITHUB_SAID
        "GitHub said {0}"
        "GitHub가 파일을 주지 않았습니다. 받은 답은 {0}입니다.";
    CUT_OFF
        "the download was cut off"
        "내려받는 도중에 연결이 끊겼습니다. 다시 하세요.";
    TOO_LARGE
        "it is too large"
        "파일이 너무 큽니다.";
    NO_VERSION_SAID
        "it does not say its version"
        "새 버전이 실행되지 않거나 다른 버전입니다.";
    SERVER_STAYED_OFF
        "`ohand serve` did not start again"
        "`ohand serve`가 다시 시작하지 않았습니다.";
    HANGS
        "it is busy or hangs"
        "아이폰을 쓰는 중이거나 멈춰 있습니다.";
    NO_STATUS
        "`ohand status` did not answer"
        "`ohand status` 명령이 답하지 않았습니다.";
    STATUS_SAID
        "`ohand status` says: {0}"
        "아이폰에 연결되지 않았습니다. {0?}";
    NOT_CONNECTED
        "it does not reach the iPhone"
        "아이폰에 연결하지 못했습니다.";
}

fn all() -> impl Iterator<Item = &'static Why> {
    ALL.iter().chain(ANSWERS).chain(UPDATES)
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
        let part = number.trim_end_matches(['!', '?']).parse().ok();
        let part = part.and_then(|n: usize| parts.get(n)).copied();
        let part = part.unwrap_or_default();
        filled += &match number.chars().last() {
            Some('!') => because(part),
            Some('?') => by_status(part),
            _ => part.into(),
        };
        filled += after;
    }
    filled
}

/// In Korean, a reason inside another one.
fn because(text: &str) -> String {
    match in_korean(text) {
        Some(known) => format!("이유는 이렇습니다. {known}"),
        None => format!("이유는 영어로 이렇습니다. {text}"),
    }
}

/// Only its words are in the list of causes. In a text from elsewhere, the same words would
/// blame the iPhone for something else.
fn by_status(text: &str) -> String {
    match Cause::of(text) {
        Cause::Unknown => because(text),
        cause => cause.in_korean().0.into(),
    }
}

/// The same reason, if it is one of these.
pub fn in_korean(text: &str) -> Option<String> {
    all().find_map(|why| Some(fill(why.korean, &why.parts(text)?)))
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
    if let Some(known) = in_korean(&text) {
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

/// The language of this computer for the owner, and English for all others.
pub(super) fn language() -> Language {
    match std::io::stderr().is_terminal() {
        true => Terminal::of_a_command().language(),
        false => Language::English,
    }
}

pub fn say(error: &Error) {
    eprintln!("{}", told_in(error, language()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_guidance_includes_both_ways_to_check_a_release() {
        let error = NOT_PROVEN.error(&["release.zip", "no proof", "https://example.org"]);
        for (language, warning, signature, source, install) in [
            (
                Language::English,
                "tampered",
                "signature",
                "build from trusted source",
                "install script",
            ),
            (Language::Korean, "변조", "서명", "소스 코드", "설치"),
        ] {
            let text = told_in(&error, language);
            assert!(text.find(warning).unwrap() < text.find(signature).unwrap());
            assert!(text.contains(source) && !text.contains(install), "{text}");
        }
    }

    #[test]
    fn every_reason_is_found_again_and_whole_in_korean() {
        for why in all() {
            let parts = ["/tmp/a b", "No such file (os error 2)", "2.0.0", "/tmp/c"];
            let text = why.text(&parts);
            assert!(!text.contains(['{', '}']), "{text}");
            let count = why.english.matches('{').count();
            assert_eq!(why.parts(&text).as_deref(), Some(&parts[..count]), "{text}");
            let found = all().find(|other| other.parts(&text).is_some());
            assert_eq!(found, Some(why), "{text}");

            let error = why.error(&parts);
            assert_eq!(told_in(&error, Language::English), format!("error: {text}"));
            let korean = told_in(&error, Language::Korean);
            assert!(!korean.contains("명령을 하지 못했습니다"), "{korean}");
            assert!(!korean.contains(['{', '}']), "{korean}");
            // The name of a file in a release says nothing to whoever only listens.
            let left_out = usize::from([CANNOT_GET, NOT_PROVEN].contains(why));
            for part in &parts[left_out..count] {
                assert!(korean.contains(part), "{korean}");
            }
            let end = match why.korean.strip_suffix('}') {
                Some(text) => text.rsplit_once(" {").unwrap().0,
                None => why.korean,
            };
            assert!(end.ends_with("다.") || end.ends_with("요."), "{end}");
        }
    }

    /// A sentence that is changed there would be heard in English again.
    #[test]
    fn what_a_command_says_is_still_said_like_this() {
        let sources = [
            include_str!("answer.rs"),
            include_str!("checks.rs"),
            include_str!("rules.rs"),
            include_str!("session.rs"),
            include_str!("../control/mod.rs"),
            include_str!("../elements/find.rs"),
        ];
        // Without the breaks inside of a text. On Windows, git ends the lines differently.
        let sources = sources.map(|source| {
            let source = source.replace("\r\n", "\n");
            let mut parts = source.split("\\\n");
            let first = parts.next().unwrap_or_default().to_owned();
            parts.fold(first, |all, part| all + part.trim_start())
        });
        for why in ANSWERS {
            // Put together from two texts.
            let english = why.english.replace(", and is not", ",{} and is not");
            let english = english.replace("opened and is not", "opened{} and is not");
            let english = english.replace(". Similar", "{}. Similar");
            let english = english.replace(". Apps with this name", "{}. Apps with this name");
            let english = english.replace(". Answer it", ".{} Answer it");
            for piece in english.split(['{', '}']) {
                let piece = piece.trim();
                let is_there = |source: &String| source.contains(piece);
                let is_number = piece.parse::<u8>().is_ok();
                assert!(is_number || sources.iter().any(is_there), "{piece}");
            }
        }
    }

    #[test]
    fn a_reason_inside_another_one_is_korean_too() {
        let told = |text: &str| told_in(&Error::Invalid(text.into()), Language::Korean);
        let cut = CANNOT_GET.text(&["a.zip", CUT_OFF.english]);
        assert!(told(&cut).ends_with(&format!("이유는 이렇습니다. {}", CUT_OFF.korean)));
        // As `ohand status` says it.
        let locked = NOT_REACHED.text(&[&STATUS_SAID.text(&["the iPhone is locked"])]);
        let said = told(&locked);
        assert!(said.ends_with(Cause::Locked.in_korean().0), "{said}");
        let kept = OLD_IS_KEPT.text(&[&locked, "/tmp/old"]);
        let said = told(&kept);
        assert!(said.contains("/tmp/old 파일에"), "{said}");
        assert!(said.ends_with(Cause::Locked.in_korean().0), "{said}");
        // And only then.
        for odd in ["no way", "the script timed out"] {
            let said = told(&IS_BACK.text(&["2.0.0", "1.0.0", odd]));
            let end = format!("이유는 영어로 이렇습니다. {odd}");
            assert!(said.ends_with(&end), "{said}");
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
