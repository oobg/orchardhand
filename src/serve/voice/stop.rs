//! Which sentences stop everything.
//!
//! To stop by mistake costs little, and to go on by mistake can cost a lot. So words that
//! only make "stop" polite or urgent change nothing. A sentence that also says something
//! else could mean this or be a request. Nobody guesses, and the owner says it again.

use unicode_normalization::UnicodeNormalization;

const STOPS: [&str; 10] = [
    "stop", "stopit", "stopthat", "멈춰", "멈추", "그만", "중지", "정지", "스톱", "스탑",
];
/// These also stop everything, but orders and the like are cancelled too.
const CANCELS: [&str; 2] = ["cancel", "취소"];
/// What is cancelled can be what goes on now.
const POINTS_AT_IT: [&str; 22] = [
    "이거",
    "이것",
    "이걸",
    "그거",
    "그것",
    "그걸",
    "저거",
    "저것",
    "저걸",
    "하는거",
    "하는것",
    "하는걸",
    "하는일",
    "하던거",
    "하던것",
    "하던걸",
    "하던일",
    "시킨",
    "말한",
    "부탁",
    "요청",
    "작업",
];
/// The same, as whole words.
const IT: [&str; 11] = [
    "it", "that", "this", "these", "those", "them", "request", "requests", "task", "tasks", "job",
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
    /// It begins or ends with "stop", and there is more. With "cancel" only when that
    /// can be what goes on now.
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
    if is_only(&all, &STOPS) || is_only(&all, &CANCELS) {
        return Some(Stop::Yes);
    }
    let points_at_it = POINTS_AT_IT.iter().any(|part| all.contains(part))
        || words.iter().any(|word| IT.contains(&word.as_str()));
    let is_unclear =
        begins_or_ends(&words, &STOPS) || (points_at_it && begins_or_ends(&words, &CANCELS));
    (words.len() <= SHORT && is_unclear).then_some(Stop::Unclear)
}

fn begins_or_ends(words: &[String], with: &[&str]) -> bool {
    if (1..=words.len()).any(|count| is_only(&words[..count].concat(), with)) {
        return true;
    }
    // Dictation leaves out spaces between Korean words, but "nonstop" is a word.
    let mut starts = Vec::new();
    let mut at = 0;
    for word in words {
        starts.push(at);
        at += word.len();
    }
    let all = words.concat();
    all.char_indices().any(|(at, c)| {
        let can_begin = starts.contains(&at) || ('가'..='힣').contains(&c);
        can_begin && is_only(&all[at..], with)
    })
}

/// Whether this is made of nothing but the words above, with one of `needed`.
fn is_only(text: &str, needed: &[&str]) -> bool {
    // What can end before each byte: without a needed one, and with it.
    let mut ends = vec![[false; 2]; text.len() + 1];
    ends[0][0] = true;
    for at in 0..text.len() {
        let [without, with] = ends[at];
        if !without && !with {
            continue;
        }
        for word in STOPS.iter().chain(&CANCELS).chain(&AROUND) {
            if text[at..].starts_with(*word) {
                let is_needed = needed.contains(word);
                let end = &mut ends[at + word.len()];
                end[0] |= without && !is_needed;
                end[1] |= with || is_needed;
            }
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
            "음악 취소하고 멈춰",
            "지금 하는 거 취소해",
            "그거 취소해 줘",
            "이거 취소",
            "아까 부탁한 거 취소",
            "작업 취소해 줘",
            "지금 하는 거 다 멈춰 줘",
            "멈춰 그거 말고",
            "stop the music",
            "please stop the timer",
            "cancel that",
            "cancel it please",
            "cancel my request",
            "please cancel this task",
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
            "주문 취소",
            "주문 취소해 줘",
            "내일 예약 취소해 줘",
            "cancel my order",
            "please cancel the reservation for tomorrow",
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
