//! What the owner reads and answers for `ohand vault`. Every line is a sentence of its own,
//! because it may be read aloud. Agents and scripts get the English ones.

use crate::cli::setup::words::Language::{self, English, Korean};

/// What the owner is asked to allow. Nothing in it writes lines of its own.
pub(super) struct Asked<'a> {
    /// How the vault calls it.
    pub(super) title: &'a str,
    pub(super) vault: &'a str,
    /// Only the names of its sites.
    pub(super) sites: &'a [String],
    pub(super) app: &'a str,
    pub(super) program: &'a str,
    /// What the owner calls it.
    pub(super) name: &'a str,
    /// The app that this name was allowed for until now.
    pub(super) before: Option<&'a str>,
    /// Other names of the item, which need not wait any more either.
    pub(super) unlocks: &'a [String],
}

impl Asked<'_> {
    pub(super) fn question(&self, language: Language) -> String {
        let Self {
            title,
            vault,
            app,
            program,
            name,
            ..
        } = self;
        let mut lines = match language {
            English => vec![
                "This lets ohand type one password from 1Password into one app.".into(),
                format!("The entry is {title}, in the vault {vault}."),
                self.for_sites(language),
                format!("The app is {app}."),
                "From now on, everyone who can run ohand here may have it typed there, without \
                 another question."
                    .into(),
                "The password can show on the iPhone afterwards. Then every agent that may see \
                 the screen can see it too."
                    .into(),
                format!("ohand gets it with {program}, and with no other program."),
            ],
            Korean => vec![
                "ohand가 1Password의 비밀번호 하나를 앱 하나에 입력하도록 허락하는 질문입니다."
                    .into(),
                format!("항목 이름은 {title}입니다."),
                format!("보관함 이름은 {vault}입니다."),
                self.for_sites(language),
                format!("앱은 {app}입니다."),
                "허락하면 이 컴퓨터에서 ohand를 실행할 수 있는 사람과 에이전트는 누구나, 다시 묻지 \
                 않고 그 앱에 비밀번호를 입력하게 할 수 있습니다."
                    .into(),
                "입력한 뒤에는 아이폰 화면에 비밀번호가 보일 수 있습니다. 그러면 화면을 볼 수 있는 \
                 에이전트는 모두 비밀번호를 볼 수 있습니다."
                    .into(),
                format!("비밀번호는 {program} 프로그램으로만 가져옵니다."),
            ],
        };
        if let Some(before) = self.before {
            lines.push(match language {
                English => format!("This replaces what you allowed as {name} before, for {before}."),
                Korean => format!(
                    "전에 {name} 이름으로 허락한 것은 이것으로 바뀝니다. 그때의 앱은 {before}입니다."
                ),
            });
        }
        if !self.unlocks.is_empty() {
            lines.push(match language {
                English => format!(
                    "This is the same login as {}, which can then be typed again at once too.",
                    self.unlocks.join(" and ")
                ),
                Korean => format!(
                    "같은 항목을 다른 이름으로도 허락했습니다. 그 이름은 {}입니다. 지금 허락하면 그 \
                     이름으로도 기다리지 않고 다시 입력할 수 있습니다.",
                    self.unlocks.join(", ")
                ),
            });
        }
        lines.push(match language {
            English => "To allow it, type yes: ".into(),
            Korean => "허락하려면 영어로 yes를 입력하고 Return 키를 누르세요. ".into(),
        });
        lines.join("\n")
    }

    /// So that the owner notices the wrong one.
    fn for_sites(&self, language: Language) -> String {
        const MOST: usize = 3;
        let shown = self.sites.iter().take(MOST).cloned();
        let shown = shown.collect::<Vec<_>>().join(", ");
        let more = self.sites.len().saturating_sub(MOST);
        match (language, self.sites.len()) {
            (English, 0) => "It has no site.".into(),
            (English, 1..=MOST) => format!("It is for {shown}."),
            (English, _) => format!("It is for {shown} and {more} more."),
            (Korean, 0) => "이 항목에는 사이트가 적혀 있지 않습니다.".into(),
            (Korean, 1..=MOST) => format!("사이트는 {shown}입니다."),
            (Korean, _) => format!("사이트는 {shown}입니다. 그 밖에 {more}개가 더 있습니다."),
        }
    }
}

