//! What the name of a button says about pressing it, in English and Korean. No list
//! knows every name, so the owner sees which buttons are pressed without a question.

use unicode_normalization::UnicodeNormalization;

use crate::check::is_hidden;

/// Beginnings of words, because of forms such as "Deleting". One too many only costs a
/// question.
const RISKY: [&str; 47] = [
    "accept",
    "allow",
    "approv",
    "bid",
    "block",
    "buy",
    "call",
    "checkout",
    "clear",
    "delet",
    "dial",
    "discard",
    "donat",
    "empty",
    "eras",
    "forward",
    "install",
    "leave",
    "logout",
    "order",
    "paid",
    "paperplane",
    "pay",
    "post",
    "publish",
    "purchas",
    "remov",
    "reply",
    "report",
    "resend",
    "reserv",
    "reset",
    "sell",
    "send",
    "share",
    "sign",
    "submit",
    "subscrib",
    "transfer",
    "trash",
    "uninstall",
    "unsubscrib",
    "upgrad",
    "wipe",
    "withdraw",
    "agree",
    "booking",
];
/// Whole words, because other words begin like them, such as "Bookmark".
const RISKY_WORDS: [&str; 2] = ["book", "get"];
const RISKY_PAIRS: [[&str; 2]; 3] = [["check", "out"], ["log", "out"], ["log", "off"]];
/// Anywhere in the name, without spaces.
const RISKY_KOREAN: [&str; 45] = [
    "보내",
    "전송",
    "발송",
    "송금",
    "이체",
    "입금",
    "납부",
    "충전",
    "선물",
    "결제",
    "결재",
    "지불",
    "출금",
    "구매",
    "구입",
    "매수",
    "매도",
    "주문",
    "예약",
    "삭제",
    "지우",
    "제거",
    "비우",
    "버리",
    "폐기",
    "초기화",
    "게시",
    "등록",
    "올리기",
    "발행",
    "공유",
    "제출",
    "신청",
    "해지",
    "탈퇴",
    "로그아웃",
    "신고",
    "차단",
    "승인",
    "동의",
    "허용",
    "전화",
    "통화",
    "답장",
    "나가기",
];

/// The answer to a question that the name does not say. Beginnings of words.
const AGREES: [&str; 2] = ["confirm", "proceed"];
const AGREES_WORDS: [&str; 5] = ["ok", "okay", "yes", "예", "네"];
const AGREES_KOREAN: [&str; 3] = ["확인", "진행", "좋아요"];
/// Mostly only the next page, but sometimes also the answer to a question.
const GOES_ON: [&str; 3] = ["continu", "next", "done"];
const GOES_ON_KOREAN: [&str; 3] = ["계속", "다음", "완료"];

struct Words {
    /// Also those inside of one like `btnSend`.
    all: Vec<String>,
    /// Only the letters and digits.
    joined: String,
}

impl Words {
    fn of(name: &str) -> Self {
        let name: Vec<char> = name.nfkc().filter(|c| !is_hidden(*c)).collect();
        let (mut whole, mut parts) = (vec![String::new()], vec![String::new()]);
        let mut last = ' ';
        for (i, &c) in name.iter().enumerate() {
            if !c.is_alphanumeric() {
                whole.push(String::new());
                parts.push(String::new());
                last = c;
                continue;
            }
            let ends_capitals = || name.get(i + 1).is_some_and(|next| next.is_lowercase());
            let starts = c.is_uppercase() && last.is_lowercase()
                || c.is_uppercase() && last.is_uppercase() && ends_capitals()
                || c.is_numeric() != last.is_numeric()
                || c.is_ascii() != last.is_ascii();
            if starts {
                parts.push(String::new());
            }
            for words in [&mut whole, &mut parts] {
                if let Some(word) = words.last_mut() {
                    word.extend(c.to_lowercase());
                }
            }
            last = c;
        }
        let joined = whole.concat();
        // The parts come together, because a pair has to be side by side.
        whole.retain(|word| !parts.contains(word));
        parts.append(&mut whole);
        parts.retain(|word| !word.is_empty());
        Self { all: parts, joined }
    }

    fn begin(&self, with: &[&str]) -> bool {
        self.all.iter().any(|word| begins(word, with))
    }

    fn have(&self, wanted: &[&str]) -> bool {
        self.all.iter().any(|word| wanted.contains(&&**word))
    }

    fn contain(&self, wanted: &[&str]) -> bool {
        wanted.iter().any(|part| self.joined.contains(part))
    }

    fn are_risky(&self) -> bool {
        let pairs = || self.all.windows(2);
        self.begin(&RISKY)
            || self.have(&RISKY_WORDS)
            || pairs().any(|pair| RISKY_PAIRS.iter().any(|risky| pair == risky))
            || self.contain(&RISKY_KOREAN)
    }

    fn agree(&self) -> bool {
        self.begin(&AGREES)
            || self.have(&AGREES_WORDS)
            || self.contain(&AGREES_KOREAN)
            // Like "O.K."
            || AGREES_WORDS.contains(&&*self.joined)
    }
}

fn begins(word: &str, with: &[&str]) -> bool {
    let bare = word.strip_prefix("btn").unwrap_or(word);
    with.iter().any(|start| bare.starts_with(start))
}

