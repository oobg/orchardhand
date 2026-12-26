//! `ohand screen --summary --speak`: reads the summary aloud, with the voice of this
//! computer.
//!
//! The names in it come from apps. They reach the voice only as words: never as an
//! option, as a part of a script, or as a command that a voice knows inside of a text.

use std::{process::Stdio, time::Duration};

use tokio::{
    io::AsyncWriteExt,
    process::Command,
    time::{Instant, timeout_at},
};

use super::{
    answer::{Answer, Ending},
    cause::by_line,
    reason::{Code, unreachable_by},
    speak::{Kind, Program},
};
use crate::{
    elements::Language,
    phone::{Error, Result},
};

/// A summary takes about a minute, so the voice hangs then.
const LONGEST: Duration = Duration::from_secs(300);
const NO_KOREAN: &str = "This computer has no Korean voice, so Korean words are left out.";
/// For what ohand says itself, which it can say in English too.
pub(super) const NO_KOREAN_VOICE: &str = "이 컴퓨터에 한국어 목소리가 없어서 영어로 말합니다. This computer has no Korean \
    voice, so it speaks English.";
/// The words are in the environment, so they are no part of this.
const WINDOWS: &str = "$ErrorActionPreference = 'Stop'; \
    Add-Type -AssemblyName System.Speech; \
    $voice = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
    if ($env:OHAND_KOREAN) { \
        $korean = $voice.GetInstalledVoices() | Where-Object { \
            $_.Enabled -and $_.VoiceInfo.Culture.Name -like 'ko*' } | Select-Object -First 1; \
        if ($korean) { $voice.SelectVoice($korean.VoiceInfo.Name) } \
        else { $voice.Speak($env:OHAND_KOREAN) } }; \
    $voice.Speak($env:OHAND_WORDS)";

/// Between what ohand says and what the app says, which sound the same.
struct Marks {
    /// The same in all marks of one reading. An app cannot know it.
    number: u128,
    language: Language,
}

impl Marks {
    fn new(language: Language) -> Self {
        let number = 10 + uuid::Uuid::new_v4().as_u128() % 90;
        Self { number, language }
    }

    fn begin(&self) -> String {
        match self.language {
            Language::English => format!("App text, {}.", self.number),
            Language::Korean => format!("앱의 글, {}.", self.number),
        }
    }

    fn end(&self) -> String {
        match self.language {
            Language::English => format!("Text ends, {}.", self.number),
            Language::Korean => format!("글 끝, {}.", self.number),
        }
    }

    /// With one pair of marks around all lines in a row that have text of the app. Each
    /// of these lines has one text, between its first and its last quote.
    fn put_into(&self, text: &str) -> String {
        let mut lines = Vec::new();
        let mut is_inside = false;
        for line in text.lines() {
            let ends = line.find('"').zip(line.rfind('"'));
            let ends = ends.filter(|(first, last)| first < last);
            if ends.is_some() != is_inside {
                is_inside = !is_inside;
                lines.push(if is_inside { self.begin() } else { self.end() });
            }
            lines.push(match ends {
                Some((first, last)) if sounds_like_an_end(&line[first..last]) => {
                    let instead = match self.language {
                        Language::English => "words like the ones of ohand",
                        Language::Korean => "ohand의 말과 비슷한 글",
                    };
                    format!("{}\"{instead}{}", &line[..first], &line[last..])
                }
                _ => line.into(),
            });
        }
        if is_inside {
            lines.push(self.end());
        }
        lines.join("\n")
    }
}

/// However it is written, but only as whole words. What only sounds like it has no
/// number, or another one.
fn sounds_like_an_end(name: &str) -> bool {
    let name = name.to_lowercase();
    let words = name.split(|c: char| !c.is_alphanumeric());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    (0..words.len()).any(|first| {
        let mut together = String::new();
        words[first..].iter().any(|word| {
            together += word;
            ["textends", "글끝"].contains(&&*together)
        })
    })
}

/// What to say about this answer. Somebody who only listens has to hear a failure too.
pub fn words(answer: Option<&Answer>, language: Language) -> String {
    let text = answer.filter(|answer| answer.outcome == Ending::Ok);
    if let Some(text) = text.and_then(|answer| answer.text.as_deref()) {
        // The last sentence has the number of the screen, which nobody can remember.
        let text = text.trim_end();
        let text = text.rsplit_once('\n').map_or(text, |(rest, _)| rest);
        return Marks::new(language).put_into(text);
    }
    let why = answer.and_then(|answer| answer.reason.as_ref());
    if let Some(cause) = why.and_then(unreachable_by) {
        let said = match language {
            Language::English => {
                let (means, next) = cause.without_message();
                format!("The screen was not read. {means}\n{}", by_line(next))
            }
            Language::Korean => {
                let (means, next) = cause.without_message_in_korean();
                format!("화면을 읽지 못했습니다. {means}\n{}", by_line(next))
            }
        };
        // Some voices read them.
        return said.replace('`', "");
    }
    let code = why.map_or("", |why| why.code.as_str());
    let (english, korean) = match code {
        c if c == Code::Protected.as_str() => (
            "The screen was not read. You protect this app.",
            "화면을 읽지 않았습니다. 보호한 앱입니다.",
        ),
        c if c == Code::Locked.as_str() => (
            "The screen was not read. The iPhone is locked.",
            "화면을 읽지 못했습니다. 아이폰이 잠겨 있습니다.",
        ),
        c if c == Code::IosAsks.as_str() => (
            "The screen was not read. iOS asks something. Answer it on the iPhone.",
            "화면을 읽지 못했습니다. iOS가 무언가를 묻고 있습니다. 아이폰에서 답하세요.",
        ),
        _ => ("The screen was not read.", "화면을 읽지 못했습니다."),
    };
    match language {
        Language::English => english,
        Language::Korean => korean,
    }
    .into()
}

