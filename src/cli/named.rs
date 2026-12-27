//! The iPhone that `ohand use` is told by its name in Tailscale. Only its address is
//! saved, so a name that moves to another device later changes nothing.

use std::{net::IpAddr, path::Path};

use super::{
    question, saved,
    setup::{unnamed, words::Language},
    terminal::Terminal,
    way::{self, Iphone, Tailnet},
};
use crate::phone::{Error, Result};

/// Asks Tailscale on this computer only when it is a name.
pub fn find(iphone: &str) -> Result<IpAddr> {
    if let Ok(address) = iphone.parse() {
        return Ok(address);
    }
    if iphone.is_empty() || iphone.contains(['.', ':']) {
        return Err(Error::Invalid(
            "this is no IP address. A name in Tailscale is given without a dot, only the part \
             before the first one"
                .into(),
        ));
    }
    look_up(iphone)
}

#[tokio::main(flavor = "current_thread")]
async fn look_up(name: &str) -> Result<IpAddr> {
    let iphones = match way::tailnet().await {
        Tailnet::On(iphones) => iphones,
        Tailnet::Off => {
            return Err(Error::Invalid(
                "Tailscale is off on this computer, so the name cannot be looked up. Turn it on, \
                 or give the iPhone's address"
                    .into(),
            ));
        }
        Tailnet::Unknown | Tailnet::Unclear => {
            return Err(Error::Invalid(
                "Tailscale on this computer does not answer, so the name cannot be looked up. \
                 Give the iPhone's address"
                    .into(),
            ));
        }
    };
    let terminal = Terminal::new();
    match &with_name(&iphones, name)[..] {
        [] => Err(Error::Invalid(nobody(&iphones, name, terminal.language()))),
        [only] => Ok(only.address),
        several if terminal.is_there() => choose(&saved::folder()?, &terminal, several).await,
        several => Err(Error::Invalid(format!(
            "{} devices in Tailscale have this name. Give the address of the right one, or run \
             this in a terminal to choose",
            several.len()
        ))),
    }
}

/// All of them, also those that are offline or belong to someone else. Leaving some
/// out would be a choice that the user does not hear of.
fn with_name<'a>(iphones: &'a [Iphone], name: &str) -> Vec<&'a Iphone> {
    let has_it = |iphone: &&Iphone| iphone.name.eq_ignore_ascii_case(name);
    iphones.iter().filter(has_it).collect()
}

fn nobody(iphones: &[Iphone], name: &str, language: Language) -> String {
    let own = iphones.iter().filter(|iphone| iphone.is_own);
    // An unnamed phone has its address in the name field. Keep it out of errors.
    if own.clone().any(unnamed) {
        return match language {
            Language::English => "No iPhone matches that name. Some have no name. Use the address shown in Tailscale with `ohand use`.",
            Language::Korean => "그 이름의 아이폰을 찾지 못했습니다. 이름이 없는 아이폰이 있습니다. Tailscale에 표시된 주소를 `ohand use`에 입력하세요.",
        }.into();
    }
    let own: Vec<_> = own.map(|iphone| iphone.name.as_str()).collect();
    let there = match &own[..] {
        [] => "None of yours is in Tailscale".to_owned(),
        own => format!("Yours are: {}", own.join(", ")),
    };
    format!("no iPhone in Tailscale has the name {name:?}. {there}")
}

async fn choose(dir: &Path, terminal: &Terminal, several: &[&Iphone]) -> Result<IpAddr> {
    // On first use, events may start only after the question.
    if !dir.exists() {
        let _ = saved::secure(dir);
    }
    terminal.forget_lines().await;
    let answer = ask(
        several,
        |text| terminal.show(text),
        async || terminal.line().await,
    );
    question::waiting(dir, answer).await
}

