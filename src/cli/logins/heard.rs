//! What the owner reads and answers for `ohand vault`. Every line is a sentence of its own,
//! because it may be read aloud. Agents and scripts get the English ones.

use crate::cli::setup::words::Language::{self, English, Korean};

/// An agent, as the owner hears of it.
pub(super) struct Whose {
    pub(super) id: String,
    /// `None` when it is not connected any more. Any app can choose any name.
    pub(super) name: Option<String>,
}

impl Whose {
    fn told(&self, language: Language) -> String {
        let id = &self.id;
        match (language, &self.name) {
            (English, Some(name)) => format!("the agent {name} with the ID {id}"),
            (English, None) => {
                format!("an agent that is not connected any more, with the ID {id}")
            }
            (Korean, Some(name)) => format!("{name} 에이전트(ID {id})"),
            (Korean, None) => format!("지금은 연결되어 있지 않은 에이전트(ID {id})"),
        }
    }
}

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
    /// The only one that may use it. `None` is for the commands.
    pub(super) agent: Option<Whose>,
    /// The app that this name was allowed for until now, and who had it.
    pub(super) before: Option<(&'a str, Option<Whose>)>,
    /// Other names of the item, which need not wait any more either.
    pub(super) unlocks: &'a [String],
    /// Every other name of the item. They have the one try together.
    pub(super) shares: &'a [String],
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
                self.who_may(language),
                "Allow this only for an app that always logs in to the same service. If the \
                 server can be chosen in the app, the password could go to another one."
                    .into(),
                self.who_sees(language).into(),
                format!("ohand gets it with {program}, and with no other program."),
            ],
            Korean => vec![
                "ohand가 1Password의 비밀번호 하나를 앱 하나에 입력하도록 허락하는 질문입니다."
                    .into(),
                format!("항목 이름은 {title}입니다."),
                format!("보관함 이름은 {vault}입니다."),
                self.for_sites(language),
                format!("앱은 {app}입니다."),
                self.who_may(language),
                "언제나 같은 서비스에 로그인하는 앱에만 허락하세요. 앱에서 서버를 고를 수 있으면 \
                 비밀번호가 다른 서버로 갈 수 있습니다."
                    .into(),
                self.who_sees(language).into(),
                format!("비밀번호는 {program} 프로그램으로만 가져옵니다."),
            ],
        };
        if let Some((before, whose)) = &self.before {
            let whose = whose.as_ref().map(|whose| whose.told(language));
            lines.push(match language {
                English => format!(
                    "This replaces what you allowed as {name} before, for {before} and {}.",
                    whose.unwrap_or_else(|| "the commands on this computer".into())
                ),
                Korean => format!(
                    "전에 {name} 이름으로 허락한 것은 이것으로 바뀝니다. 그때의 앱은 {before}입니다. \
                     그때 허락받은 쪽은 {}입니다.",
                    whose.unwrap_or_else(|| "이 컴퓨터의 명령".into())
                ),
            });
        }
        if !self.shares.is_empty() {
            let others = match language {
                English => self.shares.join(" and "),
                Korean => self.shares.join(", "),
            };
            lines.push(match language {
                English => format!(
                    "The same login is also allowed as {others}. They have one try together, so \
                     whoever uses one can notice that another was used."
                ),
                Korean => format!(
                    "같은 항목을 허락한 다른 이름이 있습니다. 그 이름은 {others}입니다. 입력할 기회를 \
                     함께 쓰므로, 한쪽을 쓰면 다른 쪽에서도 알 수 있습니다."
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

    fn who_may(&self, language: Language) -> String {
        match (language, &self.agent) {
            (English, None) => "From now on, everyone who can run ohand here may have it typed \
                                there, without another question. Agents that are connected to \
                                `ohand serve` may not."
                .into(),
            (English, Some(agent)) => format!(
                "From now on, {} may have it typed there, without another question, for as long as \
                 it stays connected. It chose its name itself, so compare the ID.",
                agent.told(language)
            ),
            (Korean, None) => "허락하면 이 컴퓨터에서 ohand를 실행할 수 있는 사람과 에이전트는 \
                               누구나, 다시 묻지 않고 그 앱에 비밀번호를 입력하게 할 수 있습니다. \
                               `ohand serve`에 연결한 에이전트는 할 수 없습니다."
                .into(),
            (Korean, Some(agent)) => format!(
                "허락하면 {}만, 연결되어 있는 동안 다시 묻지 않고 그 앱에 비밀번호를 입력하게 할 수 \
                 있습니다. 이름은 에이전트가 스스로 정한 것이니 ID를 비교하세요.",
                agent.told(language)
            ),
        }
    }

    /// What the app shows after the login.
    fn who_sees(&self, language: Language) -> &'static str {
        match (language, self.agent.is_some()) {
            (English, true) => {
                "The password can show on the iPhone afterwards, and this agent can see it. Other \
                 agents of `ohand serve` cannot use this app after the login, until you allow that \
                 with `ohand vault share`. The page of `ohand view` and the commands on this \
                 computer show it as before."
            }
            (English, false) => {
                "The password can show on the iPhone afterwards, and whoever can run ohand here \
                 can see it. Agents of `ohand serve` cannot use this app after the login, until you \
                 allow that with `ohand vault share`."
            }
            (Korean, true) => {
                "입력한 뒤에는 아이폰 화면에 비밀번호가 보일 수 있고, 이 에이전트는 그것을 볼 수 \
                 있습니다. `ohand serve`에 연결한 다른 에이전트는 `ohand vault share` 명령으로 \
                 허락할 때까지 로그인한 앱을 쓸 수 없습니다. `ohand view` 페이지와 이 컴퓨터의 \
                 명령에는 전처럼 보입니다."
            }
            (Korean, false) => {
                "입력한 뒤에는 아이폰 화면에 비밀번호가 보일 수 있고, 이 컴퓨터에서 ohand를 실행할 \
                 수 있으면 누구나 그것을 볼 수 있습니다. `ohand serve`에 연결한 에이전트는 `ohand \
                 vault share` 명령으로 허락할 때까지 로그인한 앱을 쓸 수 없습니다."
            }
        }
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

pub(super) fn allowed_for_agent(name: &str, app: &str, language: Language) -> String {
    match language {
        English => format!(
            "Allowed. The agent has a tool for it once it lists its tools again, and types {name} \
             into {app} with it. Take it back with `ohand vault remove`."
        ),
        Korean => format!(
            "허락했습니다. 에이전트가 도구 목록을 다시 읽으면 {name} 항목의 비밀번호를 {app} 앱에 \
             입력할 수 있습니다.\n허락을 거두려면 `ohand vault remove` 명령을 실행하세요."
        ),
    }
}

/// While the question was open.
pub(super) fn changed(language: Language) -> &'static str {
    match language {
        English => "the agent was connected again meanwhile, so nothing was allowed",
        Korean => "그사이 에이전트가 새로 연결되어 아무것도 허락하지 않았습니다.",
    }
}

/// While the question of [`share`] was open.
pub(super) fn share_changed(language: Language) -> &'static str {
    match language {
        English => {
            "the last login to this app is another one now, so nothing changed. Run `ohand vault \
             share` again"
        }
        Korean => {
            "그사이 이 앱의 마지막 로그인이 바뀌어 그대로 두었습니다. `ohand vault share`를 다시 \
             실행하세요."
        }
    }
}

pub(super) fn declined(language: Language) -> &'static str {
    match language {
        English => "nothing was allowed",
        Korean => "아무것도 허락하지 않았습니다.",
    }
}

/// One name with its app.
pub(super) fn listed(name: &str, app: &str, whose: Option<&Whose>, language: Language) -> String {
    let whose = whose.map(|whose| whose.told(language));
    let gap = crate::plain::gap();
    match (language, whose) {
        (English, None) => format!("{name}{gap}{app}"),
        (English, Some(whose)) => format!("{name}{gap}{app}{gap}only for {whose}"),
        (Korean, None) => format!("{name} 항목의 비밀번호는 {app} 앱에 입력할 수 있습니다."),
        (Korean, Some(whose)) => {
            format!("{name} 항목의 비밀번호는 {whose}만 {app} 앱에 입력할 수 있습니다.")
        }
    }
}

/// An app that not every agent may see after a login.
pub(super) fn closed(app: &str, by: Option<&Whose>, language: Language) -> String {
    let by = by.map(|by| by.told(language));
    match (language, by) {
        (English, None) => format!("After a login, no agent of `ohand serve` can use {app}."),
        (English, Some(by)) => {
            format!("After a login, {by} is the only agent of `ohand serve` that can use {app}.")
        }
        (Korean, None) => {
            format!("로그인한 뒤라서 `ohand serve`에 연결한 에이전트는 {app} 앱을 쓸 수 없습니다.")
        }
        (Korean, Some(by)) => format!(
            "로그인한 뒤라서 `ohand serve`에 연결한 에이전트 중에는 {by}만 {app} 앱을 쓸 수 있습니다."
        ),
    }
}

/// After the login of a command.
pub(super) fn after(app: &str, language: Language) -> String {
    match language {
        English => format!(
            "Agents of `ohand serve` cannot use this app now. To let them use it again, the owner runs \
             `ohand vault share {app}`."
        ),
        Korean => format!(
            "이제 `ohand serve`에 연결한 에이전트는 이 앱을 쓸 수 없습니다. 다시 쓰게 하려면 `ohand vault \
             share {app}` 명령을 직접 실행하세요."
        ),
    }
}

pub(super) fn share(app: &str, by: Option<&Whose>, language: Language) -> String {
    let now = closed(app, by, language);
    match language {
        English => format!(
            "{now}\nThis lets every agent use it again that may see the screen. It can still show the \
             password or the account.\nTo allow it, type yes: "
        ),
        Korean => format!(
            "{now}\n허락하면 화면을 볼 수 있는 에이전트는 모두 다시 쓸 수 있습니다. 화면에 아직 \
             비밀번호나 계정이 보일 수 있습니다.\n허락하려면 영어로 yes를 입력하고 Return 키를 \
             누르세요. "
        ),
    }
}

pub(super) fn shared(language: Language) -> &'static str {
    match language {
        English => "Every agent that may see the screen can use it again, until the next login.",
        Korean => {
            "이제 화면을 볼 수 있는 에이전트는 모두 다음 로그인 전까지 그 앱을 쓸 수 있습니다."
        }
    }
}