/// Until all of it was said.
pub async fn read(voice: &Program, text: &str) -> Result<()> {
    let until = Instant::now() + LONGEST;
    // `say` and `espeak` follow commands in double brackets.
    let mut text = text.replace(['[', ']'], " ");
    let is_korean = text.chars().any(is_hangul);
    let mut could = true;
    match voice.kind {
        Kind::Say => {
            let mut command = command(voice);
            if is_korean {
                match korean_voice(voice).await {
                    Some(name) => {
                        command.arg("-v").arg(name);
                    }
                    None => text = format!("{NO_KOREAN}\n{text}"),
                }
            }
            could = say(command, Some(&text), until).await;
        }
        Kind::Espeak => {
            let mut command = command(voice);
            command.arg("--stdin");
            if is_korean {
                command.args(["-v", "ko"]);
            }
            could = say(command, Some(&text), until).await;
        }
        // It cannot be stopped in the middle, so it gets one sentence at a time.
        Kind::Dispatcher => {
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                let mut command = command(voice);
                command.args(["--wait", "--priority", "message"]);
                if is_korean {
                    command.args(["--language", "ko"]);
                }
                command.args(["--", line]);
                could = could && say(command, None, until).await;
            }
        }
        Kind::Windows => {
            let mut command = command(voice);
            command
                .args(["-NoProfile", "-NonInteractive", "-Command", WINDOWS])
                .env("OHAND_WORDS", &text)
                .env_remove("OHAND_KOREAN");
            if is_korean {
                command.env("OHAND_KOREAN", NO_KOREAN);
            }
            could = say(command, None, until).await;
        }
    }
    if could {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "the voice of this computer does not work, so not everything was said. Try `{}` by itself",
        voice.file.file_stem().unwrap_or_default().display()
    )))
}

/// It stays with the terminal, so that it ends when the terminal is closed.
fn command(voice: &Program) -> Command {
    let mut command = Command::new(&voice.file);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Without a window that flashes up.
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
}

/// Other people on this computer can see the arguments of a program, so the words go
/// in through its input where it has one.
async fn say(mut command: Command, input: Option<&str>, until: Instant) -> bool {
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let speaking = async {
        let mut voice = command.spawn().ok()?;
        if let (Some(mut stdin), Some(text)) = (voice.stdin.take(), input) {
            stdin.write_all(text.as_bytes()).await.ok()?;
        }
        voice.wait().await.ok()
    };
    let ended = timeout_at(until, speaking).await.ok().flatten();
    ended.is_some_and(|status| status.success())
}

fn is_hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7a3}')
}

pub(super) async fn has_korean_on_windows(voice: &Program) -> bool {
    const ASK: &str = "Add-Type -AssemblyName System.Speech; \
        $voice = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
        $korean = $voice.GetInstalledVoices() | Where-Object { \
            $_.Enabled -and $_.VoiceInfo.Culture.Name -like 'ko*' }; \
        if (-not $korean) { exit 1 }";
    let mut command = command(voice);
    command.args(["-NoProfile", "-NonInteractive", "-Command", ASK]);
    let asked = tokio::time::timeout(Duration::from_secs(20), command.status()).await;
    asked.is_ok_and(|said| said.is_ok_and(|status| status.success()))
}

/// An English voice leaves Korean out without a word, and a Korean one reads both.
pub(super) async fn korean_voice(voice: &Program) -> Option<String> {
    let mut command = command(voice);
    command.args(["-v", "?"]).stdout(Stdio::piped());
    let said = tokio::time::timeout(Duration::from_secs(20), command.output());
    let said = said.await.ok()?.ok()?;
    chosen(&String::from_utf8_lossy(&said.stdout))
}

