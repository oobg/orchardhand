//! What the owner hears after a command that was typed wrong, in Korean. Agents, scripts
//! and everyone else get the English of clap, as it is.

use std::error::Error as _;

use clap::error::{ContextKind, ContextValue, ErrorKind};

use super::{
    help,
    setup::words::{Language, this_program},
    why,
};

/// Says what was wrong and ends the program, like clap does.
pub fn exit(error: &clap::Error, root: &clap::Command) -> ! {
    if error.use_stderr() && why::language() == Language::Korean {
        let words = std::env::args_os().skip(1);
        let words: Vec<String> = words.map(|w| w.to_string_lossy().into_owned()).collect();
        eprintln!("{}", in_korean(error, root, &words, &this_program()));
        std::process::exit(error.exit_code());
    }
    error.exit()
}

/// What is wrong, then a command that is right if one is known, then where the help is.
pub fn in_korean(
    error: &clap::Error,
    root: &clap::Command,
    words: &[String],
    ohand: &str,
) -> String {
    let (path, command) = typed(root, words);
    let full = |rest: &str| format!("{ohand} {rest}").trim_end().to_owned();
    let here = full(&path);
    // The name is enough where nothing is to be copied.
    let named = format!("ohand {path}");
    let mut said = format!("오류: {}", what(error, command, named.trim_end()));
    if let Some(right) = similar(error, &path) {
        said += &format!("\n비슷한 명령은 `{}`입니다.", full(&right));
    } else if let Some(example) = example(error, &path) {
        said += &format!("\n이렇게 쓸 수 있습니다. `{}`", full(example));
    }
    said + &format!("\n쓰는 법은 `{here} --help` 명령으로 볼 수 있습니다.")
}

/// The command that the words begin with, such as `point set`.
fn typed<'a>(root: &'a clap::Command, words: &[String]) -> (String, &'a clap::Command) {
    let (mut path, mut command) = (Vec::new(), root);
    let mut is_after_option = false;
    for word in words.iter().take_while(|word| *word != "--") {
        if word.starts_with('-') {
            is_after_option = !word.contains('=');
        } else if let Some(sub) = command.find_subcommand(word) {
            path.push(sub.get_name());
            command = sub;
            is_after_option = false;
        } else if !std::mem::take(&mut is_after_option) {
            // Only the value of an option may stand between two names.
            break;
        }
    }
    (path.join(" "), command)
}

fn all(error: &clap::Error, kind: ContextKind) -> Vec<&str> {
    match error.get(kind) {
        Some(ContextValue::String(one)) => vec![one],
        Some(ContextValue::Strings(many)) => many.iter().map(String::as_str).collect(),
        _ => Vec::new(),
    }
}

fn quoted(all: &[&str]) -> String {
    let all: Vec<String> = all.iter().map(|one| format!("`{one}`")).collect();
    all.join(", ")
}

