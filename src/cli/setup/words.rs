//! Every sentence of `ohand setup`, `ohand invite`, `ohand update` and
//! `ohand pair --for-agent`, in each language, side by side.
//!
//! They are meant to be heard: whole sentences, one or two at a time, and never a key
//! or the text of an invitation. Only a few name a device, where
//! the owner has to know which one.

use std::path::{Path, PathBuf};

use crate::pair::AGENT_NAME;

/// Follows the settings of this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Korean,
}

/// The way through the menus of the iPhone: the place in a sentence, the English name,
/// and the Korean one. The Korean names were read on an iPhone with iOS 27.2.1.
///
/// "Pair with orchardhand" was in English there too. The English names of the lists and
/// of the button to confirm are not known, so the English sentences do not name them.
const MENUS: &[(&str, &str, &str)] = &[
    ("{settings}", "Settings", "설정"),
    ("{privacy}", "Privacy & Security", "개인정보 보호 및 보안"),
    ("{developer_mode}", "Developer Mode", "개발자 모드"),
];

/// The button on the iPhone for a pairing with this computer.
const BUTTON: &str = "Pair with orchardhand";

macro_rules! lines {
    ($($name:ident $english:literal $korean:literal;)*) => {
        /// What setup can say. `{detail}` is filled in later. `{ohand}` is only in the
        /// commands to run, because a whole path is long to hear.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Line { $($name,)* }

        impl Line {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            fn text(self, language: Language) -> &'static str {
                match (self, language) {
                    $((Self::$name, Language::English) => $english,
                    (Self::$name, Language::Korean) => $korean,)*
                }
            }
        }
    };
}