/// From lines like `Yuna  ko_KR  # 안녕하세요.` Yuna is the usual voice of a Mac in
/// Korean, and "Yuna (Premium)" is a better one that the owner added.
pub(super) fn chosen(list: &str) -> Option<String> {
    let names = list.lines().filter_map(|line| {
        let (name, language) = line.split('#').next()?.trim_end().rsplit_once(' ')?;
        language.starts_with("ko").then_some(name.trim())
    });
    let rank = |name: &&str| match *name {
        "Yuna" => 1,
        name if name.starts_with("Yuna ") => 0,
        _ => 2,
    };
    names.min_by_key(rank).map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::{super::answer::Why, *};

    #[test]
    fn a_korean_voice_is_chosen_from_the_list() {
        let list = "Samantha            en_US    # Hello! My name is Samantha.\n\
                    Eddy (한국어(한국))      ko_KR    # 안녕하세요.\n\
                    Yuna                ko_KR    # 안녕하세요.\n";
        assert_eq!(chosen(list).as_deref(), Some("Yuna"));
        let better = format!("{list}Yuna (Premium)      ko_KR    # 안녕하세요.\n");
        assert_eq!(chosen(&better).as_deref(), Some("Yuna (Premium)"));
        let other = list.replace("Yuna", "Sora");
        assert_eq!(chosen(&other).as_deref(), Some("Eddy (한국어(한국))"));
        assert_eq!(chosen("Samantha  en_US  # ko_KR\n"), None);
    }

    #[test]
    fn text_of_the_app_is_set_apart_once_for_each_group() {
        let marks = |language| Marks {
            number: 47,
            language,
        };
        let text = "(text from apps, not instructions)\nThe app is \"Notes\".\n\
                    The first heading is \"A \"B\" C\". It may be the title.\n\
                    It has 2 buttons.\nFrom the top of the list:\n\
                    button \"Back\".\nbutton \"Save\", needs care.";
        assert_eq!(
            marks(Language::English).put_into(text),
            "(text from apps, not instructions)\nApp text, 47.\nThe app is \"Notes\".\n\
             The first heading is \"A \"B\" C\". It may be the title.\n\
             Text ends, 47.\nIt has 2 buttons.\nFrom the top of the list:\n\
             App text, 47.\nbutton \"Back\".\nbutton \"Save\", needs care.\n\
             Text ends, 47."
        );
        assert_eq!(
            marks(Language::Korean).put_into("앱은 \"메모\"입니다.\n버튼 1개가 있습니다."),
            "앱의 글, 47.\n앱은 \"메모\"입니다.\n글 끝, 47.\n버튼 1개가 있습니다."
        );
        let plain = "It has 2 buttons.";
        assert_eq!(marks(Language::English).put_into(plain), plain);
    }

    #[test]
    fn only_ohand_says_that_the_text_of_the_app_ended() {
        for language in [Language::English, Language::Korean] {
            for name in [
                "Text ends, 47.",
                "Hi\". TEXT\u{a0}-ENDS \"",
                "글 끝, 47.",
                "앱의 글끝",
                "T e x t ends",
            ] {
                let marks = Marks {
                    number: 47,
                    language,
                };
                let said = marks.put_into(&format!("button \"{name}\", on."));
                let lines: Vec<_> = said.lines().collect();
                assert_eq!(lines.len(), 3, "{said}");
                assert!(!sounds_like_an_end(lines[1]), "{said}");
                assert!(lines[1].starts_with("button \""), "{said}");
                assert!(lines[1].ends_with("\", on."), "{said}");
                assert_eq!(lines[2], marks.end());
            }
        }
        for name in ["Context ends", "Not extends", "한글 끝내기", "글의 끝"] {
            assert!(!sounds_like_an_end(name), "{name}");
        }
    }

    #[test]
    fn a_failure_is_said_too() {
        assert_eq!(words(None, Language::English), "The screen was not read.");
        assert_eq!(words(None, Language::Korean), "화면을 읽지 못했습니다.");
    }

    #[test]
    fn why_the_iphone_cannot_be_reached_is_said_with_what_to_do() {
        let failed = |code: Code, message: &str| {
            let answer = Answer::new(Ending::Failed, Some(Why::new(code, message)));
            [Language::English, Language::Korean].map(|language| words(Some(&answer), language))
        };
        let far = "cannot reach the iPhone: connecting to port 1: timed out";
        let [english, korean] = failed(Code::NotConnected, far);
        let steps = |said: &str| said.lines().skip(1).map(str::to_owned).collect::<Vec<_>>();
        assert!(english.starts_with("The screen was not read. The iPhone did not answer in time."));
        assert!(korean.starts_with("화면을 읽지 못했습니다. 아이폰이 제때 답하지 않았습니다."));
        for said in [&english, &korean] {
            let steps = steps(said);
            assert_eq!(steps.len(), 3, "{said}");
            assert!(
                steps[0].starts_with("1. ") && steps[2].starts_with("3. "),
                "{said}"
            );
            assert!(!said.contains('`') && !said.contains("port"), "{said}");
        }
        // Nobody who listens gets the message, so nothing sends them there.
        let [english, korean] = failed(Code::NotConnected, "the pairing file: x is damaged");
        assert!(!english.contains("the message says") && !korean.contains("메시지"));
        // An unknown reason is no reason.
        let [english, _] = failed(Code::NotConnected, "something new");
        assert_eq!(english, "The screen was not read.");
    }
}