pub(super) fn allowed(name: &str, app: &str, language: Language) -> String {
    match language {
        English => format!(
            "Allowed. `ohand login` types {name} into {app}. Take it back with `ohand vault remove`."
        ),
        Korean => format!(
            "허락했습니다. 이제 `ohand login` 명령으로 {name} 항목의 비밀번호를 {app} 앱에 입력할 수 \
             있습니다.\n허락을 거두려면 `ohand vault remove` 명령을 실행하세요."
        ),
    }
}

pub(super) fn declined(language: Language) -> &'static str {
    match language {
        English => "nothing was allowed",
        Korean => "아무것도 허락하지 않았습니다.",
    }
}

/// One name with its app.
pub(super) fn listed(name: &str, app: &str, language: Language) -> String {
    match language {
        English => format!("{name}{}{app}", crate::plain::gap()),
        Korean => format!("{name} 항목의 비밀번호는 {app} 앱에 입력할 수 있습니다."),
    }
}

pub(super) fn none_listed(language: Language) -> &'static str {
    match language {
        English => "No entry is allowed.",
        Korean => "허락한 항목이 없습니다.",
    }
}

pub(super) fn removed(language: Language) -> &'static str {
    match language {
        English => "It is not allowed any more.",
        Korean => "허락을 거두었습니다. 이제 이 항목의 비밀번호를 입력할 수 없습니다.",
    }
}

pub(super) fn not_there(language: Language) -> &'static str {
    match language {
        English => "no entry with this name is allowed; `ohand vault list` lists them",
        Korean => {
            "이 이름으로 허락한 항목이 없습니다. `ohand vault list` 명령으로 허락한 항목을 볼 수 \
             있습니다."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_is_a_sentence_and_the_korean_says_the_same() {
        let sites = [
            "one.example",
            "two.example",
            "three.example",
            "four.example",
        ];
        let sites = sites.map(String::from);
        let others = ["Work".to_owned(), "Home".to_owned()];
        let all = |l: Language| {
            let mut all = Vec::new();
            for count in [0, 1, 4] {
                let asked = Asked {
                    title: "Shop",
                    vault: "Private",
                    sites: &sites[..count],
                    app: "com.example.shop",
                    program: "/opt/pretend/op",
                    name: "Mine",
                    before: (count > 0).then_some("com.example.old"),
                    unlocks: &others[..count / 2],
                };
                let question = asked.question(l);
                assert!(question.contains("yes") && question.ends_with(' '));
                all.push(question);
            }
            all.push(allowed("Mine", "com.example.shop", l));
            all.extend([none_listed(l), removed(l)].map(String::from));
            all
        };
        let same = [
            "Shop",
            "Private",
            "one.example",
            "three.example",
            "four.example",
            "com.example.shop",
            "com.example.old",
            "/opt/pretend/op",
            "Mine",
            "Work",
            "Home",
            "`ohand login`",
            "`ohand vault remove`",
        ];
        for (english, korean) in all(English).iter().zip(all(Korean)) {
            for part in same {
                assert_eq!(
                    english.contains(part),
                    korean.contains(part),
                    "{part}: {korean}"
                );
            }
            let korean_lines = korean.trim().lines();
            for line in english
                .trim()
                .trim_end_matches("yes:")
                .lines()
                .chain(korean_lines)
            {
                let is_prompt = line.starts_with("To allow it, type");
                assert!(line.ends_with('.') || is_prompt, "{line}");
            }
        }
        for korean in [
            listed("Shop", "com.example.shop", Korean),
            declined(Korean).into(),
            not_there(Korean).into(),
        ] {
            assert!(korean.ends_with('.'), "{korean}");
        }
    }
}
