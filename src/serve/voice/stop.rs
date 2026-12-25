//! Which sentences stop everything.
//!
//! To stop by mistake costs little, and to go on by mistake can cost a lot. So words that
//! only make "stop" polite or urgent change nothing. A sentence that also says something
//! else could mean this or be a request. Nobody guesses, and the owner says it again.

use unicode_normalization::UnicodeNormalization;

const STOPS: [&str; 12] = [
    "stop", "stopit", "stopthat", "cancel", "멈춰", "멈추", "그만", "중지", "정지", "스톱", "스탑",
    "취소",
];
/// They can stand before and after it, in any order.
const AROUND: [&str; 45] = [
    "please",
    "now",
    "right",
    "just",
    "ok",
    "okay",
    "no",
    "everything",
    "all",
    "immediately",
    "하십시오",
    "하세요",
    "하라고",
    "하자",
    "해",
    "십시오",
    "세요",
    "라고",
    "줘",
    "주세요",
    "주십시오",
    "요",
    "라",
    "봐",
    "보세요",
    "좀",
    "제발",
    "이제",
    "지금",
    "당장",
    "즉시",
    "빨리",
    "어서",
    "얼른",
    "바로",
    "모두",
    "모든것",
    "전부",
    "다",
    "됐어",
    "아니",
    "아니야",
    "야",
    "자",
    "잠깐",
];
/// Longer ones are not said in a hurry.
const SHORT: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stop {
    Yes,
    /// It begins or ends with "stop", and there is more.
    Unclear,
}

pub fn means(text: &str) -> Option<Stop> {
    let text: String = text.nfkc().flat_map(char::to_lowercase).collect();
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| word.chars().filter(|c| c.is_alphanumeric()).collect())
        .filter(|word: &String| !word.is_empty())
        .collect();
    let all = words.concat();
    if is_only_stop(&all) {
        return Some(Stop::Yes);
    }
    let begins = (1..=words.len()).any(|count| is_only_stop(&words[..count].concat()));
    // Dictation leaves out spaces between Korean words, but "nonstop" is a word.
    let mut starts = Vec::new();
    let mut at = 0;
    for word in &words {
        starts.push(at);
        at += word.len();
    }
    let ends = all.char_indices().any(|(at, c)| {
        let can_begin = starts.contains(&at) || ('가'..='힣').contains(&c);
        can_begin && is_only_stop(&all[at..])
    });
    (words.len() <= SHORT && (begins || ends)).then_some(Stop::Unclear)
}

/// Whether this is made of nothing but [`STOPS`] and [`AROUND`], with one of the first.
fn is_only_stop(text: &str) -> bool {
    // What can end before each byte: without a stop, and with one.
    let mut ends = vec![[false; 2]; text.len() + 1];
    ends[0][0] = true;
    for at in 0..text.len() {
        let [without, with] = ends[at];
        if !without && !with {
            continue;
        }
        for word in STOPS.iter().filter(|word| text[at..].starts_with(**word)) {
            ends[at + word.len()][1] = true;
        }
        for word in AROUND.iter().filter(|word| text[at..].starts_with(**word)) {
            let end = &mut ends[at + word.len()];
            end[0] |= without;
            end[1] |= with;
        }
    }
    ends[text.len()][1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polite_or_urgent_words_change_nothing() {
        for said in [
            "Stop.",
            "Stop, please.",
            "stop it please",
            "stop now please",
            "Stop! Stop!",
            "No, stop everything right now",
            "please cancel",
            "멈춰",
            "멈춰 줘",
            "멈춰 봐",
            "멈춰 주세요",
            "멈추세요",
            "멈춰라!",
            "이제 그만해 줘",
            "그만 좀 해",
            "지금 당장 다 멈춰",
            "멈춰, 멈춰!",
            "정지해",
            "중지해 주세요.",
            "스탑",
            "취소",
            "취소해 줘",
        ] {
            assert_eq!(means(said), Some(Stop::Yes), "{said}");
        }
    }

    #[test]
    fn stop_with_something_else_is_asked_about() {
        for said in [
            "음악 멈춰 줘",
            "음악멈춰",
            "타이머 멈춰",
            "알람 그만해 줘",
            "주문 취소",
            "지금 하는 거 다 멈춰 줘",
            "멈춰 그거 말고",
            "stop the music",
            "please stop the timer",
            "cancel my order",
            "don't stop",
        ] {
            assert_eq!(means(said), Some(Stop::Unclear), "{said}");
        }
    }

    #[test]
    fn other_requests_are_left_alone() {
        for said in [
            "",
            "please",
            "지금 다 해 줘",
            "다시 해 줘",
            "정지영에게 전화해 줘",
            "그만두는 방법 찾아 줘",
            "start the stopwatch",
            "play it nonstop",
            "find out when the last train leaves the next stop",
        ] {
            assert_eq!(means(said), None, "{said}");
        }
    }
}