lines! {
    Hello
        "Let's connect your iPhone. You can stop at any time with Control-C."
        "아이폰을 연결하겠습니다. 언제든 Control-C로 멈출 수 있습니다.";
    AsksWhoListens
        "Do you listen to the screen, for example with a screen reader? Type y and press Return for yes. For no, only press Return."
        "화면 읽기 프로그램 등으로 화면을 소리로 듣고 쓰시나요? 그러면 y를 넣고 Return을 누르세요. 아니면 Return만 누르세요.";
    Listens
        "You listen to the screen. So lists in a terminal have no columns, and `{ohand} events` and `{ohand} screen --summary` also speak. To change that, run `{ohand} listening off`."
        "화면을 소리로 듣는 것으로 되어 있습니다. 그래서 터미널에서 목록을 칸 없이 보여 주고, `{ohand} events` 명령과 `{ohand} screen --summary` 명령은 소리로도 말합니다. 바꾸려면 `{ohand} listening off` 명령을 실행하세요.";
    DoesNotListen
        "ohand prints as usual, and only speaks when you add --speak. If you listen to the screen, run `{ohand} listening on`."
        "평소처럼 보여 주고, --speak를 붙일 때만 소리로 말합니다. 화면을 소리로 듣는다면 `{ohand} listening on` 명령을 실행하세요.";
    LooksForNew
        "Once a day I ask GitHub whether there is a new version of ohand. To turn that off, run `{ohand} update off`."
        "하루에 한 번 GitHub에 ohand의 새 버전이 있는지 물어봅니다. 끄려면 `{ohand} update off` 명령을 실행하세요.";
    Noticing
        "I will notice when that is done."
        "다 되면 제가 알아차립니다.";
    RunAgain
        "Then run `{ohand} setup` again. It goes on from here."
        "그다음 `{ohand} setup` 명령을 다시 실행하세요. 여기서부터 이어집니다.";
    Stopped
        "Stopped. Run `{ohand} setup` to go on from here."
        "멈췄습니다. `{ohand} setup` 명령을 실행하면 여기서부터 이어집니다.";

    // Tailscale.
    TailscaleMissing
        "Tailscale is not on this computer. Get it from tailscale.com and log in."
        "이 컴퓨터에 Tailscale이 없습니다. tailscale.com에서 받아 로그인하세요.";
    TailscaleOff
        "Tailscale is off on this computer. Turn it on, and log in if it asks."
        "이 컴퓨터의 Tailscale이 꺼져 있습니다. 켜고, 로그인하라고 하면 로그인하세요.";
    NoIphone
        "Your iPhone is not in Tailscale yet. Get Tailscale from the App Store, and log in with the same account as on this computer."
        "아이폰이 아직 Tailscale에 없습니다. 아이폰의 App Store에서 Tailscale을 받아, 이 컴퓨터와 같은 계정으로 로그인하세요.";
    Offline
        "On the iPhone, open the Tailscale app and turn it on."
        "아이폰에서 Tailscale 앱을 열고 켜세요.";
    StillWaiting
        "Still waiting for the iPhone. Check that Tailscale on it uses the same account as this computer."
        "아직 아이폰을 기다리고 있습니다. 아이폰의 Tailscale이 이 컴퓨터와 같은 계정인지 확인하세요.";
    InTailscale
        "Your iPhone is in Tailscale."
        "아이폰이 Tailscale에 들어왔습니다.";
    NewAddress
        "Your iPhone may have a new address. I am looking for it."
        "아이폰의 주소가 바뀌었을 수 있어 찾고 있습니다.";

    // Pairing.
    SameWifi
        "Now pair the iPhone, only this once. Put it on the same Wi-Fi as this computer."
        "이제 아이폰을 한 번만 페어링합니다. 아이폰을 이 컴퓨터와 같은 와이파이에 연결하세요.";
    OpenMenu
        "On the iPhone, open {settings}, then {privacy}, then {developer_mode}."
        "아이폰에서 {settings}, {privacy}, {developer_mode} 순서로 여세요.";
    Choose
        "In the list of other devices there, choose \"Pair with orchardhand\", and confirm."
        "거기 \"다른 기기\" 목록에서 영어로 된 \"Pair with orchardhand\" 단추를 누르고, 이어서 \"페어링\" 단추를 누르세요.";
    PasscodeOnIphone
        "If the iPhone asks for its passcode, type it on the iPhone, never on this computer. Then six digits appear here."
        "암호를 물으면 이 컴퓨터가 아니라 아이폰에만 넣으세요. 그다음 여기에 숫자 여섯 개가 나옵니다.";
    NotThere
        "If a menu or the button is not there, press Return here."
        "메뉴나 단추가 없으면 여기서 Return을 누르세요.";
    PairedBefore
        "The list of paired devices may show an orchardhand from before. Leave that one alone."
        "\"페어링된 기기\" 목록에 전에 페어링한 orchardhand가 있을 수 있습니다. 그것은 그대로 두세요.";
    Came
        "An iPhone answered. If yours asks for its passcode, type it there. If yours shows nothing, press Return here, because this may be another device."
        "아이폰이 응답했습니다. 암호를 물으면 아이폰에 넣으세요. 아이폰에 아무것도 나오지 않으면 다른 기기일 수 있으니 여기서 Return을 누르세요.";
    CameAlone
        "An iPhone answered. If yours asks for its passcode, type it there. If yours shows nothing, this may be another device."
        "아이폰이 응답했습니다. 암호를 물으면 아이폰에 넣으세요. 아이폰에 아무것도 나오지 않으면 다른 기기일 수 있습니다.";
    LetGo
        "I let that one go, and wait again. Choose \"Pair with orchardhand\" on the iPhone."
        "그 연결을 끊고 다시 기다립니다. 아이폰에서 \"Pair with orchardhand\" 단추를 누르세요.";
    Digits
        "Type these six digits on the iPhone: {detail}. To hear them again, press Return here."
        "아이폰에 이 숫자 여섯 개를 넣으세요. {detail}. 다시 들으려면 여기서 Return을 누르세요.";
    DigitsAlone
        "Type these six digits on the iPhone: {detail}."
        "아이폰에 이 숫자 여섯 개를 넣으세요. {detail}.";
    DigitsAgain
        "The digits are {detail}."
        "숫자는 {detail}입니다.";
    DigitsChanged
        "The digits from before no longer work. The new ones are {detail}."
        "앞의 숫자는 이제 쓸 수 없습니다. 새 숫자는 {detail}입니다.";
    WrongDigits
        "Those digits did not match. Choose \"Pair with orchardhand\" on the iPhone again. New digits appear here."
        "숫자가 맞지 않았습니다. 아이폰에서 \"Pair with orchardhand\" 단추를 다시 누르세요. 여기에 새 숫자가 나옵니다.";
    ThreeWrong
        "The digits did not match three times, so I wait {detail} seconds. I will say when to go on."
        "숫자가 세 번 맞지 않아 {detail}초 동안 기다립니다. 이어 갈 때가 되면 말하겠습니다.";
    ChooseAgain
        "Now choose \"Pair with orchardhand\" on the iPhone again."
        "이제 아이폰에서 \"Pair with orchardhand\" 단추를 다시 누르세요.";
    ManyWrong
        "The digits did not match many times, so I stopped. If that was not you, somebody else on this Wi-Fi may be trying. To go on, press Return."
        "숫자가 여러 번 맞지 않아 멈췄습니다. 직접 넣은 것이 아니면 같은 와이파이의 다른 사람이 시도하고 있을 수 있습니다. 이어 가려면 Return을 누르세요.";
    ManyWrongAlone
        "The digits did not match many times, so I stopped. If that was not you, somebody else on this Wi-Fi may be trying. To try again, run `{ohand} setup`."
        "숫자가 여러 번 맞지 않아 멈췄습니다. 직접 넣은 것이 아니면 같은 와이파이의 다른 사람이 시도하고 있을 수 있습니다. 다시 하려면 `{ohand} setup` 명령을 실행하세요.";
    DigitsTooOld
        "Those digits are too old now. Choose \"Pair with orchardhand\" on the iPhone again for new ones."
        "그 숫자는 시간이 지나 쓸 수 없습니다. 아이폰에서 \"Pair with orchardhand\" 단추를 다시 누르면 새 숫자가 나옵니다.";
    Cancelled
        "The iPhone stopped the pairing. Choose \"Pair with orchardhand\" there again."
        "아이폰에서 페어링이 멈췄습니다. 아이폰에서 \"Pair with orchardhand\" 단추를 다시 누르세요.";
    DigitsOnReturn
        "The pairing keeps stopping before anybody types digits, so I do not say every new number. When the iPhone asks for digits, press Return here to hear them."
        "숫자를 넣기 전에 페어링이 자꾸 멈춰서, 새 숫자를 매번 말하지는 않겠습니다. 아이폰이 숫자를 물으면 여기서 Return을 누르세요. 그때 말하겠습니다.";
    NotStarted
        "An iPhone came, but the pairing did not start. Choose \"Pair with orchardhand\" there again."
        "아이폰이 응답했지만 페어링이 시작되지 않았습니다. 아이폰에서 \"Pair with orchardhand\" 단추를 다시 누르세요.";
    OtherWifi
        "Is orchardhand not in the list? Check that both are on the same Wi-Fi, and that this terminal may find devices on the local network. Guest networks also keep devices apart."
        "목록에 orchardhand가 없나요? 둘이 같은 와이파이인지, 이 터미널이 로컬 네트워크의 기기를 찾아도 되는지 확인하세요. 손님용 와이파이에서도 서로 보이지 않습니다.";
    DeveloperModeFirst
        "If there is no list of devices, turn on Developer Mode on the same page. The iPhone restarts. Unlock it, and go back to that page. I keep waiting."
        "기기 목록이 없으면 같은 화면에서 개발자 모드 스위치를 켜세요. 아이폰이 다시 시작됩니다. 잠금을 풀고 그 화면으로 돌아가세요. 저는 계속 기다립니다.";
    DeveloperModeMissing
        "If Developer Mode is not there, connect the iPhone by cable. I will ask it to show Developer Mode."
        "개발자 모드 메뉴가 없으면 아이폰을 케이블로 연결하세요. 메뉴를 보여 달라고 제가 아이폰에 요청하겠습니다.";
    Trust
        "Unlock the iPhone. If it asks whether to trust this computer, choose Trust."
        "아이폰의 잠금을 푸세요. 이 컴퓨터를 신뢰할지 물으면 신뢰를 고르세요.";
    Shown
        "I asked the iPhone to show Developer Mode. Close Settings and open it again. It is near the end of Privacy & Security."
        "개발자 모드 메뉴를 보여 달라고 아이폰에 요청했습니다. 설정 앱을 닫았다가 다시 여세요. 개인정보 보호 및 보안 화면의 끝 가까이에 있습니다.";
    CableAgain
        "The iPhone could not be asked over the cable. Unplug the cable and plug it in again."
        "케이블로 아이폰에 요청하지 못했습니다. 케이블을 뽑았다가 다시 꽂으세요.";
    NobodyCame
        "No iPhone was paired in five minutes, so I stopped waiting."
        "5분 동안 페어링한 아이폰이 없어 기다리기를 멈췄습니다.";
    PairingFailed
        "The pairing did not work: {detail}"
        "페어링이 되지 않았습니다. 이유는 영어로 이렇습니다. {detail}";
    NotSaved
        "The pairing could not be saved. The iPhone now lists a pairing that this computer lost. Remove it there. {detail}"
        "페어링을 저장하지 못했습니다. 아이폰의 목록에 남은 페어링은 쓸 수 없으니 지우세요. 이유는 영어로 이렇습니다. {detail}";
    Paired
        "Paired. You will not need digits again."
        "페어링했습니다. 숫자는 다시 넣지 않아도 됩니다.";
    NotTyped
        "If you did not type digits just now, press Control-C and run `{ohand} setup --pair-again`."
        "방금 숫자를 넣은 적이 없으면 Control-C를 누르고 `{ohand} setup --pair-again` 명령을 실행하세요.";
    SettingsFromTheStart
        "Agents can open Settings for you and read a part of it. Before you change something there yourself, run `{ohand} take`. To keep them out, run `{ohand} protected add {detail}`."
        "에이전트가 설정 앱을 대신 열고 그 일부를 읽을 수 있습니다. 설정을 직접 바꾸기 전에는 `{ohand} take` 명령을 실행하세요. 에이전트를 막으려면 `{ohand} protected add {detail}` 명령을 실행하세요.";
    AlreadyPaired
        "Your iPhone is already paired."
        "아이폰은 이미 페어링되어 있습니다.";
    PairNew
        "The iPhone no longer accepts the pairing from before, so I make a new one."
        "아이폰이 예전 페어링을 받아 주지 않아 새로 페어링합니다.";
    PairingRefused
        "The iPhone refused this pairing. Only if you removed the pairing on the iPhone or erased it, run `{ohand} setup --pair-again`."
        "아이폰이 이 페어링을 거절했습니다. 아이폰에서 페어링을 지웠거나 아이폰을 초기화했을 때만 `{ohand} setup --pair-again` 명령을 실행하세요.";
    PairingFile
        "The saved pairing cannot be used. To pair again, run `{ohand} setup --pair-again`. {detail}"
        "저장된 페어링을 쓸 수 없습니다. 새로 페어링하려면 `{ohand} setup --pair-again` 명령을 실행하세요. 이유는 영어로 이렇습니다. {detail}";
    ManyIphones
        "Several of your iPhones are in Tailscale. Which one did you pair? Type its number and press Return."
        "Tailscale에 아이폰이 여러 대 있습니다. 어느 것을 페어링했나요? 번호를 넣고 Return을 누르세요.";
    OneLeft
        "Only one iPhone is left to choose. If it is the one that you paired, type its number and press Return."
        "고를 수 있는 아이폰이 한 대 남았습니다. 페어링한 것이 맞으면 번호를 넣고 Return을 누르세요.";
    OneIphone
        "Number {detail}."
        "{detail}입니다.";
    NotThatOne
        "That is not the iPhone that you paired."
        "페어링한 아이폰이 아닙니다.";
    ChooseAnother
        "To choose another iPhone, type 0 and press Return."
        "다른 아이폰을 고르려면 0을 넣고 Return을 누르세요.";
    NeedChoice
        "Some iPhones have the same name or no name. Run `{ohand} setup` in a terminal and choose by number."
        "이름이 같거나 이름이 없는 아이폰이 있습니다. 터미널에서 `{ohand} setup` 명령을 실행하고 번호로 고르세요.";
    SavedAmbiguous
        "Several iPhones have that name. To use the saved iPhone, leave out --iphone."
        "그 이름의 아이폰이 여러 대입니다. 저장한 아이폰을 쓰려면 --iphone을 빼세요.";
    NoNamedMatch
        "No online iPhone matches that name. Some have no name. Run `{ohand} setup` in a terminal without --iphone."
        "그 이름으로 연결할 아이폰이 없습니다. 이름이 없는 아이폰이 있습니다. 터미널에서 --iphone을 빼고 `{ohand} setup` 명령을 실행하세요.";
    ChoicesChanged
        "I could not confirm that choice in Tailscale. Check the list and run setup again."
        "Tailscale에서 선택한 아이폰을 확인할 수 없습니다. 목록을 확인하고 setup을 다시 실행하세요.";
    ManyAlone
        "Several of your iPhones are in Tailscale, and I do not try them all. To choose one, run `{ohand} setup --iphone NAME` with one of these names. {detail}"
        "Tailscale에 아이폰이 여러 대 있어서 모두 접속해 보지는 않습니다. 다음 이름 가운데 하나를 NAME 자리에 넣어 `{ohand} setup --iphone NAME` 명령을 실행하세요. {detail}";
    NoSuchIphone
        "None of your iPhones in Tailscale has the name that you gave. These are online. {detail}"
        "Tailscale에 그 이름의 아이폰이 없습니다. 지금 켜져 있는 것은 이렇습니다. {detail}";
    OtherSaved
        "Your saved iPhone is called {detail}, and that is not the name that you gave. Nothing was changed. To connect another iPhone, add --pair-again to the same command."
        "저장된 아이폰의 이름은 {detail}입니다. 넣은 이름과 다릅니다. 바뀐 것은 없습니다. 다른 아이폰을 연결하려면 같은 명령에 --pair-again을 붙이세요.";
    SavedUnnamed
        "ohand cannot tell the name of your saved iPhone now, so it did not connect. Nothing was changed. To use the saved one, leave out --iphone."
        "지금은 저장된 아이폰의 이름을 알 수 없어서 연결하지 않았습니다. 바뀐 것은 없습니다. 저장된 아이폰을 쓰려면 --iphone을 빼세요.";
    OtherIphone
        "The iPhone that you paired is not in Tailscale yet. Open the Tailscale app on that one and turn it on. If you never typed digits, press Control-C and run `{ohand} setup --pair-again`."
        "페어링한 아이폰이 아직 Tailscale에 없습니다. 그 아이폰에서 Tailscale 앱을 열고 켜세요. 숫자를 넣은 적이 없으면 Control-C를 누르고 `{ohand} setup --pair-again` 명령을 실행하세요.";
    PairingFromBefore
        "The iPhone that you paired last is not in Tailscale. I go on with the one from before."
        "마지막에 페어링한 아이폰이 Tailscale에 없습니다. 전에 쓰던 아이폰으로 이어 가겠습니다.";
    ZonesLeftBehind
        "Some parts were off limits at the address from before, and are not at this one. If it is the same iPhone, run `{ohand} zone set` with --off-limits again for these. {detail}"
        "전 주소에서 손대지 못하게 한 구역이 이 주소에는 없습니다. 같은 아이폰이면 다음 구역마다 `{ohand} zone set` 명령을 --off-limits와 함께 다시 실행하세요. {detail}";
    OtherDevice
        "Something else answered in place of your iPhone, so I stopped. Only if you erased the iPhone, run `{ohand} setup --pair-again`."
        "아이폰이 아닌 다른 기기가 대신 답해서 멈췄습니다. 아이폰을 초기화했을 때만 `{ohand} setup --pair-again` 명령을 실행하세요.";

    // Connecting.
    Connecting
        "Connecting to your iPhone. Keep it unlocked. This can take a minute."
        "아이폰에 연결하고 있습니다. 잠기지 않게 두세요. 1분쯤 걸릴 수 있습니다.";
    Preparing
        "The iPhone is getting ready, as after every restart. Keep it unlocked."
        "아이폰이 준비하고 있습니다. 다시 시작한 뒤에는 늘 이렇습니다. 잠기지 않게 두세요.";
    ThroughRelay
        "The way to your iPhone goes through a Tailscale relay, so this can be slow. It may be faster with the iPhone on the same Wi-Fi as this computer."
        "아이폰과 이 컴퓨터가 Tailscale의 중계 서버를 거쳐 이어져 있어서 느릴 수 있습니다. 둘을 같은 와이파이에 두면 빨라질 수 있습니다.";
    Connected
        "Connected to your iPhone. I got a picture, but did not check screen reading or input."
        "아이폰에 연결했습니다. 화면 사진은 받았지만 화면 읽기와 실제 조작은 확인하지 않았습니다.";
    TrySeven
        "Press 7 once if Calculator is open at zero with no calculation in progress? Type y and press Return to agree."
        "계산기가 열려 있고 진행 중인 계산 없이 0이 표시되면 7을 한 번 누를까요? 동의하면 y를 넣고 Return을 누르세요.";
    ConnectedUnseen
        "Connected to your iPhone. I did not look at the screen or test input. Open an unprotected app to check screen reading."
        "아이폰에 연결했습니다. 화면 읽기와 실제 조작은 확인하지 않았습니다. 화면 읽기를 확인하려면 보호하지 않은 앱을 여세요.";
    Locked
        "The iPhone is locked. Unlock it."
        "아이폰이 잠겨 있습니다. 잠금을 푸세요.";
    DeveloperModeOff
        "Developer Mode is off. On the iPhone, open {settings}, then {privacy}, then {developer_mode}, and turn it on. The iPhone restarts. Then unlock it."
        "개발자 모드가 꺼져 있습니다. 아이폰에서 {settings}, {privacy}, {developer_mode} 순서로 열어 켜세요. 아이폰이 다시 시작되면 잠금을 푸세요.";
    Restarting
        "The iPhone is restarting."
        "아이폰이 다시 시작되고 있습니다.";
    Back
        "The iPhone is back. Unlock it."
        "아이폰이 돌아왔습니다. 잠금을 푸세요.";
    NotOnWifi
        "The iPhone does not take connections now. Turn on Wi-Fi on it, and unlock it. Any Wi-Fi is fine."
        "아이폰이 지금 연결을 받지 않습니다. 아이폰의 와이파이를 켜고 잠금을 푸세요. 어떤 와이파이든 됩니다.";
    NoAnswer
        "The iPhone does not answer. Wake it and unlock it."
        "아이폰이 답하지 않습니다. 화면을 켜고 잠금을 푸세요.";
    NotReady
        "The iPhone did not get ready. Keep it unlocked. If this stays so, restart the iPhone."
        "아이폰이 준비를 마치지 못했습니다. 잠기지 않게 두세요. 계속 이러면 아이폰을 다시 시작하세요.";
    InUse
        "Another ohand uses the iPhone now. I go on when it is done."
        "다른 ohand가 지금 아이폰을 쓰고 있습니다. 끝나면 이어 가겠습니다.";
    Proxy
        "The proxy did not connect to the iPhone. Check that it runs and allows connections to the iPhone."
        "프록시가 아이폰에 연결하지 못했습니다. 프록시가 켜져 있고 아이폰으로 가는 연결을 허용하는지 확인하세요.";
    Tunnel
        "Only the first of two connections worked. Often a firewall is on the way. Allow the connection there."
        "연결 두 개 중 첫 번째만 됐습니다. 방화벽이 막는 일이 많습니다. 방화벽에서 이 연결을 허용하세요.";
    Unknown
        "That did not work yet. Keep the iPhone unlocked and on Wi-Fi. {detail}"
        "아직 되지 않았습니다. 아이폰을 와이파이에 연결하고 잠기지 않게 두세요. 이유는 영어로 이렇습니다. {detail}";
    Failed
        "Setup cannot go on. {detail}"
        "더 이어 갈 수 없습니다. 이유는 영어로 이렇습니다. {detail}";
    Taken
        "You have control of the iPhone. To go on, run `{ohand} give` in another window."
        "지금은 에이전트가 아이폰을 쓰지 못하게 해 두셨습니다. 이어 가려면 다른 창에서 `{ohand} give` 명령을 실행하세요.";
    Served
        "A server of ohand is running and uses the iPhone. Stop it first: press Control-C in its window, or run `{ohand} setup --not-at-login` if it starts at login. Nothing was changed."
        "ohand 서버가 실행 중이고 아이폰을 쓰고 있습니다. 먼저 그 서버를 멈추세요. 서버가 켜진 창에서 Control-C를 누르거나, 로그인할 때 시작되는 서버라면 `{ohand} setup --not-at-login` 명령을 실행하세요. 바뀐 것은 없습니다.";
    AlreadyServed
        "ohand is already running for this iPhone, so nothing was checked."
        "이 아이폰을 위한 ohand가 이미 실행 중이어서 따로 확인하지 않았습니다.";

    // A damaged file.
    ProxyUnknown
        "The file with the saved iPhone is damaged, so I cannot tell if you had set up a proxy. I connect without a proxy. If you need one, press Control-C, and use `ohand use` with --proxy instead."
        "저장된 아이폰 파일이 망가져 프록시를 쓰셨는지 알 수 없습니다. 프록시 없이 연결합니다. 필요하면 Control-C를 누르고, 대신 `ohand use` 명령에 --proxy를 붙여 쓰세요.";
    NeedAProxy
        "The file with the saved iPhone is damaged, so I cannot tell if you had set up a proxy. If you need one, press Control-C, and use `ohand use` with --proxy instead. To go on without a proxy, press Return."
        "저장된 아이폰 파일이 망가져 프록시를 쓰셨는지 알 수 없습니다. 필요하면 Control-C를 누르고, 대신 `ohand use` 명령에 --proxy를 붙여 쓰세요. 프록시 없이 이어 가려면 Return을 누르세요.";
    NeedAProxyAlone
        "The file with the saved iPhone is damaged, so I cannot tell if you had set up a proxy, and I did not connect. If you need one, use `ohand use` with --proxy. To go on without a proxy, run `{ohand} setup` in a terminal."
        "저장된 아이폰 파일이 망가져 프록시를 쓰셨는지 알 수 없어 연결하지 않았습니다. 필요하면 `ohand use` 명령에 --proxy를 붙여 쓰세요. 프록시 없이 이어 가려면 터미널에서 `{ohand} setup` 명령을 실행하세요.";
    NotAnswered
        "Nobody answered, so I did not connect. Run `{ohand} setup` again in a terminal to go on."
        "답이 없어 연결하지 않았습니다. 이어 가려면 터미널에서 `{ohand} setup` 명령을 다시 실행하세요.";

    // Letting an agent in.
    MayBoth
        "Now let your agent in. It may see the iPhone and control it."
        "이제 에이전트를 초대합니다. 에이전트가 아이폰을 보고 조작할 수 있게 됩니다.";
    MaySee
        "Now let your agent in. It may see the iPhone, but not control it."
        "이제 에이전트를 초대합니다. 에이전트가 아이폰을 볼 수 있지만 조작하지는 못합니다.";
    MayControl
        "Now let your agent in. It may control the iPhone, but not see it."
        "이제 에이전트를 초대합니다. 에이전트가 아이폰을 조작할 수 있지만 보지는 못합니다.";
    OthersWait
        "Other agents cannot use the iPhone until this invitation is used or ends. If you already had control, they still cannot use it afterward."
        "초대가 쓰이거나 끝날 때까지 다른 에이전트는 아이폰을 쓸 수 없습니다. 미리 아이폰을 되찾아 두셨다면 그 뒤에도 에이전트는 쓸 수 없습니다.";
    WillTry
        "Keep the iPhone unlocked. The invitation asks your agent to open Calculator and press 7 once only at zero with no calculation in progress."
        "아이폰이 잠기지 않게 두세요. 초대하면 에이전트가 계산기를 열고 진행 중인 계산 없이 표시가 0일 때만 7을 한 번 누릅니다.";
    MustReach
        "Your agent's computer has to reach this one over Tailscale."
        "에이전트의 컴퓨터에서 Tailscale로 이 컴퓨터에 연결할 수 있어야 합니다.";
    PressReturn
        "Unlock the iPhone and press Return here. The invitation opens on the iPhone."
        "아이폰의 잠금을 풀고 여기서 Return을 누르세요. 아이폰에 초대 화면이 열립니다.";
    OtherWays
        "If you talk to your agent on this computer, type c and press Return instead. That copies the invitation here. For more ways, type h."
        "이 컴퓨터에서 에이전트와 대화한다면 대신 c를 넣고 Return을 누르세요. 초대를 여기서 복사합니다. 다른 방법은 h를 넣으면 말합니다.";
    MoreWays
        "Type a and press Return for a short address to open on the iPhone. Type q for a QR code, which someone has to see."
        "아이폰에서 열 짧은 주소를 들으려면 a를 넣고 Return을 누르세요. 눈으로 봐야 하는 QR 코드는 q를 넣으면 나옵니다.";
    NoPage
        "The iPhone cannot open the invitation. To copy it here, type c and press Return. {detail}"
        "아이폰에서 초대 화면을 열 수 없습니다. 여기서 복사하려면 c를 넣고 Return을 누르세요. 이유는 영어로 이렇습니다. {detail}";
    Opening
        "Opening the invitation on the iPhone."
        "아이폰에 초대 화면을 여는 중입니다.";
    IsOpen
        "The invitation is open on the iPhone. Press the button Invite an agent there."
        "아이폰에 초대 화면이 열렸습니다. 거기서 에이전트 초대하기 단추를 누르세요.";
    PageLocked
        "The iPhone is locked. Unlock it, and the invitation opens."
        "아이폰이 잠겨 있습니다. 잠금을 풀면 초대 화면이 열립니다.";
    PageUnconfirmed
        "I could not tell whether the invitation opened. Check the iPhone."
        "초대 화면이 열렸는지 확인하지 못했습니다. 아이폰을 확인하세요.";
    NotOpen
        "The invitation did not open on the iPhone. To try again, press Return. To copy it here instead, type c and press Return. {detail}"
        "아이폰에 초대 화면이 열리지 않았습니다. 다시 열려면 Return을 누르세요. 대신 여기서 복사하려면 c를 넣고 Return을 누르세요. 이유는 영어로 이렇습니다. {detail}";
    Invited
        "If you have not given your agent the invitation yet, choose Copy on the iPhone and paste it once. Otherwise wait for the connection."
        "아직 초대를 주지 않았다면 아이폰에서 복사하기를 누르고 에이전트에게 한 번만 붙여 넣으세요. 이미 줬다면 연결을 기다리세요.";
    MadeHere
        "Give your agent the invitation from this computer only once. If you already did, wait for it to connect."
        "이 컴퓨터에서 만든 초대를 에이전트에게 한 번만 주세요. 이미 줬다면 연결을 기다리세요.";
    Copied
        "Copied. Paste the invitation to your agent once if you have not already done so."
        "복사했습니다. 아직 붙여 넣지 않았다면 에이전트에게 한 번만 붙여 넣으세요.";
    GiveText
        "I could not copy the invitation here. Give your agent the following text only once."
        "여기서 초대를 복사하지 못했습니다. 이제 나오는 글을 에이전트에게 한 번만 주세요.";
    TextEnds
        "That was the end of the text for your agent."
        "에이전트에게 줄 글은 여기까지입니다.";
    DoNotPaste
        "Do not paste this text. I could not confirm the invitation is still valid."
        "이 글을 붙여 넣지 마세요. 초대가 아직 유효한지 확인하지 못했습니다.";
    OnlyOnce
        "If you already gave your agent the invitation, do not paste it again. I can show the text only once."
        "초대를 이미 줬다면 다시 붙여 넣지 마세요. 초대 글은 한 번만 보여 드립니다.";
    ShortAddress
        "On the iPhone, open {detail} in Safari."
        "아이폰의 Safari에서 {detail} 주소를 여세요.";
    PageDigits
        "Then type these six digits there: {detail}. To hear the address letter by letter, type s and press Return."
        "그다음 거기에 이 숫자 여섯 개를 넣으세요. {detail}. 주소를 한 글자씩 들으려면 s를 넣고 Return을 누르세요.";
    Spelled
        "Letter by letter, the address is {detail}."
        "주소를 한 글자씩 말하면 {detail}입니다.";
    QrBelow
        "A QR code comes next. Point the camera of the iPhone at it."
        "이제 QR 코드가 나옵니다. 아이폰의 카메라로 비추세요.";
    ConnectionUnconfirmed
        "The invitation was used. Do not paste it again. Ask your agent whether it connected."
        "초대가 쓰였습니다. 다시 붙여 넣지 마세요. 에이전트에게 연결됐는지 물어보세요.";
    AgentConnected
        "Your agent is connected."
        "에이전트가 연결됐습니다.";
    AgentConnectedFrom
        "Your agent is connected. It runs on {detail}."
        "에이전트가 {detail}에서 연결했습니다.";
    TriesIt
        "If Calculator already shows 7, your agent should leave it alone. Ask what it found."
        "계산기에 이미 7이 표시되면 에이전트는 그대로 두어야 합니다. 무엇을 확인했는지 물어보세요.";
    AskIt
        "Ask your agent to open Calculator and tell you what it shows without pressing a key."
        "에이전트에게 계산기를 열고 아무 키도 누르지 않은 채 표시된 내용을 알려 달라고 하세요.";
    AgentsStillPaused
        "You still have control of the iPhone. Agents that were already connected still cannot use it."
        "아이폰을 되찾아 둔 상태가 유지됩니다. 이미 연결된 에이전트도 여전히 아이폰을 쓸 수 없습니다.";
    YouHaveControl
        "You still have control of the iPhone. Run `{ohand} give` only if you want all connected agents to use it."
        "아이폰을 되찾아 둔 상태입니다. 연결된 모든 에이전트가 아이폰을 쓰도록 하려는 경우에만 `{ohand} give` 명령을 실행하세요.";
    HearsNoMore
        "I cannot hear what you type here any more. To go on, press Control-C and run the same command again."
        "여기에 입력하는 글을 더는 받지 못합니다. 이어 가려면 Control-C를 누르고 같은 명령을 다시 실행하세요.";
    InviteUnknown
        "I could not check this invitation. Do not paste it again. Ask your agent whether it connected."
        "이 초대의 상태를 확인하지 못했습니다. 다시 붙여 넣지 말고 에이전트에게 연결됐는지 물어보세요.";
    NobodyCameIn
        "The invitation is over, and nobody used it. If your agent could not connect, check that its computer is in the same Tailscale network, and that the access rules there let it reach this one."
        "초대가 끝났고, 아무도 쓰지 않았습니다. 에이전트가 연결하지 못했다면 에이전트의 컴퓨터가 같은 Tailscale 네트워크에 있는지, Tailscale의 접근 규칙이 막지 않는지 확인하세요.";
    GuessedOut
        "The invitation is over, because a wrong code was entered on the iPhone five times."
        "아이폰에서 틀린 숫자를 다섯 번 넣어 초대가 끝났습니다.";
    ServerEnded
        "The server of ohand ended, so the invitation is over."
        "ohand 서버가 끝나서 초대도 끝났습니다.";
    Asks
        "An agent on another computer of yours asks to be let in. The computer is called {detail}."
        "내 다른 컴퓨터의 에이전트가 초대해 달라고 합니다. 그 컴퓨터의 이름은 {detail}입니다.";
    AsksWith
        "Its number is {detail}. Allow it on the iPhone only if your agent shows the same number."
        "숫자는 {detail}입니다. 에이전트가 같은 숫자를 보여 줄 때만 아이폰에서 허용하세요.";
    AsksNoMore
        "The other computer does not ask any more."
        "다른 컴퓨터가 더는 묻지 않습니다.";
    Allowed
        "You allowed the request. Wait for your agent to confirm the connection."
        "요청을 허용했습니다. 에이전트가 연결을 확인할 때까지 기다리세요.";
    MayNotHaveStopped
        "Agents have control again. It is not known whether the one that used the iPhone stopped before. To stop everything, run `{ohand} take`."
        "에이전트가 다시 아이폰을 쓸 수 있습니다. 전에 쓰던 에이전트가 멈췄는지는 알 수 없습니다. 모두 멈추려면 `{ohand} take` 명령을 실행하세요.";
    AgentStays
        "Stopped. Your agent stays connected. To disconnect it, run `{ohand} connections`, and then `{ohand} disconnect` with the number from there."
        "멈췄습니다. 에이전트는 계속 연결돼 있습니다. 끊으려면 `{ohand} connections` 명령을 실행하고, 거기에 나온 번호를 넣어 `{ohand} disconnect` 명령을 실행하세요.";
    WaitStopped
        "Stopped waiting. Your agent may still connect. Check with your agent and run `{ohand} connections`."
        "기다리기를 멈췄습니다. 에이전트가 나중에 연결될 수 있습니다. 에이전트에게 물어보고 `{ohand} connections` 명령을 실행하세요.";
    InviteStopped
        "Stopped. The invitation is worth nothing now."
        "멈췄습니다. 이 초대는 이제 쓸 수 없습니다.";

    // Pairing for an agent on another computer.
    ForAgent
        "I help your agent on another computer to pair with your iPhone. Then it connects by itself, and this computer can be off. Do this only on a computer that you trust."
        "다른 컴퓨터의 에이전트를 아이폰과 페어링합니다. 그다음에는 에이전트가 직접 연결하니 이 컴퓨터는 꺼도 됩니다. 믿을 수 있는 컴퓨터에서만 하세요.";
    OnlyMistakes
        "The rules of ohand, for example for protected apps, are then on the agent's computer. They prevent mistakes. They cannot stop an agent that wants to get around them."
        "보호한 앱 같은 ohand의 규칙은 에이전트의 컴퓨터에 있게 됩니다. 실수는 막지만, 에이전트가 일부러 어기는 것은 막지 못합니다.";
    HowToStop
        "To stop it for sure, turn off Tailscale on the iPhone. To end it for good, remove its pairing, called orchardhand agent, on the iPhone."
        "확실하게 멈추려면 아이폰에서 Tailscale을 끄세요. 아주 끝내려면 아이폰에서 orchardhand agent라는 이름의 페어링을 지우세요.";
    ReadyForAgent
        "Your agent needs ohand on its own computer first. When it has that, and you want to go on, press Return here. Then you have 10 minutes."
        "먼저 에이전트의 컴퓨터에 ohand가 있어야 합니다. 준비가 됐고 이어 가려면 여기서 Return을 누르세요. 그때부터 10분 안에 끝내야 합니다.";
    CopiedForAgent
        "Copied. Paste it to your agent. The text is a secret and works once. To copy it again, press Return here."
        "복사했습니다. 에이전트에게 붙여 넣으세요. 이 글은 비밀이고 한 번만 쓸 수 있습니다. 다시 복사하려면 여기서 Return을 누르세요.";
    TextForAgent
        "This computer has no clipboard. Give your agent the text that comes next. It is a secret and works once."
        "이 컴퓨터에서는 복사할 수 없습니다. 이제 나오는 글을 에이전트에게 주세요. 이 글은 비밀이고 한 번만 쓸 수 있습니다.";
    WhichNumber
        "An agent asks for the key to your iPhone. Type the number that your agent tells you, and press Return. A wrong number ends this. If your agent tells you none, press Control-C."
        "에이전트가 아이폰의 열쇠를 받으려고 합니다. 에이전트가 알려 준 숫자를 넣고 Return을 누르세요. 틀리면 여기서 끝납니다. 알려 준 숫자가 없으면 Control-C를 누르세요.";
    OtherNumber
        "That is not the number of the agent that asks, so I stopped. If your agent told you exactly this number, someone else may have the text. It is worth nothing now."
        "지금 묻는 에이전트의 숫자가 아니어서 멈췄습니다. 에이전트가 알려 준 숫자가 정말 그것이면 다른 사람이 글을 가지고 있을 수 있습니다. 그 글은 이제 쓸 수 없습니다.";
    ThatNumber
        "That is your agent."
        "내 에이전트가 맞습니다.";
    AgentPaired
        "Paired. Now your agent connects to the iPhone by itself. Keep the iPhone unlocked. This can take a minute."
        "페어링했습니다. 이제 에이전트가 아이폰에 직접 연결합니다. 아이폰이 잠기지 않게 두세요. 1분쯤 걸릴 수 있습니다.";
    AgentReached
        "Your agent is connected to your iPhone by itself. You can turn this computer off now. To stop the agent, turn off Tailscale on the iPhone."
        "에이전트가 아이폰에 직접 연결했습니다. 이제 이 컴퓨터는 꺼도 됩니다. 에이전트를 멈추려면 아이폰에서 Tailscale을 끄세요.";
    AgentNotYet
        "Your agent has the pairing, but did not reach the iPhone yet. Unlock the iPhone, and check that Tailscale is on there. Then ask your agent to run ohand status. This computer is not needed for that."
        "에이전트가 페어링을 받았지만 아직 아이폰에 연결하지 못했습니다. 아이폰의 잠금을 풀고 Tailscale이 켜져 있는지 확인하세요. 그다음 에이전트에게 ohand status를 실행해 달라고 하세요. 이 컴퓨터는 없어도 됩니다.";
    AgentLostIt
        "The iPhone is paired, but your agent could not save the pairing. Remove the new orchardhand agent on the iPhone. To try again, run `{ohand} pair --for-agent`."
        "아이폰과 페어링했지만 에이전트가 페어링 정보를 저장하지 못했습니다. 아이폰에서 새로 생긴 orchardhand agent를 지우세요. 다시 하려면 `{ohand} pair --for-agent` 명령을 실행하세요.";
    AgentSilent
        "The iPhone is paired with your agent's computer, but I did not hear if the agent reached the iPhone. Ask your agent to run ohand status."
        "아이폰과 에이전트의 컴퓨터를 페어링했지만, 에이전트가 아이폰에 연결했는지는 듣지 못했습니다. 에이전트에게 ohand status를 실행해 달라고 하세요.";
    AgentOtherVersion
        "Your agent has another version of ohand, so they do not understand each other. Use the same version on both computers."
        "에이전트의 ohand와 이 컴퓨터의 ohand가 버전이 달라 서로 통하지 않습니다. 두 컴퓨터에 같은 버전을 쓰세요.";
    AgentLeft
        "Your agent stopped, or the connection to it was lost."
        "에이전트가 멈췄거나 에이전트와의 연결이 끊겼습니다.";
    TextUsedTwice
        "The text was used twice, so I stopped. If your agent did not do that itself, someone else has the text. It is worth nothing now."
        "글이 두 번 쓰여서 멈췄습니다. 에이전트가 직접 한 일이 아니라면 다른 사람이 글을 가지고 있습니다. 그 글은 이제 쓸 수 없습니다.";
    NotInList
        "This computer could not show itself to the iPhone on the Wi-Fi. Check that Wi-Fi is on here, and that this terminal may find devices on the local network."
        "이 컴퓨터가 와이파이에서 아이폰에 보이지 않습니다. 여기서 와이파이가 켜져 있는지, 이 터미널이 로컬 네트워크의 기기를 찾아도 되는지 확인하세요.";
    TenMinutesOver
        "The 10 minutes are over, so I stopped."
        "10분이 지나 멈췄습니다.";
    TooManyForAgent
        "The digits did not match many times, so I stopped. If that was not you, somebody else on this Wi-Fi may be trying."
        "숫자가 여러 번 맞지 않아 멈췄습니다. 직접 넣은 것이 아니면 같은 와이파이의 다른 사람이 시도하고 있을 수 있습니다.";
    NotForAgent
        "I cannot help your agent now. {detail}"
        "지금은 에이전트를 도울 수 없습니다. 이유는 영어로 이렇습니다. {detail}";
    ForAgentAgain
        "Nothing was paired. To try again, run `{ohand} pair --for-agent`."
        "이번에는 페어링이 이루어지지 않았습니다. 다시 하려면 `{ohand} pair --for-agent` 명령을 실행하세요.";
    MaybePaired
        "The iPhone may have been paired all the same. Look there for a new orchardhand agent in the list of paired computers. Remove it, unless you are sure that your agent is connected. To try again, run `{ohand} pair --for-agent`."
        "그래도 아이폰은 페어링됐을 수 있습니다. 아이폰에서 페어링된 컴퓨터 목록을 열고 새로 추가된 orchardhand agent가 있는지 확인하세요. 에이전트가 연결된 것이 확실하지 않으면 지우세요. 다시 하려면 `{ohand} pair --for-agent` 명령을 실행하세요.";
    ForAgentStopped
        "Stopped. The text for your agent is worth nothing now."
        "멈췄습니다. 에이전트에게 준 글은 이제 쓸 수 없습니다.";
    ManyForAgent
        "Several of your iPhones are in Tailscale, and your agent hears only of one. To choose it, run `{ohand} pair --for-agent --iphone NAME` with one of these names. {detail}"
        "Tailscale에 아이폰이 여러 대 있습니다. 에이전트에게는 한 대만 알려 줍니다. 다음 이름 가운데 하나를 NAME 자리에 넣어 `{ohand} pair --for-agent --iphone NAME` 명령을 실행하세요. {detail}";

    // The end of setup.
    HasAgent
        "An agent has been let in before. To let in another one, run `{ohand} invite`."
        "전에 초대한 에이전트가 있습니다. 다른 에이전트를 초대하려면 `{ohand} invite` 명령을 실행하세요.";
    MayStay
        "Agents were let in before, but ohand did not note for which iPhone. May they use this one? For yes, type y and press Return. For no, only press Return, and they are disconnected."
        "전에 초대한 에이전트가 있는데, 어느 아이폰을 쓰게 했는지는 기록이 없습니다. 이 아이폰을 쓰게 할까요? 그렇게 하려면 y를 넣고 Return을 누르세요. 아니면 Return만 누르세요. 그러면 그 에이전트의 연결을 끊습니다.";
    LeftOut
        "Agents that were let in before cannot use this iPhone. Each one needs a new invitation."
        "전에 초대한 에이전트는 이 아이폰을 쓸 수 없습니다. 쓰게 하려면 다시 초대하세요.";
    NeverCame
        "I could not confirm a connection for this invitation. Check with your agent."
        "이 초대로 연결됐는지 확인하지 못했습니다. 에이전트에게 물어보세요.";
    AgentAbsent
        "The agent that used this invitation is not connected. Input is unconfirmed."
        "이 초대를 쓴 에이전트가 연결되어 있지 않습니다. 입력은 확인하지 못했습니다.";
    InviteAgain
        "Press Return only if you need a new invitation."
        "새 초대가 필요할 때만 Return을 누르세요.";
    NotInvited
        "I could not confirm the invitation. Check with your agent before trying again. {detail}"
        "초대를 확인하지 못했습니다. 다시 시도하기 전에 에이전트에게 물어보세요. 이유는 영어로 이렇습니다. {detail}";
    WhileOpen
        "Keep this window open while your agent uses the iPhone."
        "에이전트가 아이폰을 쓰는 동안 이 창을 열어 두세요.";
    WaitingForInput
        "Waiting for your agent to send input, up to 90 seconds after it opens an app. To skip just this wait, type k and press Return."
        "에이전트가 입력을 보내기를 기다립니다. 앱을 연 뒤 최대 90초까지 기다립니다. 기다리는 단계만 건너뛰려면 k를 넣고 Return을 누르세요.";
    StillWaitingForInput
        "A finger or key may still be down. I will keep waiting. Once the input ends, type k and press Return to skip the wait."
        "아직 손가락이나 키가 눌려 있을 수 있어 계속 기다립니다. 입력이 끝나면 k를 넣고 Return을 눌러 대기를 건너뛸 수 있습니다.";
    SkippedWait
        "Skipped the wait. Input is unconfirmed. Your agent's permissions are unchanged. To take the iPhone back, run `{ohand} take`."
        "대기를 건너뛰었습니다. 입력은 확인하지 못했습니다. 에이전트의 권한은 그대로입니다. 아이폰을 되찾으려면 `{ohand} take` 명령을 실행하세요.";
    AllSet
        "Your agent sent input. Ask it what changed on the screen. To take the iPhone back at any time, run `{ohand} take`."
        "에이전트가 입력을 보냈습니다. 화면에서 무엇이 바뀌었는지 물어보세요. 언제든 아이폰을 되찾으려면 `{ohand} take` 명령을 실행하세요.";
    OnlyBegan
        "I could not confirm a tap. Ask your agent what Calculator showed. To take the iPhone back at any time, run `{ohand} take`."
        "눌렀는지 확인하지 못했습니다. 계산기에 무엇이 표시됐는지 에이전트에게 물어보세요. 언제든 아이폰을 되찾으려면 `{ohand} take` 명령을 실행하세요.";
    AtLogin
        "Start ohand by itself when you log in to this computer? Then you can close this window. For yes, type y and press Return. For no, only press Return."
        "로그인하면 ohand가 저절로 시작되게 할까요? 그러면 이 창을 닫아도 됩니다. 그렇게 하려면 y를 넣고 Return을 누르세요. 아니면 Return만 누르세요.";
    CannotStartAtLogin
        "ohand cannot start by itself yet, and nothing was changed. When the reason is solved, run `{ohand} setup --at-login`. {detail}"
        "아직 ohand가 저절로 시작되게 할 수 없습니다. 바뀐 것은 없습니다. 이유를 해결한 뒤 `{ohand} setup --at-login` 명령을 실행하세요. 이유는 영어로 이렇습니다. {detail}";
    OtherProgram
        "ohand cannot start by itself yet, and nothing was changed. This ohand was not put there by the install script. Move it away, install ohand with the script, and run its setup with --at-login."
        "아직 ohand가 저절로 시작되게 할 수 없습니다. 바뀐 것은 없습니다. 지금 있는 ohand는 설치 스크립트로 넣은 것이 아닙니다. 다른 곳으로 옮기고, 설치 스크립트로 다시 설치한 뒤, setup에 --at-login을 붙여 실행하세요.";
    KeepOpen
        "Then keep this window open. To stop ohand, press Control-C."
        "그러면 이 창을 열어 두세요. ohand를 멈추려면 Control-C를 누르세요.";
    StartsAtLogin
        "ohand runs now, and starts by itself when you log in. You can close this window. To turn that off, run `{ohand} setup --not-at-login`."
        "ohand가 실행 중이고, 로그인하면 저절로 시작됩니다. 이 창은 닫아도 됩니다. 끄려면 `{ohand} setup --not-at-login` 명령을 실행하세요.";
    NotAtLogin
        "ohand could not be made to start by itself. To let your agent go on, run `{ohand} serve` and keep that window open. {detail}"
        "ohand가 저절로 시작되게 하지 못했습니다. 에이전트가 계속 쓰게 하려면 `{ohand} serve` 명령을 실행하고 그 창을 열어 두세요. 이유는 영어로 이렇습니다. {detail}";
    LoginUnchanged
        "A server for this iPhone runs already, so nothing was changed about the login. If it does not start by itself yet, stop it and run `{ohand} setup --at-login` again."
        "이 아이폰의 서버가 이미 실행 중이라서 로그인 설정은 바꾸지 않았습니다. 아직 저절로 시작되지 않는다면, 서버를 멈추고 `{ohand} setup --at-login` 명령을 다시 실행하세요.";
    NoLongerAtLogin
        "ohand does not start by itself now."
        "이제 ohand가 저절로 시작되지 않습니다.";

    // What the server has to say meanwhile.
    Reused
        "The invitation for {detail} came a second time, so its agent was disconnected. If the agent did not do that itself, someone else has the text."
        "{detail}에게 준 초대가 두 번 들어와서 그 에이전트의 연결을 끊었습니다. 에이전트가 직접 한 일이 아니라면 다른 사람이 초대 글을 가지고 있습니다.";
    InvitationUsed
        "An invitation was used just now, from {detail}. If that was not your agent, run `{ohand} connections`, and then `{ohand} disconnect` with the number from there."
        "방금 {detail}에서 초대를 썼습니다. 내 에이전트가 아니라면 `{ohand} connections` 명령을 실행하고, 거기에 나온 번호를 넣어 `{ohand} disconnect` 명령을 실행하세요.";
    MayBeHeld
        "A finger or key may still be down on the iPhone, because the iPhone did not confirm that it was lifted. If you cannot see the screen, restart the iPhone. Otherwise look at it."
        "아이폰에 손가락이나 키가 눌린 채로 남았을 수 있습니다. 화면을 볼 수 없으면 아이폰을 다시 시작하세요. 볼 수 있으면 화면을 확인하세요.";
    StillKeptOut
        "Agents may still be kept out. Check whether another invitation is open."
        "에이전트가 아직 아이폰을 쓰지 못할 수 있습니다. 다른 초대가 진행 중인지 확인하세요.";
    RefusedAway
        "Something outside your Tailscale network tried to connect, and was refused."
        "내 Tailscale 네트워크 밖에서 온 연결을 거절했습니다.";
    RefusedOther
        "Something that is not your iPhone tried to open the page for the iPhone, and was refused."
        "아이폰이 아닌 기기가 아이폰용 페이지를 열려고 해서 거절했습니다.";
    NotLogged
        "The activity log cannot be written now, so what agents do may be missing there."
        "지금 활동 기록을 쓸 수 없습니다. 에이전트가 한 일이 기록에 빠질 수 있습니다.";
    ControlUnchanged
        "The page in the browser could not change who has control. Run `{ohand} take` to take the iPhone back."
        "에이전트가 아이폰을 써도 되는지를 브라우저 페이지에서 바꾸지 못했습니다. 아이폰을 되찾으려면 `{ohand} take` 명령을 실행하세요.";
    NoneCanConnect
        "No agent can connect now. {detail}"
        "지금은 에이전트가 연결할 수 없습니다. 이유는 영어로 이렇습니다. {detail}";
    NotKept
        "A file from Apple that the iPhone needs could not be kept on this computer. It will be downloaded again next time."
        "아이폰에 필요한 Apple 파일을 이 컴퓨터에 저장하지 못했습니다. 다음에 다시 내려받습니다.";
    HookFailed
        "Something happened, and the program that you set for it with ohand hook did not work. {detail}"
        "무슨 일이 생기면 실행하도록 ohand hook 명령으로 정해 둔 프로그램이 작동하지 않았습니다. 이유는 영어로 이렇습니다. {detail}";
    KeyboardLate
        "The iPhone may not show its own keyboard for a moment."
        "아이폰 키보드가 잠시 나오지 않을 수 있습니다.";
    TakeUnsure
        "You took the iPhone back, but the command for that may not say whether everything stopped. To be sure, restart the iPhone, or look at its screen."
        "아이폰을 되찾았지만, 모두 멈췄는지 그 명령이 알려 주지 못할 수 있습니다. 확실히 멈추려면 아이폰을 다시 시작하세요. 볼 수 있으면 화면을 확인해도 됩니다.";
    CommandLost
        "A command from another window did not reach ohand. {detail}"
        "다른 창에서 실행한 명령이 ohand에 닿지 못했습니다. 이유는 영어로 이렇습니다. {detail}";
    NoCommands
        "Other commands that use the iPhone do not work while this window is open. {detail}"
        "이 창이 열려 있는 동안 아이폰을 쓰는 다른 명령은 작동하지 않습니다. 이유는 영어로 이렇습니다. {detail}";
    ListRefused
        "A list of steps from an agent was refused, because it could not be saved. {detail}"
        "에이전트가 보낸 작업 목록을 저장하지 못해서 거절했습니다. 이유는 영어로 이렇습니다. {detail}";
    DraftRefused
        "A draft that an agent made could not be saved. {detail}"
        "에이전트가 만든 초안을 저장하지 못했습니다. 이유는 영어로 이렇습니다. {detail}";
    AgentLoginRefused
        "An agent asked for a login that cannot work. {detail}"
        "에이전트가 로그인하려 했지만 할 수 없었습니다. 이유는 영어로 이렇습니다. {detail}";
    ShortcutClosed
        "The shortcut on the iPhone cannot stop your agents now. Do not count on it, even if it says something else. {detail}"
        "지금은 아이폰의 단축어로 에이전트를 멈출 수 없습니다. 단축어가 다르게 말해도 믿지 마세요. 이유는 영어로 이렇습니다. {detail}";
    VoiceClosed
        "The shortcut that asks by voice does not work now. Do not count on it, even if it says something else, and also not on \"stop\". {detail}"
        "지금은 단축어에 말로 부탁할 수 없습니다. 단축어가 다르게 말해도 믿지 마세요. \"멈춰\"라는 말도 듣지 않습니다. 이유는 영어로 이렇습니다. {detail}";
    ConnectionLost
        "The iPhone cannot be reached, and ohand keeps trying. {detail}"
        "아이폰과 통신할 수 없습니다. ohand가 계속 시도합니다. {detail}";
    IphoneWaits
        "The iPhone waits for you. {detail}"
        "아이폰에서 할 일이 있습니다. {detail}";
    ConnectionBack
        "The iPhone is responding again. Before repeating an action, check whether it worked."
        "아이폰이 다시 응답합니다. 같은 작업을 반복하기 전에 결과를 확인하세요.";
    NoView
        "The page that shows the iPhone in a browser does not work now. {detail}"
        "아이폰을 브라우저에서 보는 페이지가 지금 작동하지 않습니다. 이유는 영어로 이렇습니다. {detail}";
    NotServed
        "ohand stopped. To start it again, run `{ohand} serve`. {detail}"
        "ohand가 멈췄습니다. 다시 시작하려면 `{ohand} serve` 명령을 실행하세요. 이유는 영어로 이렇습니다. {detail}";
    Ended
        "ohand stopped. To start it again, run `{ohand} serve`."
        "ohand가 멈췄습니다. 다시 시작하려면 `{ohand} serve` 명령을 실행하세요.";
    StartIt
        "To let an agent use it, run `{ohand} serve`. Then run `{ohand} invite` in another window."
        "에이전트가 쓰게 하려면 `{ohand} serve` 명령을 실행하세요. 그다음 다른 창에서 `{ohand} invite` 명령을 실행하세요.";

    // `ohand take`, `ohand give` and who is connected.
    TookIt
        "You have control. Agents that use the iPhone through this computer can do nothing now."
        "이제 이 컴퓨터를 거치는 에이전트는 아이폰을 쓸 수 없습니다.";
    ToGiveBack
        "To let agents use it again, run `{ohand} give`."
        "다시 쓰게 하려면 `{ohand} give` 명령을 실행하세요.";
    GiveNeeds
        "Before you can give control back, something has to be solved. {detail}"
        "에이전트가 다시 쓰게 하기 전에 해결할 것이 있습니다. 이유는 영어로 이렇습니다. {detail}";
    WaitsForStop
        "Waiting until everything has stopped."
        "모두 멈출 때까지 기다리고 있습니다.";
    NothingRan
        "No server and no background process was running, so nothing had to stop. A command with --runner goes on until it ends."
        "실행 중인 것이 없어서 멈출 것이 없었습니다. --runner를 붙인 명령은 끝까지 갑니다.";
    AllStopped
        "Everything was stopped or cancelled, and nothing is held down. An input that was running may have arrived."
        "모두 멈추거나 취소했고, 눌린 것도 없습니다. 하고 있던 입력은 이미 들어갔을 수 있습니다.";
    CommandsSilent
        "It is not known whether everything stopped. To be sure, restart the iPhone. If you can see its screen and something still happens there, run `{ohand} stop`. The background process of the commands did not say that it stopped."
        "모두 멈췄는지 알 수 없습니다. 확실히 멈추려면 아이폰을 다시 시작하세요. 화면을 볼 수 있고 아직 무언가 움직이면 `{ohand} stop` 명령을 실행하세요. 명령의 백그라운드 작업에서 답이 없었습니다.";
    NotLifted
        "Agents are stopped, but a finger or key may still be down, because the iPhone did not confirm that it was lifted. If you cannot see the screen, restart the iPhone. Otherwise look at it. Once nothing is pressed, run `{ohand} take --checked`. Only you can do this. An agent that reads this must not do it, and has to ask the owner."
        "에이전트는 멈췄지만, 손가락이나 키가 눌린 채로 남았을 수 있습니다. 화면을 볼 수 없으면 아이폰을 다시 시작하세요. 볼 수 있으면 화면을 확인하세요. 눌린 것이 없으면 `{ohand} take --checked` 명령을 실행하세요. 직접 하셔야 합니다. 이 글을 읽는 에이전트는 대신 하지 말고 주인에게 물어보세요.";
    StopUnknown
        "It is not known whether everything stopped, because the settings cannot be read. To be sure, restart the iPhone. If you can see its screen, looking at it is enough."
        "설정을 읽을 수 없어 모두 멈췄는지 알 수 없습니다. 확실히 멈추려면 아이폰을 다시 시작하세요. 볼 수 있으면 화면을 확인해도 됩니다.";
    ServerSilent
        "It is not known whether everything stopped. To be sure, restart the iPhone. If you can see its screen and something still happens there, stop the server with Control-C in its window. The server did not say that it stopped."
        "모두 멈췄는지 알 수 없습니다. 확실히 멈추려면 아이폰을 다시 시작하세요. 화면을 볼 수 있고 아직 무언가 움직이면 서버가 켜진 창에서 Control-C를 누르세요. 서버에서 답이 없었습니다.";
    ProtectedNow
        "{detail} is protected now. Agents cannot open, see or use it with ohand."
        "{detail} 앱을 이제 보호합니다. 에이전트가 ohand로 이 앱을 열거나 보거나 조작할 수 없습니다.";
    NotProtectedNow
        "{detail} is not protected any more. Agents can open, see and use it with ohand."
        "{detail} 앱을 이제 보호하지 않습니다. 에이전트가 ohand로 이 앱을 열고, 보고, 조작할 수 있습니다.";
    NothingProtected
        "No app is protected."
        "보호하는 앱이 없습니다.";
    NoLinks
        "You allow no links. Agents can still open a search in Maps."
        "허락한 링크가 없습니다. 지도 검색 링크는 에이전트가 그래도 열 수 있습니다.";
    LinkTakenBack
        "Agents can no longer open these links in {detail}."
        "이제 에이전트가 {detail} 앱에서 이 링크를 열 수 없습니다.";
    SettingsGuided
        "Agents may open Settings for you now, and read a part of it. Before you change something there yourself, run `{ohand} take`."
        "이제 에이전트가 설정 앱을 대신 열고 그 일부를 읽을 수 있습니다. 설정을 직접 바꾸기 전에는 `{ohand} take` 명령을 실행하세요.";
    GaveIt
        "Agents have control. They have to look at the screen again first. An agent that may not see the screen can open apps right away."
        "이제 에이전트가 아이폰을 쓸 수 있습니다. 에이전트는 먼저 화면을 다시 봐야 합니다. 화면을 볼 수 없는 에이전트는 바로 앱을 열 수 있습니다.";
    GaveBefore
        "Agents already have control."
        "에이전트가 이미 아이폰을 쓸 수 있습니다.";
    KeptOut
        "You have control. To return it to the agents, run `{ohand} give`."
        "지금은 에이전트가 아이폰을 쓸 수 없습니다. 다시 쓰게 하려면 `{ohand} give` 명령을 실행하세요.";
    OneAgent
        "This is {detail}."
        "에이전트 {detail}입니다.";
    NoAgent
        "No agent is connected to this iPhone."
        "이 아이폰에 연결된 에이전트가 없습니다.";
    ToDisconnect
        "To disconnect one, run `{ohand} disconnect` with its number."
        "연결을 끊으려면 번호를 넣어 `{ohand} disconnect` 명령을 실행하세요.";
    Disconnecting
        "Disconnecting {detail}."
        "{detail}의 연결을 끊습니다.";
    AgentsGone
        "Number of agents disconnected: {detail}."
        "연결을 끊은 에이전트는 {detail}개입니다.";

    // Accepting a draft with `ohand skill accept`.
    DraftByAgent
        "An agent made this draft from what it did, and chose its name. The agent calls itself {detail}."
        "에이전트가 자기가 한 일로 이 초안을 만들고 이름도 붙였습니다. 에이전트가 밝힌 자기 이름은 {detail}입니다.";
    DraftOpens
        "This opens the app {detail}, and then does these steps."
        "{detail} 앱을 열고, 이어서 다음 단계를 합니다.";
    DraftNameKnown
        "The next step uses the name {detail}. The draft left it out, because it may be private. To save it, press Return. To save another name instead, type it and press Return."
        "다음 단계에 {detail} 이름이 있습니다. 개인적인 내용일 수 있어 초안에는 적지 않았습니다. 저장하려면 Return을 누르세요. 다른 이름을 저장하려면 그 이름을 넣고 Return을 누르세요.";
    DraftNameMissing
        "The draft left out the name in step {detail}, because it may be private. To save it, type it exactly as on the iPhone and press Return. To stop, only press Return."
        "{detail}단계의 이름은 개인적인 내용일 수 있어 초안에 적지 않았습니다. 저장하려면 아이폰에 나온 그대로 넣고 Return을 누르세요. 그만두려면 Return만 누르세요.";
    DraftSees
        "It checks that {detail} is on the screen."
        "화면에 {detail} 항목이 있는지 확인합니다.";
    DraftTypes
        "It types a text into {detail}. You or your agent give the text each time."
        "{detail} 칸에 글을 넣습니다. 글은 쓸 때마다 새로 받습니다.";
    DraftPicksField
        "It taps the field {detail}."
        "{detail} 칸을 누릅니다.";
    DraftAsks
        "It taps {detail}, and asks you each time before that."
        "{detail} 항목을 누릅니다. 누르기 전에 매번 묻습니다.";
    DraftTaps
        "It taps {detail}. Does that send, pay, delete or agree to something? To be asked each time, type y and press Return. If not, only press Return."
        "{detail} 항목을 누릅니다. 무엇을 보내거나, 돈을 내거나, 지우거나, 동의하는 단추인가요? 그렇다면 y를 넣고 Return을 누르세요. 그러면 매번 묻습니다. 아니면 Return만 누르세요.";
    DraftSave
        "That was the last step. Save this as {detail}? For yes, type y and press Return. For no, only press Return."
        "마지막 단계까지 들었습니다. {detail} 이름으로 저장할까요? 저장하려면 y를 넣고 Return을 누르세요. 아니면 Return만 누르세요.";
    DraftSaved
        "Saved. To use it, run `{ohand} do {detail}`."
        "저장했습니다. 쓰려면 `{ohand} do {detail}` 명령을 실행하세요.";
    TaskRepeated
        "You did these same steps {detail} times. To keep them as a preset, run `{ohand} skill draft NAME` now."
        "같은 단계를 {detail}번 했습니다. 프리셋으로 만들려면 지금 `{ohand} skill draft 이름` 명령을 실행하세요.";
    ChangeNotSeen
        "It is not known whether the screen changed. Run `{ohand} screen` to check."
        "화면 변화를 확인하지 못했습니다. 화면을 읽어 확인하려면 `{ohand} screen` 명령을 실행하세요.";
    DraftNotSaved
        "Nothing was saved. The draft is still there."
        "아무것도 저장하지 않았습니다. 초안은 그대로 있습니다.";
    PresetShown
        "Agents see its name and its app now. To take that back, run `{ohand} preset hide {detail}`."
        "이제 에이전트가 프리셋의 이름과 앱을 봅니다. 다시 숨기려면 `{ohand} preset hide {detail}` 명령을 실행하세요.";
    PresetNotShown
        "Agents do not see it."
        "에이전트에게 보이지 않습니다.";
    PresetHidden
        "Agents do not see it any more. What they saw before, they may remember."
        "이제 에이전트에게 보이지 않습니다. 전에 본 것은 기억하고 있을 수 있습니다.";
    NoteAccepted
        "Saved as {detail}. Agents get it when they use the app."
        "{detail} 이름으로 저장했습니다. 에이전트가 그 앱을 쓸 때 이 메모를 받습니다.";
    NoteSaved
        "Saved as {detail}."
        "{detail} 이름으로 저장했습니다.";
    NothingSaved
        "Nothing was saved."
        "아무것도 저장하지 않았습니다.";
    NothingChanged
        "Nothing was changed."
        "아무것도 바꾸지 않았습니다.";
    Removed
        "Removed."
        "지웠습니다.";
    NothingRemoved
        "Nothing was removed."
        "아무것도 지우지 않았습니다.";
    InviteLater
        "To let an agent use it, run `{ohand} invite` in a terminal."
        "에이전트가 쓰게 하려면 터미널에서 `{ohand} invite` 명령을 실행하세요.";

    // A new version.
    UpdateAsks
        "ohand {detail} is out. To install it now, type y and press Return. In the same way, l means later, s skips this version, n stops looking for new versions, and w tells you what is new. Only the owner may answer."
        "ohand의 새 버전은 {detail}입니다. 지금 설치하려면 y를 넣고 Return을 누르세요. 나중에 하려면 l, 이 버전을 건너뛰려면 s, 새 버전을 더 찾지 않으려면 n, 무엇이 바뀌었는지 알려면 w를 넣고 Return을 누르세요. 주인만 답할 수 있습니다.";
    UpdateNotUnderstood
        "I did not understand that."
        "알아듣지 못했습니다.";
    UpdateLetters
        "Type y to install it, l for later, s to skip it, n to stop looking, or w for what is new. Then press Return."
        "설치하려면 y, 나중에 하려면 l, 건너뛰려면 s, 더 찾지 않으려면 n, 바뀐 점을 알려면 w를 넣고 Return을 누르세요.";
    UpdateNews
        "It is only installed when it is proven that it was built from the public code. When it does not work here, the version that you have comes back. What is new is on this page. {detail}"
        "공개된 코드로 만든 것이 확인될 때만 설치합니다. 여기서 되지 않으면 지금 버전으로 되돌립니다. 바뀐 점은 이 주소에 있습니다. {detail}";
    UpdateLater
        "Nothing was changed. To be asked again, run `{ohand} update`."
        "바뀐 것은 없습니다. 다시 하려면 `{ohand} update` 명령을 실행하세요.";
    UpdateSkipped
        "ohand does not mention {detail} any more."
        "이 버전은 이제 알리지 않습니다. 건너뛴 버전은 {detail}입니다.";
    UpdateOff
        "ohand does not look for new versions any more. To look yourself, run `{ohand} update`. To begin again, run `{ohand} update on`."
        "이제 새 버전을 찾지 않습니다. 직접 찾아보려면 `{ohand} update` 명령을 실행하세요. 다시 저절로 찾게 하려면 `{ohand} update on` 명령을 실행하세요.";
    UpdateOn
        "ohand looks for a new version once a day."
        "하루에 한 번 새 버전을 찾습니다.";
    UpdateBegins
        "First I check that the version that you have works. When something takes long, I say every {detail} seconds that I am still at it."
        "먼저 지금 버전이 잘 되는지 확인합니다. 오래 걸리면 {detail}초마다 아직 하고 있다고 말하겠습니다.";
    UpdateWaits
        "Something is still running on the iPhone. I wait for it, at most {detail} minutes."
        "아이폰에서 아직 하고 있는 일이 있습니다. 끝날 때까지 최대 {detail}분 기다리겠습니다.";
    UpdateGets
        "Now I get the new version and check who built it. How long that takes depends on your connection."
        "이제 새 버전을 내려받아 누가 만들었는지 확인합니다. 걸리는 시간은 인터넷 속도에 따라 다릅니다.";
    UpdateInstalls
        "Installing {detail}. Until it runs, agents cannot use the iPhone."
        "이제 설치합니다. 새 버전이 켜질 때까지 에이전트는 아이폰을 쓸 수 없습니다. 설치하는 버전은 {detail}입니다.";
    UpdateTries
        "Then it has to reach the iPhone. If it cannot do that within {detail} minutes, the version that you have comes back."
        "설치한 다음 아이폰에 연결해 봅니다. {detail}분 안에 연결되지 않으면 지금 버전으로 되돌립니다.";
    UpdateGoesOn
        "I am still at it."
        "아직 하고 있습니다.";
    UpdateHalfway
        "Wait a moment. Ending now would leave it halfway."
        "잠시 기다리세요. 지금 멈추면 설치가 중간에 끊깁니다.";
    UpdateDone
        "ohand {detail} is installed and works."
        "설치를 마쳤고 잘 됩니다. 이제 버전은 {detail}입니다.";
    UpdateDoneUnseen
        "ohand {detail} is installed. Nobody knows yet whether it reaches the iPhone, because the server does not connect while you have control."
        "설치를 마쳤습니다. 이제 버전은 {detail}입니다. 아이폰을 되찾은 동안에는 서버가 연결하지 않아서, 아이폰에 연결되는지는 아직 모릅니다.";
    UpdateGoesBack
        "The new version does not work here. Putting the old one back."
        "새 버전이 여기서 되지 않습니다. 전 버전으로 되돌리고 있습니다.";
    UpdateControlStays
        "You still have control. Look at the iPhone, and then run `{ohand} give` to return it."
        "아직 에이전트는 아이폰을 쓸 수 없습니다. 아이폰을 확인한 다음, 다시 쓰게 하려면 `{ohand} give` 명령을 실행하세요.";
    UpdateMayMove
        "You have control, but I cannot tell whether everything stopped. Something may still move on the iPhone."
        "아이폰을 되찾았지만 모두 멈췄는지는 알 수 없습니다. 아이폰에서 무언가 아직 움직일 수 있습니다.";
    UpdateNoControl
        "I could not take control, so agents may use the iPhone meanwhile."
        "아이폰을 되찾지 못했습니다. 그동안 에이전트가 아이폰을 쓸 수 있습니다.";
}