pub(super) fn not_shared(language: Language) -> &'static str {
    match language {
        English => "nothing was changed",
        Korean => "아무것도 바꾸지 않았습니다.",
    }
}

pub(super) fn not_closed(language: Language) -> &'static str {
    match language {
        English => {
            "no login keeps agents out of an app with this bundle ID; `ohand vault list` lists them"
        }
        Korean => {
            "로그인 때문에 에이전트가 쓸 수 없는 앱 중에 이 번들 ID는 없습니다. `ohand vault list` \
             명령으로 볼 수 있습니다."
        }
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
        let whose = |is_connected: bool| Whose {
            id: "a1b2c3d4".into(),
            name: is_connected.then(|| "Helper".into()),
        };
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
                    agent: (count > 0).then(|| whose(count > 1)),
                    before: (count > 0)
                        .then(|| ("com.example.old", (count > 1).then(|| whose(false)))),
                    unlocks: &others[..count / 2],
                    shares: &others[..count / 2],
                };
                let question = asked.question(l);
                assert!(question.contains("yes") && question.ends_with(' '));
                all.push(question);
            }
            all.push(allowed("Mine", "com.example.shop", l));
            all.push(allowed_for_agent("Mine", "com.example.shop", l));
            all.extend([none_listed(l), removed(l), shared(l)].map(String::from));
            all.push(after("com.example.shop", l));
            for by in [None, Some(whose(true)), Some(whose(false))] {
                all.push(closed("com.example.shop", by.as_ref(), l));
                all.push(share("com.example.shop", by.as_ref(), l));
            }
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
            "Helper",
            "a1b2c3d4",
            "`ohand login`",
            "`ohand vault remove`",
            "`ohand vault share`",
            "`ohand serve`",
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
            listed("Shop", "com.example.shop", None, Korean),
            listed("Shop", "com.example.shop", Some(&whose(true)), Korean),
            declined(Korean).into(),
            changed(Korean).into(),
            not_there(Korean).into(),
            not_closed(Korean).into(),
            not_shared(Korean).into(),
        ] {
            assert!(korean.ends_with('.'), "{korean}");
        }
    }
}