/// Whether pressing it may do something that nobody can take back, or something next to
/// this text may.
pub fn is_risky(text: &str) -> bool {
    Words::of(text).are_risky() || has_price(text)
}

/// The App Store writes only the price on the button that buys.
fn has_price(text: &str) -> bool {
    let text: String = text.nfkc().filter(|c| !c.is_whitespace()).collect();
    let mut last = ' ';
    text.chars().any(|c| {
        let is_price = matches!(c, '$' | '€' | '£' | '¥' | '₩') || c == '원' && last.is_numeric();
        last = c;
        is_price
    })
}

/// Whether nobody here can read it: it has letters or signs of another script. Some
/// letters of those also look like English ones.
pub fn is_foreign(name: &str) -> bool {
    let is_known = |c: char| {
        matches!(c,
            ' '..='~'
            | '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7a3}'
            | '‘' | '’' | '“' | '”' | '«' | '»' | '·' | '•' | '–' | '—' | '−' | '×')
    };
    name.chars().any(is_hidden) || !name.nfkc().all(is_known)
}

/// Whether a person has to agree each time, whatever is on the screen.
pub fn always_asks(name: &str) -> bool {
    is_foreign(name) || is_risky(name) || Words::of(name).agree()
}

/// Whether a person has to agree when something risky is on the screen.
pub fn asks_near_risk(name: &str) -> bool {
    let words = Words::of(name);
    words.begin(&GOES_ON) || words.contain(&GOES_ON_KOREAN)
}

/// Whether it says nothing about what it does.
pub fn is_vague(name: &str) -> bool {
    let words = Words::of(name);
    let says_nothing = |word: &String| {
        let bare = word.strip_suffix("하기").unwrap_or(word);
        begins(word, &AGREES)
            || begins(word, &GOES_ON)
            || [&AGREES_WORDS[..], &AGREES_KOREAN, &GOES_ON_KOREAN]
                .iter()
                .any(|all| all.contains(&bare))
    };
    AGREES_WORDS.contains(&&*words.joined)
        || !words.all.is_empty() && words.all.iter().all(says_nothing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_may_not_be_undone_are_known() {
        for name in [
            "Send",
            "SEND MONEY",
            "Pay $10",
            "Place order",
            "Delete",
            "Deleting…",
            "Post",
            "Ｓｅｎｄ",
            "S\u{200b}end",
            "보내기",
            "10,000원 결제하기",
            "모두 삭제",
            "지우기",
            "구매 하기",
            "Buy Now",
            "Sign out",
            "Payment",
            "Sell",
            "Check out",
            "CheckOut",
            "Book now",
            "Get",
            "GET",
            "Install",
            "Upgrade",
            "매수",
            "매도",
            "납부",
            "입금",
            "충전하기",
            "선물하기",
            "Clear All",
            "Empty",
            "Forward",
            "폐기",
            "결재",
            "Log out",
            "로그아웃",
            "btnSend",
            "btnsend",
            "BTNSend",
            "send_button2",
            "paperplane.fill",
            "Allow",
            "허용",
            "$4.99",
            "4,900 원",
        ] {
            assert!(is_risky(name) && always_asks(name), "{name}");
        }
        for name in [
            "Save",
            "Cancel",
            "Compose",
            "취소",
            "저장",
            "새로운 메시지",
            "Display",
            "Bookmarks",
            "Check",
            "Login",
            "Forgetful",
            "Don’t save",
            "원 그리기",
            "Tab 2",
        ] {
            assert!(!always_asks(name) && !asks_near_risk(name), "{name}");
        }
    }

    #[test]
    fn an_answer_always_asks_and_the_next_page_only_near_risk() {
        for name in [
            "OK",
            "O.K.",
            "Okay",
            "Yes",
            "Yes, continue",
            "Confirm",
            "Proceed",
            "확인",
            "확인했어요",
            "예",
            "네, 좋아요",
            "진행",
            "계속 진행",
        ] {
            assert!(always_asks(name), "{name}");
        }
        for name in [
            "Next",
            "Done",
            "Continue",
            "Next page",
            "계속",
            "계속하기",
            "다음",
            "완료",
        ] {
            assert!(!always_asks(name) && asks_near_risk(name), "{name}");
        }
        for name in ["OK", "Yes, continue", "다음", "확인", "계속하기", "O.K."] {
            assert!(is_vague(name), "{name}");
        }
        for name in ["Next page", "Yesterday", "네트워크", "Save", "+"] {
            assert!(!is_vague(name), "{name}");
        }
        assert!(!always_asks("Yesterday") && !always_asks("네트워크"));
    }

    #[test]
    fn a_name_in_another_script_is_foreign() {
        // The last ones begin with a Cyrillic letter, and are signs without words.
        for name in [
            "削除",
            "送信",
            "Удалить",
            "Löschen",
            "حذف",
            "\u{405}end",
            "🗑",
            "\u{100000}",
        ] {
            assert!(is_foreign(name) && always_asks(name), "{name}");
        }
        for name in ["Save…", "Don’t save", "저장 (2)", "A–Z", "Ｓａｖｅ"] {
            assert!(!is_foreign(name), "{name}");
        }
        // Nobody can tell from its letters.
        assert!(!always_asks("Enviar"));
    }
}
