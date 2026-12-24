//! A short list of what can be tapped, so that somebody can answer with a number.
//!
//! A number alone never decides about anything that is hard to undo. Which names those
//! are cannot be known for sure, so this leaves out too much rather than too little.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use super::{Kind, Named, Unclear, find, visible, written};
use crate::control::tree::{self, Element, Tree};

/// More is no short list.
const MOST: usize = 12;
/// Letters of a name that are shown. It is tapped by the whole name all the same.
const SHOWN: usize = 40;

/// Sending, paying, deleting, signing in, settings, and whatever says yes to them.
/// Parts of words in Korean, whole words in English.
const KOREAN: [&str; 58] = [
    "보내",
    "전송",
    "발송",
    "송금",
    "이체",
    "입금",
    "출금",
    "충전",
    "결제",
    "구매",
    "구입",
    "주문",
    "예약",
    "신청",
    "구독",
    "해지",
    "취소",
    "삭제",
    "지우",
    "비우",
    "제거",
    "초기화",
    "재설정",
    "차단",
    "신고",
    "탈퇴",
    "로그인",
    "로그아웃",
    "가입",
    "인증",
    "암호",
    "비밀번호",
    "설정",
    "변경",
    "저장",
    "적용",
    "올리",
    "게시",
    "등록",
    "공유",
    "답글",
    "댓글",
    "전화",
    "통화",
    "확인",
    "예",
    "네",
    "승인",
    "수락",
    "동의",
    "허용",
    "계속",
    "완료",
    "제출",
    "진행",
    "켜기",
    "끄기",
    "설치",
];
const ENGLISH: [&str; 75] = [
    "send",
    "submit",
    "post",
    "publish",
    "share",
    "upload",
    "pay",
    "buy",
    "purchase",
    "order",
    "checkout",
    "transfer",
    "deposit",
    "withdraw",
    "donate",
    "tip",
    "book",
    "reserve",
    "subscribe",
    "unsubscribe",
    "delete",
    "remove",
    "erase",
    "clear",
    "discard",
    "trash",
    "empty",
    "reset",
    "restore",
    "block",
    "report",
    "leave",
    "cancel",
    "deactivate",
    "close",
    "sign",
    "signin",
    "signup",
    "signout",
    "log",
    "login",
    "logout",
    "join",
    "register",
    "verify",
    "password",
    "passcode",
    "account",
    "settings",
    "preferences",
    "change",
    "save",
    "apply",
    "turn",
    "enable",
    "disable",
    "install",
    "uninstall",
    "update",
    "call",
    "dial",
    "accept",
    "agree",
    "allow",
    "approve",
    "authorize",
    "confirm",
    "continue",
    "proceed",
    "ok",
    "okay",
    "yes",
    "done",
    "return",
    "go",
];
const SETTINGS: &str = "com.apple.Preferences";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct List {
    /// The number of the reading, which a pick has to name.
    pub screen: String,
    pub items: Vec<Item>,
    /// How many more can be tapped.
    pub more: usize,
}

/// One that can be tapped. The name comes from the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Begins at 1, because 0 is none of them.
    pub number: usize,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub name: String,
    /// The middle in points, when another one has the same name.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub at: Option<(f64, f64)>,
    /// A number is not enough for this one.
    pub needs_name: bool,
}

/// The best for `goal` first, and otherwise in the order of the screen. The second part
/// has what each number means.
pub fn choices(tree: &Tree, goal: &str) -> Result<(List, Vec<Named>), Unclear> {
    find::check(tree)?;
    let is_settings = tree.app.bundle_id.as_deref() == Some(SETTINGS);
    let mut found: Vec<&Element> = tree
        .elements
        .iter()
        .filter(|e| takes_taps(e) && tree.point_of(e).is_ok())
        .collect();
    found.sort_by_key(|e| Reverse(fit(name_of(e), goal)));
    let more = found.len().saturating_sub(MOST);
    found.truncate(MOST);
    let named: Vec<Named> = found.iter().map(|e| Named::of(tree, e)).collect();
    let items = found.iter().zip(&named).zip(1..);
    let items = items.map(|((e, named), number)| Item {
        number,
        kind: e.kind.into(),
        name: short(name_of(e)),
        at: e.tap.filter(|_| named.number.is_some()).map(|p| (p.x, p.y)),
        needs_name: is_settings || e.kind == tree::Kind::Switch || !is_harmless(name_of(e)),
    });
    let list = List {
        screen: tree.screen_id.clone(),
        items: items.collect(),
        more,
    };
    Ok((list, named))
}

impl List {
    /// One line for each.
    pub fn text(&self) -> String {
        let mut out = format!("{}\nscreen {}\n", super::NOTE, self.screen);
        for item in &self.items {
            out += &format!("{}", item.number);
            if item.needs_name {
                out.push('!');
            }
            if item.kind != Kind::Button {
                let kind = serde_json::to_value(item.kind).unwrap_or_default();
                out += &format!(" {}", kind.as_str().unwrap_or("unknown"));
            }
            out += &format!(" \"{}\"", item.name);
            if let Some((x, y)) = item.at {
                out += &format!(" @{x:.0},{y:.0}");
            }
            out.push('\n');
        }
        out += "0 none of these\n";
        if self.more > 0 {
            out += &format!("({} more in `ohand screen`)\n", self.more);
        }
        if self.items.iter().any(|item| item.needs_name) {
            out += "(! a number is not enough: ask the owner, then use `ohand tap --name`)\n";
        }
        out
    }
}

fn name_of(element: &Element) -> &str {
    element.name.as_deref().unwrap_or_default()
}

/// A password is up to the owner, and what has no name cannot be chosen by it.
fn takes_taps(element: &Element) -> bool {
    use tree::Kind::{Button, Key, Link, SearchField, Switch, TextField};
    matches!(
        element.kind,
        Button | Key | Link | SearchField | Switch | TextField
    ) && !name_of(element).trim().is_empty()
}

/// Whether nothing in this name speaks against tapping it. A name in another script
/// cannot be judged.
fn is_harmless(name: &str) -> bool {
    let name = name.to_lowercase();
    let is_known = |c: char| !c.is_alphabetic() || c.is_ascii() || ('가'..='힣').contains(&c);
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    name.chars().all(is_known)
        && name.chars().any(char::is_alphanumeric)
        && !KOREAN.iter().any(|part| name.contains(part))
        && !words.any(|word| ENGLISH.contains(&word))
}

/// How many words of the name and the goal are the same. Korean adds endings to words,
/// so a part is enough.
fn fit(name: &str, goal: &str) -> usize {
    let (name, goal) = (name.to_lowercase(), goal.to_lowercase());
    let words = |text: &str| -> Vec<String> {
        let words = text.split(|c: char| !c.is_alphanumeric());
        words.filter(|w| !w.is_empty()).map(Into::into).collect()
    };
    let is_same = |a: &str, b: &str| {
        a == b || (!a.is_ascii() && a.chars().count() > 1 && (b.contains(a) || a.contains(b)))
    };
    let goal = words(&goal);
    let fits = |word: &&String| goal.iter().any(|wanted| is_same(word, wanted));
    words(&name).iter().filter(fits).count()
}

fn short(name: &str) -> String {
    let start: String = name.chars().take(SHOWN).collect();
    let start = written(&start);
    if name.chars().count() > SHOWN {
        return visible(&format!("{start}…"));
    }
    start
}
