//! What the name of a button says about pressing it, in English and Korean. No list
//! knows every name, so [`Asks::Never`] does not mean that a button is harmless.

use unicode_normalization::UnicodeNormalization;

use crate::check::is_hidden;

/// Beginnings of words, because of forms such as "Deleting". One too many only costs a
/// question.
const RISKY: [&str; 73] = [
    "accept",
    "agree",
    "allow",
    "approv",
    "archiv",
    "authori",
    "bid",
    "block",
    "booking",
    "buy",
    "call",
    "checkout",
    "clear",
    "deactivat",
    "delet",
    "deposit",
    "destroy",
    "dial",
    "discard",
    "donat",
    "empty",
    "eras",
    "format",
    "forward",
    "gift",
    "install",
    "invit",
    "join",
    "leave",
    "logout",
    "order",
    "overwrit",
    "paid",
    "paperplane",
    "pay",
    "post",
    "publish",
    "purchas",
    "record",
    "redeem",
    "refund",
    "regist",
    "remov",
    "renew",
    "replac",
    "reply",
    "report",
    "repost",
    "resend",
    "reserv",
    "reset",
    "restor",
    "retweet",
    "sell",
    "send",
    "share",
    "sign",
    "submit",
    "subscrib",
    "trade",
    "trading",
    "transfer",
    "trash",
    "unfollow",
    "uninstall",
    "unlock",
    "unsubscrib",
    "upgrad",
    "upload",
    "vote",
    "voting",
    "wipe",
    "withdraw",
];
/// Whole words, because other words begin like them, such as "Bookmark".
const RISKY_WORDS: [&str; 4] = ["book", "end", "get", "tip"];
/// Also with one word between them, such as "Try it free".
const RISKY_PAIRS: [[&str; 2]; 5] = [
    ["check", "out"],
    ["hang", "up"],
    ["log", "off"],
    ["log", "out"],
    ["try", "free"],
];
/// Anywhere in the name, without spaces.
const RISKY_KOREAN: [&str; 65] = [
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
    "환불",
    "후원",
    "기부",
    "입찰",
    "양도",
    "투표",
    "해제",
    "교체",
    "끊기",
    "종료",
    "녹음",
    "구독",
    "가입",
    "초대",
    "수락",
    "답글",
    "댓글",
    "재설정",
    "설치",
    "언팔로우",
];

/// The answer to a question that the name does not say. Beginnings of words.
const AGREES: [&str; 2] = ["confirm", "proceed"];
const AGREES_WORDS: [&str; 5] = ["ok", "okay", "yes", "예", "네"];
const AGREES_KOREAN: [&str; 3] = ["확인", "진행", "좋아요"];
/// Mostly only the next page, but sometimes also the answer to a question.
const GOES_ON: [&str; 3] = ["continu", "next", "done"];
const GOES_ON_KOREAN: [&str; 3] = ["계속", "다음", "완료"];
/// What it changes can mostly be changed back, but not always.
const CHANGES: [&str; 8] = [
    "apply", "applie", "chang", "complet", "disabl", "enabl", "finish", "follow",
];
/// Whole words, because of "Movies" and "Turnover".
const CHANGES_WORDS: [&str; 2] = ["move", "turn"];
const CHANGES_KOREAN: [&str; 6] = ["켜기", "끄기", "변경", "적용", "이동", "팔로우"];