/// One line, ready to be said in any language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub line: Line,
    /// Heard before, and now with what was left out.
    is_again: bool,
    /// About the pairing of an agent on another computer, which has its own name.
    is_for_agent: bool,
    detail: Option<Box<Detail>>,
}

/// The same in each language, unless it is made of words.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Detail {
    english: String,
    korean: String,
}

impl From<Line> for Words {
    fn from(line: Line) -> Self {
        Self {
            line,
            is_again: false,
            is_for_agent: false,
            detail: None,
        }
    }
}

impl Words {
    pub(super) fn choice(number: usize, name: Option<&str>, end: &str) -> Self {
        Self::of(Line::OneIphone, |language| match language {
            Language::English => format!(
                "{number}, {}, address ending in {end}",
                name.unwrap_or("unnamed")
            ),
            Language::Korean => format!(
                "{number}, {}, 주소 끝부분은 {end}",
                name.unwrap_or("이름 없음")
            ),
        })
    }

    /// For what is only known as an English text, or for digits.
    pub fn with(line: Line, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self::of(line, |_| detail.clone())
    }

    /// For what is said differently in each language.
    pub fn of(line: Line, detail: impl Fn(Language) -> String) -> Self {
        let detail = Some(Box::new(Detail {
            english: detail(Language::English),
            korean: detail(Language::Korean),
        }));
        Self {
            line,
            is_again: false,
            is_for_agent: false,
            detail,
        }
    }