/// Goes on asking until it is one of the numbers.
async fn ask(
    several: &[&Iphone],
    show: impl Fn(&str),
    line: impl AsyncFn() -> Option<String>,
) -> Result<IpAddr> {
    show("Several devices in Tailscale have this name:");
    for (number, iphone) in (1..).zip(several) {
        let online = if iphone.online { "online" } else { "offline" };
        let whose = if iphone.is_own {
            ""
        } else {
            ", belongs to someone else"
        };
        show(&format!("{number}. {}, {online}{whose}", iphone.address));
    }
    loop {
        show("Which one? Type its number and press Return.");
        let Some(line) = line().await else {
            return Err(Error::Invalid("no iPhone was chosen".into()));
        };
        let number = line.trim().parse::<usize>().ok();
        let chosen = number.and_then(|number| several.get(number.checked_sub(1)?));
        if let Some(iphone) = chosen {
            return Ok(iphone.address);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn iphone(name: &str, end: u8, online: bool, is_own: bool) -> Iphone {
        Iphone {
            name: name.into(),
            address: [100, 64, 0, end].into(),
            online,
            is_own,
        }
    }

    #[test]
    fn a_name_is_the_whole_name_and_leaves_nobody_out() {
        let all = [
            iphone("phone", 1, true, true),
            iphone("Phone", 2, false, true),
            iphone("phone", 3, true, false),
            iphone("phone-1", 4, false, true),
        ];
        let ends = |name| -> Vec<IpAddr> {
            let found = with_name(&all, name);
            found.iter().map(|iphone| iphone.address).collect()
        };
        assert_eq!(
            ends("PHONE"),
            [all[0].address, all[1].address, all[2].address]
        );
        assert_eq!(ends("phone-1"), [all[3].address]);
        assert!(ends("phon").is_empty());
        let said = nobody(&all[2..], "x", Language::English);
        assert!(said.ends_with("Yours are: phone-1"), "{said}");
    }

    #[test]
    fn a_name_error_omits_unnamed_addresses_in_both_languages() {
        let mut phone = iphone("", 1, true, true);
        let address = phone.address.to_string();
        for name in ["", &address] {
            phone.name = name.into();
            let all = [phone.clone(), iphone("other", 2, false, true)];
            for language in [Language::English, Language::Korean] {
                let message = nobody(&all, "absent", language);
                assert!(message.contains("ohand use"));
                assert!(message.contains(match language {
                    Language::English => "Some have no name",
                    Language::Korean => "이름이 없는",
                }));
                assert!(!message.contains(&address));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn tells_of_the_question_while_waiting_for_a_number() {
        use std::{fs, time::Duration};
        use tokio::{sync::mpsc, time::timeout};

        let dir = std::env::temp_dir().join(format!("ohand-use-{}", uuid::Uuid::new_v4()));
        let (typed, lines) = mpsc::unbounded_channel();
        let terminal = Terminal::pretend(true, Language::English, lines, |_| {});
        let (one, two) = (iphone("a", 1, true, true), iphone("a", 2, false, false));
        let several = [&one, &two];
        let events = question::follow(&dir, |event| {
            assert_eq!(event["type"], question::ASKED);
            assert_eq!(event.as_object().unwrap().len(), 3);
            typed.send("2".into()).unwrap();
            Ok(())
        });
        tokio::select! {
            _ = events => unreachable!(),
            result = timeout(Duration::from_secs(5), choose(&dir, &terminal, &several)) => {
                assert_eq!(result.unwrap().unwrap(), two.address);
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn only_a_number_from_the_list_chooses() {
        let (one, two) = (iphone("a", 1, true, true), iphone("a", 2, false, false));
        let answer = async |typed: &[&str]| {
            let typed = RefCell::new(typed.iter().map(|line| line.to_string()));
            let shown = RefCell::new(String::new());
            let line = async || typed.borrow_mut().next();
            let show = |text: &str| *shown.borrow_mut() += &format!("{text}\n");
            let chosen = ask(&[&one, &two], show, line).await.ok();
            (chosen, shown.into_inner())
        };
        let (chosen, shown) = answer(&["", "0", "3", "-1", "a", " 2 ", "1"]).await;
        assert_eq!(chosen, Some(two.address));
        assert!(shown.contains("1. 100.64.0.1, online\n"), "{shown}");
        assert!(
            shown.contains("2. 100.64.0.2, offline, belongs to someone else\n"),
            "{shown}"
        );
        assert_eq!(shown.matches("Which one?").count(), 6);
        assert_eq!(answer(&["", "0"]).await.0, None);
    }
}