fn what(error: &clap::Error, command: &clap::Command, here: &str) -> String {
    let args = all(error, ContextKind::InvalidArg);
    let arg = args.first().copied();
    let value = all(error, ContextKind::InvalidValue).first().copied();
    match (error.kind(), arg) {
        (ErrorKind::UnknownArgument, Some(arg)) if arg.starts_with('-') => {
            format!("`{here}` 명령에는 `{arg}` 옵션이 없습니다.")
        }
        (ErrorKind::UnknownArgument, Some(arg)) => {
            format!("`{here}` 명령 뒤에 쓴 `{arg}` 부분을 이해하지 못했습니다.")
        }
        (ErrorKind::InvalidSubcommand, _) => {
            let word = all(error, ContextKind::InvalidSubcommand).concat();
            format!("`{here} {word}` 명령은 없습니다.")
        }
        (ErrorKind::InvalidValue, Some(arg)) if value.is_none_or(str::is_empty) => {
            format!("`{arg}`에 넣을 값이 빠졌습니다.{}", choices(error))
        }
        (ErrorKind::InvalidValue | ErrorKind::ValueValidation, Some(arg)) => {
            let value = value.unwrap_or_default();
            let why = error.source().map(|why| reason(&why.to_string()));
            let why = why.unwrap_or_else(|| choices(error));
            format!("`{arg}`에 `{value}` 값은 쓸 수 없습니다.{why}")
        }
        (ErrorKind::MissingRequiredArgument, Some(_)) => {
            format!("`{here}` 명령에 {} 부분이 빠졌습니다.", quoted(&args))
        }
        (ErrorKind::ArgumentConflict, Some(arg)) => {
            let mut both = all(error, ContextKind::PriorArg);
            if both.is_empty() || both == [arg] {
                return format!("`{arg}` 옵션은 한 번만 쓸 수 있습니다.");
            }
            both.insert(0, arg);
            format!("{} 부분은 함께 쓸 수 없습니다.", quoted(&both))
        }
        (ErrorKind::MissingSubcommand | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand, _) => {
            let subs = command.get_subcommands().filter(|sub| !sub.is_hide_set());
            let names: Vec<&str> = subs.map(clap::Command::get_name).collect();
            let names = names.into_iter().filter(|name| *name != "help");
            let names = quoted(&names.collect::<Vec<_>>());
            match names.is_empty() {
                true => format!("`{here}` 명령에 빠진 것이 있습니다."),
                false => format!("`{here}` 다음에 할 일을 하나 쓰세요. {names} 중에서 고르세요."),
            }
        }
        _ => {
            let text = error.render().to_string();
            let text = text.lines().next().unwrap_or_default();
            let text = text.strip_prefix("error: ").unwrap_or(text);
            why::in_korean(text).unwrap_or_else(|| {
                format!("명령을 잘못 입력했습니다. 이유는 영어로 이렇습니다. {text}")
            })
        }
    }
}

fn choices(error: &clap::Error) -> String {
    let values = all(error, ContextKind::ValidValue);
    match values.is_empty() {
        true => String::new(),
        false => format!(" {} 중에서 고르세요.", quoted(&values)),
    }
}

/// Why a value is not one, with a space before it.
fn reason(english: &str) -> String {
    let range = english
        .split_once(" is not in ")
        .and_then(|(_, range)| range.split_once("..="));
    if let Some((least, most)) = range {
        return format!(" {least}부터 {most}까지 쓸 수 있습니다.");
    }
    match english {
        "invalid digit found in string" | "invalid float literal" => " 숫자를 쓰세요.".into(),
        _ => match why::in_korean(english) {
            Some(known) => format!(" {known}"),
            None => format!(" 이유는 영어로 이렇습니다. {english}"),
        },
    }
}

/// What was probably meant, if clap knows something like it.
fn similar(error: &clap::Error, path: &str) -> Option<String> {
    let first = |kind| all(error, kind).first().copied();
    let sub = first(ContextKind::SuggestedSubcommand);
    let arg = first(ContextKind::SuggestedArg);
    let mut words = vec![path];
    words.extend(sub);
    words.extend(arg);
    (words.len() > 1).then(|| words.join(" ").trim_start().to_owned())
}

/// An example from the help that has what was missing, without `ohand`.
fn example(error: &clap::Error, path: &str) -> Option<&'static str> {
    let missing = match error.kind() {
        ErrorKind::MissingRequiredArgument => all(error, ContextKind::InvalidArg),
        ErrorKind::MissingSubcommand | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            Vec::new()
        }
        _ => return None,
    };
    // Said in words of our own, which have an example already.
    if missing.is_empty() && error.kind() == ErrorKind::MissingRequiredArgument {
        return None;
    }
    let options = missing.iter().filter(|arg| arg.starts_with("--"));
    let options: Vec<&str> = options
        .filter_map(|arg| arg.split_whitespace().next())
        .collect();
    let mut examples = help::more(path)?
        .examples
        .iter()
        .filter_map(|line| line.strip_prefix("ohand "));
    examples.find(|line| {
        let rest = line.strip_prefix(path).unwrap_or_default();
        !rest.is_empty()
            && options
                .iter()
                .all(|option| rest.split(' ').any(|word| word == *option))
    })
}