    /// The reason is only known in English.
    pub fn because(line: Line, why: impl std::fmt::Display) -> Self {
        Self::with(line, super::sentence(&why.to_string()))
    }

    /// The same for someone who asked to hear it again.
    pub fn again(&self) -> Self {
        Self {
            is_again: true,
            ..self.clone()
        }
    }

    /// The same about the pairing of an agent on another computer.
    pub fn for_agent(&self) -> Self {
        Self {
            is_for_agent: true,
            ..self.clone()
        }
    }

    /// `ohand` is how the owner has to call this program.
    pub fn told_in(&self, language: Language, ohand: &str) -> String {
        let mut text = self.line.text(language).to_owned();
        if self.is_for_agent {
            text = text.replace(BUTTON, &format!("Pair with {AGENT_NAME}"));
        }
        for (place, english, korean) in MENUS {
            let name = match language {
                Language::English => (*english).to_owned(),
                // Also in English, for an iPhone that speaks it. It is long to hear.
                Language::Korean if self.is_again => format!("{korean}({english})"),
                Language::Korean => (*korean).to_owned(),
            };
            text = text.replace(place, &name);
        }
        // Last, so that nothing in them is taken for a place.
        let text = text.replace("{ohand}", ohand);
        let detail = self.detail.as_ref().map(|detail| match language {
            Language::English => &*detail.english,
            Language::Korean => &*detail.korean,
        });
        text.replace("{detail}", detail.unwrap_or_default())
    }
}

