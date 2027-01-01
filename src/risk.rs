//! What the name of a button says about pressing it, in English and Korean. No list
//! knows every name, so [`Asks::Never`] does not mean that a button is harmless.

use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;

use crate::check::is_hidden;

/// Beginnings of words, because of forms such as "Deleting". One too many only costs a
/// question.
const RISKY: [&str; 81] = [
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
    "charg",
    "checkout",
    "clear",
    "deactivat",
    "delet",
    "deposit",
    "destroy",
    "dial",
    "discard",
    "donat",
    "emergenc",
    "empty",
    "eras",
    "facetime",
    "format",
    "forward",
    "gift",
    "install",
    "invit",
    "join",
    "leave",
    "login",
    "logout",
    "membership",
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
    "rent",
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
    "subscript",
    "trade",
    "trading",
    "transfer",
    "trash",
    "trust",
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
const RISKY_WORDS: [&str; 12] = [
    "bet", "book", "comment", "end", "enviar", "exchange", "get", "invest", "kaufen", "sos", "tip",
    "unfriend",
];
/// Also with one word between them, such as "Try it free".
const RISKY_PAIRS: [[&str; 2]; 11] = [
    ["cash", "out"],
    ["check", "out"],
    ["continue", "with"],
    ["go", "live"],
    ["hang", "up"],
    ["log", "in"],
    ["log", "off"],
    ["log", "out"],
    ["power", "off"],
    ["start", "trial"],
    ["try", "free"],
];
/// Also with spaces inside, and inside of a longer word such as "회원탈퇴".
const RISKY_KOREAN: [&str; 96] = [
    "투자하기",
    "계약하기",
    "호출하기",
    "보내",
    "전송",
    "전달",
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
    "인출",
    "구매",
    "구입",
    "판매",
    "팔기",
    "매수",
    "매도",
    "주문",
    "예약",
    "예매하기",
    "대여하기",
    "참여하기",
    "삭제",
    "지우",
    "제거",
    "비우",
    "버리",
    "폐기",
    "초기화",
    "복원",
    "게시",
    "등록",
    "올리기",
    "업로드",
    "발행",
    "공유",
    "리트윗",
    "제출",
    "신청",
    "해지",
    "해약하기",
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
    "나가시겠",
    "나갈까",
    "끊을까",
    "버릴까",
    "올릴까",
    "받을까",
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
    "업그레이드",
    "언팔로우",
    "받기",
    "무료체험",
    "환전",
    "덮어쓰",
    "덮어쓸",
    "확정",
    "신뢰",
    "로그인",
    "멤버십",
    "전원끄기",
];

/// Whoever goes on with one of these logs in.
const COMPANIES: [&str; 14] = [
    "apple",
    "facebook",
    "github",
    "google",
    "kakao",
    "microsoft",
    "naver",
    "구글",
    "깃허브",
    "네이버",
    "애플",
    "카카오",
    "토스",
    "페이스북",
];

/// Whom somebody calls with one of these.
const EMERGENCY: [&str; 3] = ["112", "119", "911"];
const EMERGENCY_KOREAN: &str = "긴급";
/// It is a call when it stands alone or with one of these, unlike "Page 119" and "긴급 뉴스".
const CALLS: [&str; 7] = [
    "ambulanc", "call", "dial", "emergenc", "fire", "police", "text",
];
const CALLS_KOREAN: [&str; 11] = [
    "전화", "통화", "신고", "연결", "연락", "호출", "구조", "구급", "경찰", "소방", "문자",
];
/// Ways to pay end like this, as "카카오페이" does. "페이지" does not.
const PAYS: &str = "페이";
/// With one of these it is a page whose name was cut.
const PAGES: [&str; 8] = ["마이", "메인", "블로그", "상세", "웹", "첫", "팬", "홈"];
/// Turned around, and not traded.
const SWAPPED: [&str; 5] = ["camera", "cameras", "languages", "sides", "views"];

/// Leaves a question without agreeing to anything, or has nothing to do with one. With each
/// what a text has when it speaks of the same thing, and then the button may be the answer.
/// "Home" is missing, because it can also be an address.
const LEAVES: [(&str, &[&str]); 16] = [
    ("back", BACK),
    ("cancel", CANCEL),
    ("close", CLOSE),
    ("dismiss", &["dismiss"]),
    ("goback", BACK),
    ("menu", MENU),
    ("openmenu", MENU),
    ("search", SEARCH),
    ("닫기", CLOSE),
    ("뒤로", BACK),
    ("뒤로가기", BACK),
    ("검색", SEARCH),
    ("메뉴", MENU),
    ("메뉴열기", MENU),
    ("취소", CANCEL),
    ("취소하기", CANCEL),
];
const BACK: &[&str] = &["back", "뒤로"];
const CANCEL: &[&str] = &["cancel", "취소"];
const CLOSE: &[&str] = &["clos", "닫"];
const MENU: &[&str] = &["menu", "메뉴"];
const SEARCH: &[&str] = &["search", "검색"];
/// A question with one of these may be about ending something, such as a booking.
const ENDS: [&str; 5] = ["cancel", "취소", "닫겠", "닫으", "닫을"];
/// "취소할 수 없습니다" warns, and does not speak of cancelling.
const NOT_KOREAN: [&str; 8] = [
    "가불가",
    "되지않",
    "될수없",
    "불가",
    "하실수없",
    "하지못",
    "할수없",
    "는불가",
];
/// Letters of a text that can be the title of a dialog.
const TITLE: usize = 40;
/// Such a question says itself not what it is about: "Are you sure?"
const UNSURE: [&str; 3] = ["sure", "really", "certain"];
/// Beginnings of words.
const UNSURE_WORDS: [&str; 2] = ["continu", "proceed"];
const UNSURE_KOREAN: [&str; 3] = ["정말", "진행", "계속"];

/// Names that end something, besides those in [`LEAVES`]. Beginnings of words.
const STOPS: [&str; 7] = [
    "abort",
    "cancel",
    "clos",
    "discontinu",
    "dismiss",
    "quit",
    "stop",
];
const STOPS_KOREAN: [&str; 6] = ["취소", "닫기", "중지", "중단", "그만", "끝내"];

/// Texts that warn of something nobody can take back. Beginnings of words.
const FOREVER: [&str; 4] = ["irreversible", "lost", "permanent", "undone"];
const FOREVER_PAIRS: [[&str; 2]; 6] = [
    ["cannot", "reversed"],
    ["cannot", "undo"],
    ["not", "reversed"],
    ["not", "undo"],
    ["t", "reversed"],
    ["t", "undo"],
];
const FOREVER_KOREAN: [&str; 5] = ["되돌릴수", "복구할수없", "사라집", "영구", "취소할수없"];

/// Whole words of an answer such as "No" and "Don't Keep".
const REFUSES: [&str; 6] = ["don", "dont", "never", "no", "nope", "not"];
const REFUSES_KOREAN: [&str; 5] = ["아뇨", "아니", "안하", "안함", "않"];
/// Who refuses this ends it.
const KEEPS: [&str; 9] = [
    "continu", "keep", "renew", "save", "stay", "갱신", "계속", "유지", "저장",
];
/// With one of [`KEEPS`] in the same name, no question is needed: "Don't Save". Unlike
/// "No, keep it".
const NOT: [&str; 4] = ["don", "dont", "never", "not"];
const NOT_AFTER_KOREAN: [&str; 3] = ["안하", "안함", "않"];

/// Keys that send no text and no form, besides those for one character.
const KEYS: [&str; 7] = ["123", "abc", "search", "shift", "space", "검색", "숫자"];
/// Some iPhones may give these keys as buttons.
const SUBMITS: [&str; 15] = [
    "enter",
    "go",
    "join",
    "return",
    "route",
    "send",
    "가입",
    "경로",
    "리턴",
    "보내기",
    "엔터",
    "연결",
    "이동",
    "전송",
    "참여",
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

/// "해지" is also an ending, as in "편해지는". Then one of these comes after it.
const ENDS_LIKE: &str = "해지";
/// Something that can be ended. Right after one of these it is no ending.
const ENDED: [&str; 8] = [
    "구독",
    "계약",
    "결제",
    "약정",
    "멤버십",
    "서비스",
    "보험",
    "회원",
];
const AFTER_ENDING: [char; 10] = ['는', '고', '면', '며', '다', '기', '네', '도', '거', '지'];

/// For the texts around a button: money, sending, deleting, and
/// ending or changing an account. Words that many apps always show, such as Subscribe,
/// Comments or Share, would ask at every step, so they only count in a name
/// and in a question.
const NEAR: [&str; 25] = [
    "buy",
    "charged",
    "checkout",
    "deactivat",
    "delet",
    "deposit",
    "destroy",
    "eras",
    "irreversible",
    "paid",
    "pay",
    "permanent",
    "purchas",
    "refund",
    "remov",
    "renews",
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
const NEAR_PAIRS: [[&str; 2]; 23] = [
    ["cancel", "booking"],
    ["cancel", "membership"],
    ["cancel", "order"],
    ["cancel", "plan"],
    ["cancel", "reservation"],
    ["cancel", "subscription"],
    ["cannot", "reversed"],
    ["cannot", "undo"],
    ["check", "out"],
    ["clear", "all"],
    ["close", "account"],
    ["confirm", "order"],
    ["end", "membership"],
    ["factory", "reset"],
    ["not", "reversed"],
    ["not", "undo"],
    ["place", "bid"],
    ["place", "order"],
    ["reset", "all"],
    ["reset", "settings"],
    ["sign", "agreement"],
    ["t", "reversed"],
    ["t", "undo"],
];
const NEAR_KOREAN: [&str; 54] = [
    "결제",
    "지불",
    "구매",
    "구입",
    "주문하",
    "송금",
    "이체",
    "입금",
    "출금",
    "인출",
    "납부",
    "충전",
    "환불",
    "보내",
    "보낼",
    "보냅",
    "전송",
    "발송",
    "삭제",
    "지우",
    "지울",
    "지웁",
    "비우",
    "비울",
    "비웁",
    "폐기",
    "초기화",
    "해지",
    "탈퇴",
    "되돌릴수",
    "청구",
    "확정",
    "영구",
    "복구할수없",
    "취소할수없",
    "덮어쓰",
    "덮어쓸",
    "자동갱신",
    "멤버십취소",
    "멤버십을취소",
    "예약취소",
    "예약을취소",
    "주문취소",
    "주문을취소",
    "구독취소",
    "구독을취소",
    "재설정합",
    "재설정됩",
    "계약체결",
    "계약을체결",
    "서명",
    "사라집",
    "대출신청",
    "대출을신청",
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

/// Next to a number.
const MONEY: [&str; 14] = [
    "aud", "cad", "chf", "cny", "dollar", "dollars", "eur", "euro", "euros", "gbp", "jpy", "krw",
    "usd", "won",
];
/// Between a number and the currency, as in "3만 5천원".
const KOREAN_NUMBERS: [char; 6] = ['십', '백', '천', '만', '억', '조'];

#[derive(Default)]
struct Words {
    oversized: bool,
    /// Also those inside of one like `btnSend`.
    all: Vec<String>,
    /// Only the letters and digits.
    joined: String,
    /// Where a word begins in it.
    starts: Vec<usize>,
}

impl Words {
    fn of(name: &str) -> Self {
        // Bound normalization and quadratic word matching before allocating.
        // Never treat a truncated label as a harmless action.
        if name.len() > 4096 {
            return Self {
                oversized: true,
                ..Self::default()
            };
        }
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
        let starts = parts.iter().scan(0, |at, part| {
            *at += part.len();
            Some(*at - part.len())
        });
        let starts = starts.collect();
        // The parts come together, because a pair has to be side by side.
        whole.retain(|word| !parts.contains(word));
        parts.append(&mut whole);
        parts.retain(|word| !word.is_empty());
        Self {
            oversized: false,
            all: parts,
            joined,
            starts,
        }
    }

    fn begin(&self, with: &[&str]) -> bool {
        self.all.iter().any(|word| begins(word, with))
    }

    fn have(&self, wanted: &[&str]) -> bool {
        self.all.iter().any(|word| wanted.contains(&bare(word)))
    }

    fn contain(&self, wanted: &[&str]) -> bool {
        wanted.iter().any(|part| {
            let mut found = self.joined.match_indices(part);
            found.any(|(at, _)| self.is_meant(at, part))
        })
    }

    /// Two words side by side can have it by chance, as "정보 내역" has "보내".
    fn is_meant(&self, at: usize, part: &str) -> bool {
        if self.starts.contains(&at) {
            return true;
        }
        let end = at + part.len();
        // The last two syllables of "이전달" (previous month) also spell "forward".
        if part == "전달"
            && let Some(before) = self.joined[..end].strip_suffix("이전달")
            && self.starts.contains(&before.len())
            && (end == self.joined.len() || self.starts.contains(&end))
        {
            return false;
        }
        let is_ending = || {
            part == ENDS_LIKE
                && self.joined[end..].starts_with(AFTER_ENDING)
                && !ENDED.iter().any(|what| self.joined[..at].ends_with(what))
        };
        !self.starts.iter().any(|start| (at..end).contains(start)) && !is_ending()
    }

    /// Up to `between` words may be between the two.
    fn have_pair(&self, pairs: &[[&str; 2]], between: usize) -> bool {
        pairs.iter().any(|[first, second]| {
            let mut from = self
                .all
                .iter()
                .enumerate()
                .filter(|(_, word)| word == first);
            from.any(|(at, _)| {
                self.all
                    .iter()
                    .skip(at + 1)
                    .take(between + 1)
                    .any(|w| w == second)
            })
        })
    }

    fn are_risky(&self) -> bool {
        self.oversized
            || self.begin(&RISKY)
            || self.have(&RISKY_WORDS)
            || self.joined.ends_with("예매")
            || self.joined.ends_with("대여")
            || self.have_pair(&RISKY_PAIRS, 1)
            || self.contain(&RISKY_KOREAN)
            || self.log_in()
            || self.all.iter().any(|word| is_way_to_pay(word))
            || self.swap()
            || self.call_for_help()
    }

    fn swap(&self) -> bool {
        self.have(&["swap"]) && !self.have(&SWAPPED)
    }

    fn call_for_help(&self) -> bool {
        let is_alone = EMERGENCY.contains(&&*self.joined) || self.joined == EMERGENCY_KOREAN;
        let has_number = self.have(&EMERGENCY);
        let is_urgent = self.contain(&[EMERGENCY_KOREAN]);
        is_alone
            || has_number && is_urgent
            || (has_number || is_urgent) && (self.begin(&CALLS) || self.contain(&CALLS_KOREAN))
    }

    /// Whether they speak of one of these. "This cannot be cancelled" does not speak of
    /// cancelling.
    fn speak_of(&self, what: &[&str]) -> bool {
        let is_told = |at: usize| {
            let mut before = self.all[..at].iter().rev().map(String::as_str);
            let last = before.find(|word| !["able", "be", "been", "to"].contains(word));
            let is_not = match last {
                Some("not" | "t") => before
                    .next()
                    .is_some_and(|word| ["can", "could", "will", "won"].contains(&word)),
                last => last == Some("cannot"),
            };
            !is_not
        };
        what.iter().any(|part| {
            if part.is_ascii() {
                let mut words = self.all.iter().enumerate();
                return words.any(|(at, word)| begins(word, &[part]) && is_told(at));
            }
            let mut found = self.joined.match_indices(part);
            found.any(|(at, _)| {
                let after = &self.joined[at + part.len()..];
                !NOT_KOREAN.iter().any(|not| after.starts_with(not))
            })
        })
    }

    /// Like "카카오로 계속하기". Other apps get an account that way.
    fn log_in(&self) -> bool {
        let goes_on = self.begin(&["continu"]) || self.contain(&["계속", "시작"]);
        // "With" something, whoever that is.
        let with = |two: &[String]| two[0].ends_with('로') && two[1].starts_with("계속");
        goes_on && (self.begin(&COMPANIES) || self.contain(&COMPANIES))
            || self.all.windows(2).any(with)
            || self.contain(&["로계속"])
    }

    fn are_risky_nearby(&self) -> bool {
        self.oversized
            || self.begin(&NEAR)
            || self.have_pair(&NEAR_PAIRS, 2)
            || self.contain(&NEAR_KOREAN)
            || self.contain(&ACCOUNT) && self.contain(&ACCOUNT_CHANGES)
    }

    fn have_price(&self) -> bool {
        let is_number = |word: &str| word.chars().all(char::is_numeric);
        self.all.windows(2).any(|two| {
            let (first, second) = (&*two[0], &*two[1]);
            is_number(first) && MONEY.contains(&second)
                // Like "USD 10", but not "won 10 games".
                || first.len() == 3 && first != "won" && MONEY.contains(&first) && is_number(second)
        })
    }

    fn refuse(&self) -> bool {
        self.have(&REFUSES) || self.contain(&REFUSES_KOREAN)
    }

    fn give_up(&self) -> bool {
        (self.have(&NOT) || self.contain(&NOT_AFTER_KOREAN)) && self.speak_of(&KEEPS)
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

fn is_way_to_pay(word: &str) -> bool {
    word.strip_suffix(PAYS)
        .is_some_and(|whose| !PAGES.contains(&whose))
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
    // The short list too, so that no text can be risky next to a button but not on it.
    if words.are_risky() || is_foreign(name) || risky_words(name, &words) || words.agree() {
        Asks::Always
    } else if words.depend() {
        Asks::NearRisk
    } else {
        Asks::Never
    }
}

/// Whether a button next to this text may do something that nobody can take back, or the
/// text is in a language that is not known here. This is for the texts on the screen when a
/// name [`Asks::NearRisk`], and looks at the short list (`NEAR`) and for prices. A question
/// is mostly what the button answers, so all words of [`asks`] count in one. For the name
/// of a button use [`asks`].
pub fn is_risky(text: &str) -> bool {
    risky_words(text, &Words::of(text))
}

fn risky_words(text: &str, words: &Words) -> bool {
    words.are_risky_nearby()
        || has_question_mark(text) && words.are_risky()
        || words.have_price()
        || has_price(text)
        || has_foreign_letters(text)
}

/// Whether a text wants an answer.
pub fn is_question(text: &str) -> bool {
    let text = text.trim_end();
    has_question_mark(text)
        || ["까요", "니까", "나요"]
            .iter()
            .any(|end| text.trim_end_matches('.').ends_with(end))
}

/// The one inside of an address, as in "example.com/list?page=2", asks nothing.
fn has_question_mark(text: &str) -> bool {
    text.contains('？')
        || text.split_whitespace().any(|word| {
            word.split_once('?').is_some_and(|(before, after)| {
                let goes_on = after.starts_with(|c: char| c.is_ascii_alphanumeric());
                !(goes_on && (before.contains('/') || after.contains('=')))
            })
        })
}

/// The questions on a screen that are about something that nobody can take back, and
/// titles such as "Cancel Subscription", which need no question. Any button there may be
/// the answer, whatever it is called. `plain` are the texts that are no buttons.
pub fn dangerous_texts<'a>(texts: &[&'a str], plain: &[&'a str]) -> Vec<&'a str> {
    // Only the membership checks are unordered. Preserve every occurrence
    // and its original position when returning questions and titles.
    let plain: HashSet<_> = plain.iter().copied().collect();
    let mut verdicts = HashMap::new();
    let mut has_risk = false;
    for (i, &text) in texts.iter().chain(&plain).enumerate() {
        verdicts.entry(text).or_insert_with(|| {
            let words = Words::of(text);
            let title = plain.contains(text) && is_short(text);
            let question = is_question(text);
            let ends = (title || question) && words.speak_of(&ENDS);
            let risky = (question || title && ends) && words.are_risky();
            let nearby = i < texts.len() && (question || !has_risk) && risky_words(text, &words);
            has_risk |= nearby || title && ends;
            let always = title && !text.trim_end().ends_with(['.', '!']) && ends && risky
                || question && (risky || nearby || ends);
            let unsure = question
                && !always
                && (words.have(&UNSURE)
                    || words.begin(&UNSURE_WORDS)
                    || words.contain(&UNSURE_KOREAN));
            (always, unsure)
        });
    }
    texts
        .iter()
        .copied()
        .filter(|text| {
            let (always, unsure) = verdicts[text];
            always || has_risk && unsure
        })
        .collect()
}

/// Whether this button agrees to nothing: it only leaves, or it is a search or a menu.
/// "Cancel" may, when one of these texts speaks of cancelling something.
pub fn only_leaves(name: &str, texts: &[&str]) -> bool {
    let name = Words::of(name).joined;
    let leaves = LEAVES.iter().find(|(leaves, _)| *leaves == name);
    leaves.is_some_and(|(_, same)| !texts.iter().any(|text| Words::of(text).speak_of(same)))
}

/// The first of these texts that [`is_risky`].
pub fn first_risky<'a>(texts: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    texts.into_iter().find(|text| is_risky(text))
}

/// Whether a person has to agree before a button with this name is pressed on a screen
/// with these texts. See [`dangerous_texts`].
pub fn asks_on(name: &str, texts: &[&str], plain: &[&str]) -> bool {
    match asks(name) {
        _ if Words::of(name).give_up() => true,
        Asks::Always => true,
        Asks::NearRisk => {
            first_risky(texts.iter().copied()).is_some()
                || !dangerous_texts(texts, plain).is_empty()
        }
        Asks::Never => false,
    }
}

/// Whether a button leaves or ends something, or says no to a question.
pub fn ends_something(name: &str) -> bool {
    let words = Words::of(name);
    words.refuse() || can_end(&words)
}

fn can_end(words: &Words) -> bool {
    LEAVES.iter().any(|(leaves, _)| *leaves == words.joined)
        || words.begin(&STOPS)
        || words.contain(&STOPS_KOREAN)
}

/// The text on the screen that makes a button end something: "Cancel" when a dangerous
/// question or a warning speaks of cancelling, and "No" when a question is about keeping
/// something. See [`dangerous_texts`] for the texts.
pub fn ends_what_is_asked<'a>(name: &str, texts: &[&'a str], plain: &[&'a str]) -> Option<&'a str> {
    ends_with_dangers(name, texts, plain, None)
}

/// Reuse the verdicts for this exact reading when a list is already being built.
pub(crate) fn ends_with_dangers<'a>(
    name: &str,
    texts: &[&'a str],
    plain: &[&'a str],
    known: Option<&[&'a str]>,
) -> Option<&'a str> {
    let words = Words::of(name);
    if words.refuse() {
        return asks_to_keep(texts, plain);
    }
    if !can_end(&words) {
        return None;
    }
    let computed;
    let dangerous = match known {
        Some(dangerous) => dangerous,
        None => {
            computed = dangerous_texts(texts, plain);
            &computed
        }
    };
    let only_leaves = only_leaves(name, &[plain, dangerous].concat());
    let asked = dangerous.first().copied().filter(|_| !only_leaves);
    asked.or_else(|| {
        let warning = plain.iter().copied().find(|text| warns(text))?;
        // The title may say what the warning is about.
        let around = plain.iter().copied();
        let around = around.filter(|text| is_short(text) || warns(text));
        (!self::only_leaves(name, &around.collect::<Vec<_>>())).then_some(warning)
    })
}

fn asks_to_keep<'a>(texts: &[&'a str], plain: &[&'a str]) -> Option<&'a str> {
    let questions = || texts.iter().copied().filter(|text| is_question(text));
    questions().next()?;
    let titles = plain.iter().copied().filter(|text| is_short(text));
    let mut about = questions().chain(titles);
    about.find(|text| Words::of(text).speak_of(&KEEPS))
}

fn warns(text: &str) -> bool {
    let words = Words::of(text);
    words.begin(&FOREVER) || words.have_pair(&FOREVER_PAIRS, 2) || words.contain(&FOREVER_KOREAN)
}

/// Whether it can be the title of a dialog.
fn is_short(text: &str) -> bool {
    text.chars().count() <= TITLE
}

/// Whether a key of the keyboard may send the text or the form. One that is not known
/// may do so.
pub fn key_submits(name: &str) -> bool {
    let is_one_character = name.trim().chars().count() == 1;
    !is_one_character && !KEYS.contains(&&*Words::of(name).joined)
}

/// Whether a button is called like a key that sends the text or the form.
pub fn is_like_submit(name: &str) -> bool {
    SUBMITS.contains(&&*Words::of(name).joined)
}

/// The App Store writes only the price on the button that buys.
fn has_price(text: &str) -> bool {
    let text: String = text.nfkc().filter(|c| !c.is_whitespace()).collect();
    let mut is_amount = false;
    text.char_indices().any(|(at, c)| {
        let is_won =
            || c == '원' || text[at..].starts_with("달러") || text[at..].starts_with("유로");
        let is_price = matches!(c, '$' | '€' | '£' | '¥' | '₩') || is_amount && is_won();
        is_amount = c.is_numeric() || is_amount && KOREAN_NUMBERS.contains(&c);
        is_price
    })
}

/// Pictures and signs do not count, because they are on many screens. The name of a button
/// has to be readable as a whole, see [`is_foreign`].
pub(crate) fn has_foreign_letters(text: &str) -> bool {
    text.nfkc().any(|c| {
        // These are letters in a box, such as those of flags.
        let is_picture = ('\u{1f100}'..='\u{1f1ff}').contains(&c);
        c.is_alphabetic() && !is_picture && !is_known(c)
    })
}

/// Of English and Korean.
fn is_known(c: char) -> bool {
    matches!(c,
        ' '..='~'
        | '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7a3}'
        | '‘' | '’' | '“' | '”' | '«' | '»' | '·' | '•' | '–' | '—' | '−' | '×')
}

/// Whether nobody here can read it: it has letters or signs of another script. Some
/// letters of those also look like English ones.
pub fn is_foreign(name: &str) -> bool {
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
    fn perf_t1_danger_order_and_context() {
        let texts = [
            "Continue?",
            "Cancel Subscription",
            "Delete?",
            "계속할까요?",
            "Continue?",
            "Ｄｅｌｅｔｅ?",
            "취소",
            "No",
        ];
        for mask in 0..(1 << texts.len()) {
            let plain: Vec<_> = texts
                .iter()
                .enumerate()
                .filter_map(|(i, &text)| (mask & (1 << i) != 0).then_some(text))
                .collect();
            let found = dangerous_texts(&texts, &plain);
            let expected: Vec<_> = texts
                .iter()
                .copied()
                .filter(|text| {
                    let words = Words::of(text);
                    let title = plain.contains(text)
                        && is_short(text)
                        && !text.trim_end().ends_with(['.', '!'])
                        && words.speak_of(&ENDS)
                        && words.are_risky();
                    let has_risk = texts.iter().any(|t| is_risky(t))
                        || plain
                            .iter()
                            .any(|t| is_short(t) && Words::of(t).speak_of(&ENDS));
                    title
                        || is_question(text)
                            && (words.are_risky()
                                || is_risky(text)
                                || words.speak_of(&ENDS)
                                || has_risk
                                    && (words.have(&UNSURE)
                                        || words.begin(&UNSURE_WORDS)
                                        || words.contain(&UNSURE_KOREAN)))
                })
                .collect();
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn a_name_that_ends_something_counts_when_a_question_is_about_that() {
        for (name, text, is_asked) in [
            ("Cancel", "Cancel your subscription?", true),
            ("Cancel plan", "Cancel your subscription?", true),
            ("취소", "구독을 취소할까요?", true),
            ("닫기", "계좌를 닫을까요?", true),
            ("Close", "Close your account?", true),
            ("Stop", "Stop the recording?", true),
            ("중지", "녹음을 중지할까요?", true),
            ("Cancel", "Delete this chat?", false),
            ("취소", "이 대화를 삭제할까요?", false),
            ("Cancel", "This cannot be cancelled. Delete it?", false),
            ("Cancel", "Notes", false),
            ("Family", "Cancel your subscription?", false),
        ] {
            let found = ends_what_is_asked(name, &[name, text], &[text]);
            assert_eq!(found, is_asked.then_some(text), "{name}: {text}");
        }
    }

    #[test]
    fn a_name_counts_the_same_in_both_languages_next_to_the_same_texts() {
        let pages: [(&[&str], &[&str], bool); 34] = [
            (&["Save changes?"], &["No", "Don't Save"], true),
            (
                &["변경 사항을 저장할까요?"],
                &["아니요", "저장 안 함"],
                true,
            ),
            (&["Stay signed in?"], &["No", "Not Now"], true),
            (
                &["로그인 상태를 유지할까요?"],
                &["아니요", "나중에 안 함"],
                true,
            ),
            (&["Renew your plan?", "Continue?"], &["No"], true),
            (&["이용권을 갱신할까요?"], &["아니요"], true),
            // These say it themselves.
            (
                &["Notes"],
                &["Don't Save", "Do not keep", "저장 안 함", "저장하지 않기"],
                true,
            ),
            (
                &["Notes"],
                &["No", "Not Now", "Save", "아니요", "저장"],
                false,
            ),
            // This keeps it.
            (
                &["Cancel your plan?"],
                &["No, keep it", "아니요, 유지할게요"],
                false,
            ),
            (&["Leave without saving?"], &["No"], false),
            // The warning says what cancelling does.
            (&["취소하면 되돌릴 수 없습니다."], &["취소", "Cancel"], true),
            (&["Cancelling cannot be undone."], &["Cancel", "취소"], true),
            (
                &["여행 취소", "이 작업은 되돌릴 수 없습니다."],
                &["취소", "계속"],
                true,
            ),
            (
                &["Cancel trip", "This can't be undone."],
                &["Cancel", "Continue"],
                true,
            ),
            (
                &["삭제하면 되돌릴 수 없습니다."],
                &["취소", "Cancel"],
                false,
            ),
            (&["Deleting cannot be undone."], &["Cancel", "취소"], false),
            // The question alone does not say what goes on.
            (
                &["예약 취소", "정말 진행할까요?"],
                &["계속", "다음", "완료", "취소"],
                true,
            ),
            (
                &["Cancel booking", "Are you sure?"],
                &["Continue", "Next", "Done", "Cancel"],
                true,
            ),
            (
                &["여행 취소", "정말 진행할까요?"],
                &["계속", "다음", "완료"],
                true,
            ),
            (
                &["Cancel trip", "Are you sure?"],
                &["Continue", "Next", "Done"],
                true,
            ),
            (
                &["알림", "정말 진행할까요?"],
                &["계속", "다음", "완료", "취소"],
                false,
            ),
            (
                &["Alerts", "Are you sure?"],
                &["Continue", "Next", "Done", "Cancel"],
                false,
            ),
            (&["채팅방에서 나갈까요?"], &["계속", "다음", "완료"], true),
            (&["Leave the chat?"], &["Continue", "Next", "Done"], true),
            (&["채팅방에서 나갈까요?"], &["취소", "아니요"], false),
            (&["Leave the chat?"], &["Cancel", "No"], false),
            (&["메시지를 보낼까요"], &["계속"], true),
            (&["사진을 모두 지웁니다."], &["다음"], true),
            // Who does not keep it ends it.
            (
                &["구독을 유지할까요?"],
                &["아니요", "유지 안 함", "유지하지 않기", "No"],
                true,
            ),
            (
                &["Keep your subscription?"],
                &["No", "No, thanks", "Don't Keep", "Don’t Keep", "아니요"],
                true,
            ),
            (&["요금제 유지", "계속할까요?"], &["아니요"], true),
            (&["Keep your plan", "Is that right?"], &["No"], true),
            (&["구독을 취소할까요?"], &["아니요"], false),
            (&["Cancel your subscription?"], &["No", "Notes"], false),
        ];
        for (texts, names, stops) in pages {
            for name in names {
                let all = [&[*name], texts].concat();
                let is_risk =
                    asks_on(name, &all, texts) || ends_what_is_asked(name, &all, texts).is_some();
                assert_eq!(is_risk, stops, "{name}: {texts:?}");
            }
        }
    }

    #[test]
    fn only_keys_that_send_nothing_are_known_as_such() {
        for name in [
            "a", "ㅁ", "7", ".", "space", "shift", "123", "숫자", "Search", "검색",
        ] {
            assert!(!key_submits(name), "{name}");
        }
        let others = [
            "Next",
            "Done",
            "Emergency",
            "완료",
            "Return 키",
            "다음 키보드",
            "이모지",
            "받아쓰기",
        ];
        for name in SUBMITS.into_iter().chain(others) {
            assert!(key_submits(name), "{name}");
        }
        assert!(is_like_submit("Go") && is_like_submit("보내기"));
        assert!(!is_like_submit("Search") && !is_like_submit("Google"));
    }

    #[test]
    fn action_labels_are_distinct_from_similar_names() {
        for name in [
            "예매하기",
            "팔기",
            "해약하기",
            "대여하기",
            "참여하기",
            "Exchange",
            "Unfriend",
            "Comment",
            "Enviar",
            "Kaufen",
        ] {
            assert_eq!(asks(name), Asks::Always, "{name}");
        }
        for name in [
            "예매 내역",
            "대여 목록",
            "참여자",
            "해약 안내",
            "Exchanges",
            "Unfriendly",
            "Comments",
            "Commentary",
            "Reenviar",
            "Einkaufen",
        ] {
            assert_eq!(asks(name), Asks::Never, "{name}");
        }
    }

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
            "Cancel subscription",
            "Cancel my order",
            "Close account",
            "Start free trial",
            "Rent",
            "Charge",
            "Go live",
            "Trust",
            "받기",
            "무료 체험 시작",
            "환전",
            "덮어쓰기",
            "확정",
            "신뢰",
            "삭 제",
            "회원탈퇴",
            "바로구매",
            "정기결제해지",
            "약정해지하기",
            "구독해지는",
            "계약해지고",
            "멤버십해지는",
            "정기결제해지기",
            "로그인",
            "Login",
            "Log in",
            "Continue with Apple",
            "Apple로 계속하기",
            "Google 계정으로 계속",
            "카카오로 계속하기",
            "카카오로계속하기",
            "네이버 계속하기",
            "카카오로 시작하기",
            "이메일로 계속하기",
            "Emergency",
            "Emergency Call",
            "SOS",
            "긴급 통화",
            "119",
            "112",
            "911",
            "119 연결",
            "FaceTime",
            "카카오페이",
            "네이버 페이",
            "Pay",
            "Bet",
            "Swap",
            "Swap tokens",
            "Call 911",
            "112 신고",
            "긴급",
            "긴급 연락",
            "긴급 119",
            "119 구급대",
            "Text 911",
            "112에 문자",
            "Manage subscription",
            "My Membership",
            "멤버십",
            "Power off",
            "전원 끄기",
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
            "정보 내역",
            "페이지 우측",
            "더 편해지는 방법",
            "따뜻해지고",
            "안전해지기",
            "Blog",
            "시작하기",
            "Google",
            "Parent",
            "Live",
            "페이지",
            "스페이스",
            "사진 119개",
            "Page 119",
            "Chapter 112",
            "Room 911",
            "Swap camera",
            "긴급 뉴스",
            "마이페이",
            "블로그페이",
            "Better",
            "Alphabet",
            "Swift",
            "Power",
            "Sosa",
        ] {
            assert_eq!(asks(name), Asks::Never, "{name}");
        }
    }

    #[test]
    fn risky_actions_have_the_same_scope_in_english_and_korean() {
        for (english, korean) in [
            ("Sell", "판매"),
            ("Withdraw", "인출"),
            ("Upload", "업로드"),
            ("Upgrade", "업그레이드"),
            ("Restore", "복원"),
            ("Forward", "전달"),
            ("Retweet", "리트윗"),
        ] {
            for label in [
                english.to_owned(),
                korean.to_owned(),
                format!("{korean}하기"),
            ] {
                assert_eq!(asks(&label), Asks::Always, "{label}");
                assert!(is_risky(&format!("{label}?")), "{label}");
                assert_eq!(is_risky(&label), english == "Withdraw", "{label}");
            }
        }
        for label in ["메시지 전달", "메시지전달", "이전달 내역 전달하기"] {
            assert_eq!(asks(label), Asks::Always, "{label}");
        }
        // Neither a date nor parts of adjacent words should count as an action.
        for label in [
            "칠판 매뉴얼",
            "개인 출석",
            "이전 달",
            "이전달",
            "이전달 보기",
            "작업 로드",
            "반복 원리",
            "Download",
            "Preview",
        ] {
            assert_eq!(asks(label), Asks::Never, "{label}");
            assert!(!is_risky(label), "{label}");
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
            "Cancel your order?",
            "주문을 확정할까요?",
            "구독을 시작할까요?",
            "Share it with everyone？",
            "Your card will be charged",
            "Cancel your Premium subscription",
            "Cancel this table reservation",
            "카드로 청구됩니다",
            "영구적으로 사라집니다",
            "복구할 수 없습니다",
            "취소할 수 없는 작업",
            "멤버십 취소",
            "End your membership",
            "모든 설정을 재설정합니다",
            "초기화",
            "Reset all settings",
            "Factory reset",
            "계약 체결",
            "서명",
            "Sign the agreement",
            "This can not be reversed",
            "This can’t be reversed",
            "This cannot be reversed",
            "사진이 사라집니다",
            "Confirm your order",
            "Place your bid",
            "대출 신청",
            "구독해지는",
            "파일을 덮어씁니다. 덮어쓸 파일",
            "매달 자동 갱신",
            "This is permanent",
            "This action is irreversible",
            "You can't undo this",
            "You can’t undo this",
            "Renews every month",
            "5천원",
            "10만 원",
            "3만 5천원",
            "10달러",
            "10,000 KRW",
            "USD 10.00",
            "10 dollars",
            "削除しますか",
            "Удалить",
            "Löschen",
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
            "정보 내역",
            "더 편해지는",
            "Cancel",
            "They won 10 games",
            "로그인",
            "Log in",
            "Continue with Apple",
            "카카오로 계속하기",
            "따뜻해지고",
            "5천 명",
            "원 5개",
            "Family 👨‍👩‍👧 🇰🇷 🅰 ★ → ✓",
            "3 ½ ™ ①",
            "Undo",
            "Choose a color?",
            "example.com/login?page=2",
        ] {
            assert!(!is_risky(text), "{text}");
        }
        // Otherwise the two lists differ.
        let pairs = NEAR_PAIRS.map(|pair| pair.join(" "));
        let near = NEAR.iter().chain(&NEAR_KOREAN).copied();
        for text in near.chain(pairs.iter().map(String::as_str)) {
            assert!(is_risky(text), "{text}");
            assert_eq!(asks(text), Asks::Always, "{text}");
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
        // The script alone cannot distinguish these Spanish labels.
        assert!(!is_foreign("Enviar") && !is_foreign("Guardar"));
        assert_eq!(asks("Enviar"), Asks::Always);
        assert_eq!(asks("Guardar"), Asks::Never);
    }

    #[test]
    fn financial_and_booking_actions_require_confirmation() {
        for name in [
            "예매",
            "대여",
            "투자하기",
            "계약하기",
            "호출하기",
            "Invest",
            "Cash Out",
        ] {
            assert_eq!(asks(name), Asks::Always, "{name}");
        }
    }

    #[test]
    fn oversized_labels_are_risky_even_without_a_keyword() {
        let label = (0..32_000)
            .map(|i| format!("a{i}x"))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(is_risky(&label));
        assert_eq!(asks(&label), Asks::Always);
    }
}
