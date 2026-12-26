//! What `ohand serve` says about itself in its window: what to do first, and the
//! addresses last, because they are long to hear.

use crate::{
    aloud,
    cli::{
        setup::words::{
            Language::{self, English, Korean},
            Words,
        },
        terminal::Terminal,
    },
};

/// Says it in the language of this computer. A log and other programs get English.
pub(super) fn say(words: &Words) {
    aloud::warn(words.clone(), || Terminal::of_a_command().say(words));
}

/// The same for a warning that has `english` words of its own.
pub(super) fn warning(words: &Words, english: &str) {
    let terminal = Terminal::of_a_command();
    match terminal.language() {
        English => complain!("warning: {english}"),
        Korean => complain!("주의: {}", terminal.text(words)),
    }
}

pub(super) fn language() -> Language {
    Terminal::of_a_command().language()
}

pub(super) fn other_iphone(left_out: usize, language: Language) -> String {
    match language {
        English => format!(
            "This is another iPhone than before. The {left_out} connected with the other one \
             need a new invitation for this one."
        ),
        Korean => format!(
            "전과 다른 아이폰입니다. 전의 아이폰에 연결한 에이전트 {left_out}개는 새로 초대해야 \
             합니다."
        ),
    }
}

pub(super) fn adopted(count: usize, language: Language) -> String {
    match language {
        English => format!(
            "ohand did not note for which iPhone {count} connected agents are, so they count for \
             this one. If they are for another one, run `ohand disconnect --all`."
        ),
        Korean => format!(
            "연결된 에이전트 {count}개가 어느 아이폰을 쓰는지 기록이 없어서, 이 아이폰을 쓰게 \
             했습니다. 다른 아이폰을 쓰던 에이전트라면 `ohand disconnect --all` 명령을 실행하세요."
        ),
    }
}

pub(super) struct Start<'a> {
    /// For agents.
    pub address: &'a str,
    /// For the shortcut on the iPhone, if there is one.
    pub shortcut: Option<&'a str>,
    /// Whether the shortcut that asks by voice can reach the server.
    pub has_voice: bool,
    /// Whether `ohand view` works.
    pub has_view: bool,
    /// The owner has control.
    pub is_taken: bool,
}

impl Start<'_> {
    pub fn text(&self, language: Language) -> String {
        let mut lines: Vec<String> = Vec::new();
        let mut add = |english: &str, korean: &str| {
            lines.push(match language {
                English => english.into(),
                Korean => korean.into(),
            });
        };
        add(
            "The server of ohand runs. Only Tailscale reaches it.",
            "ohand 서버가 켜졌습니다. Tailscale로만 연결할 수 있습니다.",
        );
        if self.is_taken {
            add(
                "You have control, so ohand does not connect to the iPhone yet. To return control \
                 to the agents, run `ohand give`.",
                "아이폰을 되찾아 두셔서 아직 아이폰에 연결하지 않습니다. 에이전트가 다시 쓰게 \
                 하려면 `ohand give` 명령을 실행하세요.",
            );
        }
        add(
            "To let an agent in, run `ohand invite` in another terminal.",
            "에이전트를 초대하려면 다른 터미널에서 `ohand invite` 명령을 실행하세요.",
        );
        if self.has_view {
            add(
                "To see the iPhone and take control in a browser, run `ohand view`.",
                "브라우저에서 아이폰을 보거나 되찾으려면 `ohand view` 명령을 실행하세요.",
            );
        }
        add(
            "If your own agent shows you a number instead, run `ohand approve <number>`.",
            "내 에이전트가 초대 대신 숫자를 보여 주면 `ohand approve <숫자>` 명령을 실행하세요.",
        );
        if self.has_voice {
            add(
                "You can ask by voice with the shortcut on the iPhone. To end that, run `ohand ask off`.",
                "아이폰의 단축어에 말로 부탁할 수 있습니다. 끄려면 `ohand ask off` 명령을 실행하세요.",
            );
        }
        if let Some(address) = self.shortcut {
            add(
                &format!("The shortcut on the iPhone uses {address}"),
                &format!("아이폰의 단축어가 쓰는 주소: {address}"),
            );
        }
        add(
            &format!("The address for agents: {}", self.address),
            &format!("에이전트가 연결할 주소: {}", self.address),
        );
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_say_the_same_in_the_same_order() {
        let start = Start {
            address: "https://100.64.0.1:7717/mcp",
            shortcut: Some("https://100.64.0.1:7718/take"),
            has_voice: true,
            has_view: true,
            is_taken: true,
        };
        let parts = [
            "Tailscale",
            "`ohand give`",
            "`ohand invite`",
            "`ohand view`",
            "`ohand approve <",
            "`ohand ask off`",
            start.shortcut.unwrap(),
            start.address,
        ];
        for language in [English, Korean] {
            let text = start.text(language);
            let lines: Vec<_> = text.lines().collect();
            assert_eq!(lines.len(), parts.len(), "{text}");
            for (line, part) in lines.iter().zip(parts) {
                assert!(line.contains(part), "{part}: {line}");
            }
        }
        for text in [other_iphone(3, Korean), adopted(3, Korean)] {
            assert!(text.contains("3개"), "{text}");
        }
        let short = Start {
            shortcut: None,
            has_voice: false,
            has_view: false,
            is_taken: false,
            ..start
        };
        assert_eq!(short.text(Korean).lines().count(), 4);
    }
}