/// How to call this program in a terminal: by name, or by its path if its name is
/// not known there or means another one.
pub fn this_program() -> String {
    let home = std::env::home_dir().filter(|_| !cfg!(windows));
    std::env::current_exe()
        .ok()
        .and_then(|program| {
            let folders = std::env::var_os("PATH").unwrap_or_default();
            path_of(&program, std::env::split_paths(&folders), home.as_deref())
        })
        .unwrap_or_else(|| "ohand".into())
}

/// `None` when the name is enough.
fn path_of(
    program: &Path,
    folders: impl IntoIterator<Item = PathBuf>,
    home: Option<&Path>,
) -> Option<String> {
    let name = format!("ohand{}", std::env::consts::EXE_SUFFIX);
    let first = folders
        .into_iter()
        .map(|folder| folder.join(&name))
        .find(|file| file.is_file());
    let real = |file: &Path| file.canonicalize().ok();
    if first.is_some_and(|first| real(&first).is_some_and(|first| Some(first) == real(program))) {
        return None;
    }
    let is_plain = |text: &str| {
        let mut all = text.chars();
        all.all(|c| c.is_alphanumeric() || "/\\:._-".contains(c))
    };
    // Shorter to hear.
    let in_home = home.and_then(|home| program.strip_prefix(home).ok()?.to_str());
    if let Some(rest) = in_home.filter(|rest| is_plain(rest)) {
        return Some(format!("~/{rest}"));
    }
    let path = program.to_str()?;
    Some(match is_plain(path) {
        true => path.into(),
        false if cfg!(windows) => format!("& '{}'", path.replace('\'', "''")),
        false => format!("'{}'", path.replace('\'', r"'\''")),
    })
}