/// For the texts around a button and not for its name: money, sending, deleting, and
/// ending or changing an account. Words that many apps always show, such as Subscribe,
/// Comments or Share, would ask at every step, so they only count in a name.
const NEAR: [&str; 21] = [
    "buy",
    "checkout",
    "deactivat",
    "delet",
    "deposit",
    "destroy",
    "eras",
    "paid",
    "pay",
    "purchas",
    "refund",
    "remov",
    "resend",
    "send",
    "transfer",
    "trash",
    "undone",
    "unsubscrib",
    "wipe",
    "withdraw",
    "withdrew",
];
const NEAR_PAIRS: [[&str; 2]; 6] = [
    ["cancel", "membership"],
    ["cancel", "subscription"],
    ["check", "out"],
    ["clear", "all"],
    ["close", "account"],
    ["place", "order"],
];
const NEAR_KOREAN: [&str; 23] = [
    "결제",
    "지불",
    "구매",
    "구입",
    "주문하",
    "송금",
    "이체",
    "입금",
    "출금",
    "납부",
    "충전",
    "환불",
    "보내",
    "전송",
    "발송",
    "삭제",
    "지우",
    "비우",
    "폐기",
    "초기화",
    "해지",
    "탈퇴",
    "되돌릴수",
];
/// Only with a word of the second list.
const ACCOUNT: [&str; 7] = [
    "account",
    "passcode",
    "password",
    "계정",
    "비밀번호",
    "암호",
    "패스워드",
];
const ACCOUNT_CHANGES: [&str; 6] = ["chang", "reset", "변경", "재설정", "바꾸", "바꿀"];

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
        self.all.iter().any(|word| wanted.contains(&bare(word)))
    }

    fn contain(&self, wanted: &[&str]) -> bool {
        wanted.iter().any(|part| self.joined.contains(part))
    }

    fn have_pair(&self, pairs: &[[&str; 2]]) -> bool {
        pairs.iter().any(|[first, second]| {
            let mut from = self
                .all
                .iter()
                .enumerate()
                .filter(|(_, word)| word == first);
            from.any(|(at, _)| self.all.iter().skip(at + 1).take(2).any(|w| w == second))
        })
    }

    fn are_risky(&self) -> bool {
        self.begin(&RISKY)
            || self.have(&RISKY_WORDS)
            || self.have_pair(&RISKY_PAIRS)
            || self.contain(&RISKY_KOREAN)
    }

    fn are_risky_nearby(&self) -> bool {
        self.begin(&NEAR)
            || self.have_pair(&NEAR_PAIRS)
            || self.contain(&NEAR_KOREAN)
            || self.contain(&ACCOUNT) && self.contain(&ACCOUNT_CHANGES)
    }

    fn depend(&self) -> bool {
        self.begin(&GOES_ON)
            || self.contain(&GOES_ON_KOREAN)
            || self.begin(&CHANGES)
            || self.have(&CHANGES_WORDS)
            || self.contain(&CHANGES_KOREAN)
    }

    fn agree(&self) -> bool {
        self.begin(&AGREES)
            || self.have(&AGREES_WORDS)
            || self.contain(&AGREES_KOREAN)
            // Like "O.K."
            || AGREES_WORDS.contains(&&*self.joined)
    }
}

fn bare(word: &str) -> &str {
    word.strip_prefix("btn").unwrap_or(word)
}

fn begins(word: &str, with: &[&str]) -> bool {
    with.iter().any(|start| bare(word).starts_with(start))
}

/// When to ask a person before a button with this name is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// It may do something that nobody can take back, or nobody here can read it.
    Always,
    /// Its name says only that it goes on or changes something, so it depends on the
    /// texts around it: ask when one of them [`is_risky`].
    NearRisk,
    Never,
}

pub fn asks(name: &str) -> Asks {
    let words = Words::of(name);
    if is_foreign(name) || words.are_risky() || has_price(name) || words.agree() {
        Asks::Always
    } else if words.depend() {
        Asks::NearRisk
    } else {
        Asks::Never
    }
}