impl Language {
    pub fn of_this_computer() -> Self {
        Self::from(|name| std::env::var(name).ok(), of_the_system)
    }

    /// The usual variables in their usual order, and without them the system.
    fn from(variable: impl Fn(&str) -> Option<String>, system: impl FnOnce() -> String) -> Self {
        let set = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|name| variable(name).filter(|value| !value.is_empty()));
        let name = set.unwrap_or_else(system).to_lowercase();
        match name.split(['-', '_', '.', '@']).next() {
            Some("ko") => Self::Korean,
            _ => Self::English,
        }
    }
}

/// Like `ko-KR`, or nothing.
#[cfg(target_os = "macos")]
fn of_the_system() -> String {
    let said = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLanguages"])
        .stdin(std::process::Stdio::null())
        .output();
    let said = said.map(|said| said.stdout).unwrap_or_default();
    // A list in brackets, and the first one is the language of the menus.
    let said = String::from_utf8_lossy(&said).into_owned();
    said.split('"').nth(1).unwrap_or_default().into()
}

#[cfg(windows)]
fn of_the_system() -> String {
    /// The part of the number that names the language and not the country.
    const PRIMARY: u16 = 0x3ff;
    const KOREAN: u16 = 0x12;
    // SAFETY: It takes nothing and only returns a number.
    let language = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    let is_korean = language & PRIMARY == KOREAN;
    if is_korean { "ko" } else { "" }.into()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn of_the_system() -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_korean(c: char) -> bool {
        ('가'..='힣').contains(&c)
    }

    /// The places in it, in any order.
    fn places(text: &str) -> Vec<&str> {
        let mut all: Vec<_> = text
            .split('{')
            .skip(1)
            .map(|rest| rest.split('}').next().unwrap())
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    #[test]
    fn every_line_is_there_in_every_language() {
        for line in Line::ALL {
            let english = line.text(Language::English);
            let korean = line.text(Language::Korean);
            assert!(
                !english.is_empty() && !english.contains(is_korean),
                "{line:?}"
            );
            assert!(korean.contains(is_korean), "{line:?} has no Korean");
            assert_eq!(places(english), places(korean), "{line:?}");
        }
    }

    #[test]
    fn korean_setup_uses_the_pairing_term_on_the_iphone() {
        for (line, term) in [
            (Line::Choose, "\"페어링\""),
            (Line::PairedBefore, "페어링된 기기"),
            (Line::PairingFailed, "페어링이"),
            (Line::NotSaved, "페어링을"),
            (Line::NotSaved, "페어링은"),
        ] {
            let korean = line.text(Language::Korean);
            assert!(korean.contains(term), "{line:?}: {korean}");
        }
    }

    /// Otherwise nobody could tell which pairing is the one to remove.
    #[test]
    fn the_pairing_of_an_agent_has_its_own_name() {
        for language in [Language::English, Language::Korean] {
            let words = Words::from(Line::Choose);
            let own = words.told_in(language, "ohand");
            let of_agent = words.for_agent().told_in(language, "ohand");
            let button = format!("\"Pair with {AGENT_NAME}\"");
            assert!(own.contains("\"Pair with orchardhand\""), "{own}");
            assert!(of_agent.contains(&button), "{of_agent}");
            for line in [Line::HowToStop, Line::AgentLostIt, Line::MaybePaired] {
                assert!(line.text(language).contains(AGENT_NAME), "{line:?}");
            }
        }
    }

    #[test]
    fn every_line_is_for_the_ear() {
        for language in [Language::English, Language::Korean] {
            for line in Line::ALL {
                let said = Words::with(*line, "Why.").again();
                let said = said.told_in(language, "ohand");
                assert!(said.ends_with(['.', '?']), "{said}");
                for odd in ["{", "}", "|", ">", "\n", "  ", "(", "—", ";"] {
                    // Only the English name of a menu is in brackets.
                    let is_menu = odd == "(" && language == Language::Korean;
                    assert!(is_menu || !said.contains(odd), "{said}");
                }
            }
        }
    }

    /// A part of a sentence sounds as if something is missing.
    #[test]
    fn korean_lines_are_whole_sentences() {
        for line in Line::ALL {
            let said = Words::with(*line, "1, 2").told_in(Language::Korean, "ohand");
            let is_whole = said
                .trim_end_matches("1, 2")
                .trim_end()
                .split(['.', '?'])
                .filter(|part| part.contains(is_korean))
                .all(|part| {
                    let ends = ["다", "요", "까", "세요", "습니다", "나요"];
                    let part = part.trim();
                    // The dots of names and addresses are no ends.
                    ends.iter().any(|end| part.ends_with(end)) || part.ends_with("tailscale")
                });
            assert!(is_whole, "{line:?}: {said}");
        }
    }

    #[test]
    fn the_english_names_of_menus_come_only_when_it_is_said_again() {
        let words = Words::from(Line::OpenMenu);
        let first = words.told_in(Language::Korean, "ohand");
        assert!(!first.contains("Settings"), "{first}");
        let again = words.again().told_in(Language::Korean, "ohand");
        assert!(again.contains("설정(Settings)"), "{again}");
    }

    /// Whoever only listens would wait for the end of the reason before the next step.
    #[test]
    fn a_reason_comes_last() {
        for line in Line::ALL {
            let korean = line.text(Language::Korean);
            if korean.contains("이유는 영어로") {
                assert!(korean.ends_with("{detail}"), "{line:?}");
                assert!(
                    line.text(Language::English).ends_with("{detail}"),
                    "{line:?}"
                );
            }
        }
    }

    #[test]
    fn a_detail_stays_as_it_is() {
        let words = Words::with(Line::Failed, "Read {settings}.");
        assert!(
            words
                .told_in(Language::English, "ohand")
                .ends_with("Read {settings}.")
        );
    }

    #[test]
    fn the_path_is_only_in_commands_that_have_to_be_run() {
        let told = |line: Line| Words::from(line).told_in(Language::English, "~/bin/ohand");
        assert_eq!(
            told(Line::Stopped),
            "Stopped. Run `~/bin/ohand setup` to go on from here."
        );
        for line in Line::ALL {
            for language in [Language::English, Language::Korean] {
                let text = line.text(language);
                // This one is only named, for later.
                let others = text.replace("`ohand use`", "");
                assert!(!others.contains("`ohand "), "{text}");
                for (at, _) in text.match_indices("{ohand}") {
                    assert!(text[..at].ends_with('`'), "{text}");
                    assert!(text.contains("un `") || text.contains("실행하"), "{text}");
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn calls_the_program_by_its_name_only_where_that_works() {
        let home = crate::serve::state::temporary();
        let home = home.dir().canonicalize().unwrap();
        let file = |folder: &str| {
            let folder = home.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let file = folder.join("ohand");
            std::fs::write(&file, folder.to_str().unwrap()).unwrap();
            file
        };
        let (mine, odd, other) = (file("bin"), file("it's odd"), file("other"));
        let links = home.join("links");
        std::fs::create_dir_all(&links).unwrap();
        std::os::unix::fs::symlink(&mine, links.join("ohand")).unwrap();
        let folder = |file: &Path| file.parent().unwrap().to_owned();
        let told = |program: &Path, folders: &[PathBuf]| {
            path_of(program, folders.iter().cloned(), Some(&home))
        };
        assert_eq!(told(&mine, &[home.join("none"), folder(&mine)]), None);
        assert_eq!(told(&mine, &[links]), None);
        assert_eq!(told(&mine, &[]).unwrap(), "~/bin/ohand");
        // Another one comes first.
        let both = [folder(&other), folder(&mine)];
        assert_eq!(told(&mine, &both).unwrap(), "~/bin/ohand");
        let quoted = format!("'{}'", odd.to_str().unwrap().replace('\'', r"'\''"));
        assert_eq!(told(&odd, &[]).unwrap(), quoted);
        assert_eq!(
            path_of(&mine, [], None).as_deref(),
            mine.to_str().filter(|path| !path.contains(' '))
        );
    }

    #[test]
    fn follows_the_language_of_the_computer() {
        for (variables, system, korean) in [
            (&[("LANG", "ko_KR.UTF-8")][..], "en-US", true),
            (&[("LANG", "en_US.UTF-8")], "ko-KR", false),
            (&[("LC_ALL", "ko"), ("LANG", "en_US")], "", true),
            (&[("LC_ALL", ""), ("LC_MESSAGES", "ko_KR")], "", true),
            (&[("LANG", "C.UTF-8")], "ko-KR", false),
            (&[], "ko-KR", true),
            (&[], "kok-IN", false),
            (&[], "", false),
        ] {
            let variable = |name: &str| {
                let found = variables.iter().find(|(known, _)| *known == name);
                found.map(|(_, value)| value.to_string())
            };
            let language = Language::from(variable, || system.into());
            assert_eq!(
                language == Language::Korean,
                korean,
                "{variables:?} {system}"
            );
        }
    }
}