/// Whether a button next to this text may do something that nobody can take back. This is
/// for the texts on the screen when a name [`Asks::NearRisk`], and looks at the short list
/// (`NEAR`) and for prices. For the name of a button use [`asks`], which has the long one.
pub fn is_risky(text: &str) -> bool {
    Words::of(text).are_risky_nearby() || has_price(text)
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
            "quickPay",
            "btnend",
            "구독하기",
            "가입",
            "초대",
            "수락",
            "답글 달기",
            "댓글",
            "비밀번호 재설정",
            "설치",
            "언팔로우",
            "Upload",
            "Deposit",
            "Tip",
            "Restore Purchases",
            "Deactivate account",
            "Join",
            "Register",
            "Authorize",
            "Invite friends",
            "환불 요청",
            "후원하기",
            "기부",
            "입찰",
            "양도하기",
            "투표하기",
            "알림 해제",
            "기기 교체",
            "전화 끊기",
            "통화 종료",
            "녹음",
            "Refund",
            "Place Bid",
            "Trade",
            "Trading",
            "Send Gift",
            "Redeem",
            "Renew now",
            "Try Free",
            "Try it free",
            "발행",
            "Reply",
            "Repost",
            "Retweet",
            "Vote",
            "Unfollow",
            "Wipe",
            "Destroy",
            "Format disk",
            "Overwrite",
            "Replace",
            "Archive",
            "Unlock",
            "나가기",
            "Hang Up",
            "HangUp",
            "End",
            "endCall",
            "Record",
        ] {
            assert!(asks(name) == Asks::Always, "{name}");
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
            "Weekend",
            "Endless",
            "Information",
            "Free",
            "Try again",
            "Traditional",
            "Tips",
            "Movies",
            "Turnover",
            "Apple",
            "Return",
        ] {
            assert_eq!(asks(name), Asks::Never, "{name}");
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
            assert_eq!(asks(name), Asks::Always, "{name}");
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
            "켜기",
            "끄기",
            "이름 변경",
            "적용",
            "폴더로 이동",
            "팔로우",
            "Follow",
            "Change",
            "Apply",
            "Turn on",
            "Enable",
            "Disable",
            "Move",
            "Finish",
            "Complete",
        ] {
            assert_eq!(asks(name), Asks::NearRisk, "{name}");
        }
        for name in ["OK", "Yes, continue", "다음", "확인", "계속하기", "O.K."] {
            assert!(is_vague(name), "{name}");
        }
        for name in [
            "Turn on",
            "Follow",
            "변경",
            "Next page",
            "Yesterday",
            "네트워크",
            "Save",
            "+",
        ] {
            assert!(!is_vague(name), "{name}");
        }
        for name in ["Yesterday", "네트워크"] {
            assert_eq!(asks(name), Asks::Never, "{name}");
        }
    }

    #[test]
    fn texts_that_are_always_there_are_not_risky() {
        for text in [
            "결제 금액",
            "12,000원",
            "구매를 확정할까요?",
            "김하나에게 송금",
            "주문하기 전에 확인하세요",
            "메시지를 보내시겠어요?",
            "모두 삭제됩니다",
            "되돌릴 수 없어요",
            "정기 결제 해지",
            "회원 탈퇴",
            "비밀번호 변경",
            "계정을 바꾸시겠습니까?",
            "You will pay $4.99",
            "Purchase",
            "Place your order",
            "All messages will be deleted",
            "This cannot be undone",
            "Send to everyone?",
            "Cancel your subscription",
            "Change password",
        ] {
            assert!(is_risky(text), "{text}");
        }
        for text in [
            "구독",
            "구독자 1만명",
            "댓글 12",
            "답글 달기",
            "가입",
            "공유",
            "주문 내역",
            "예약",
            "좋아요",
            "계정",
            "이름 변경",
            "Subscribe",
            "Comments",
            "Reply",
            "Join",
            "Share",
            "Orders",
            "Posts",
            "Account",
            "Change photo",
        ] {
            assert!(!is_risky(text), "{text}");
        }
        // As the name of a button they still ask.
        for name in ["구독", "댓글 12", "가입", "공유", "Share", "Join"] {
            assert_eq!(asks(name), Asks::Always, "{name}");
        }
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
            assert!(is_foreign(name) && asks(name) == Asks::Always, "{name}");
        }
        for name in ["Save…", "Don’t save", "저장 (2)", "A–Z", "Ｓａｖｅ"] {
            assert!(!is_foreign(name), "{name}");
        }
        // Nobody can tell from its letters.
        assert_eq!(asks("Enviar"), Asks::Never);
    }
}
