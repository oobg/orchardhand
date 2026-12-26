//! Commands written as lines, for `ohand shell` and `ohand run`.

use std::time::Duration;

use clap::{Parser, Subcommand};

use super::{
    Command, SWIPE_SECONDS,
    answer::{Go, Key, Keyboard, Move, Press},
    points::Target,
};
use crate::{
    elements::{Bounds, Kind as ElementKind, Named, Spot},
    phone::{Error, Result},
};

/// Splits a line like a shell does, with quotes and backslashes, and nothing
/// else: no variables, no patterns and no programs.
pub fn words(line: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut letters = line.chars();
    while let Some(c) = letters.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => {
                let next = letters
                    .next()
                    .ok_or_else(|| Error::Invalid("the line ends with a backslash".into()))?;
                word.get_or_insert_default().push(next);
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, '#') if word.is_none() => break,
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(Error::Invalid("a quote is not closed".into()));
    }
    words.extend(word);
    Ok(words)
}

fn parse<T: Parser>(line: &str) -> Result<Option<T>> {
    parse_words(words(line)?)
}

fn parse_words<T: Parser>(words: Vec<String>) -> Result<Option<T>> {
    if words.is_empty() {
        return Ok(None);
    }
    T::try_parse_from(words)
        .map(Some)
        .map_err(|e| Error::Invalid(e.render().to_string().trim_end().into()))
}

#[derive(Parser)]
#[command(no_binary_name = true, disable_version_flag = true)]
struct Line {
    #[command(subcommand)]
    command: Command,
}

/// One line of `ohand shell`. `None` for an empty one.
pub fn command(line: &str) -> Result<Option<Command>> {
    Ok(parse::<Line>(line)?.map(|line| line.command))
}

/// Whether a word is a command, so that an alias would never be asked.
pub fn line_command() -> clap::Command {
    <Line as clap::CommandFactory>::command().name("ohand")
}

pub fn is_command(word: &str) -> bool {
    line_command().find_subcommand(word).is_some()
}

/// A line with more words after it, which are taken as they are.
pub fn command_with(line: &str, rest: &[String]) -> Result<Command> {
    let mut words = words(line)?;
    words.extend_from_slice(rest);
    parse_words::<Line>(words)?
        .map(|line| line.command)
        .ok_or_else(|| Error::Invalid("this alias is empty".into()))
}

#[derive(Parser)]
#[command(
    no_binary_name = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct StepLine {
    #[command(subcommand)]
    step: StepCommand,
}

/// The steps, for the help.
pub fn step_command() -> clap::Command {
    <StepLine as clap::CommandFactory>::command()
}

#[derive(Subcommand)]
enum StepCommand {
    /// Tap a point, a saved place such as @calc.7, or what has exactly this name in `ohand screen`
    Tap {
        #[arg(required_unless_present_any = ["name", "kind"], value_name = "X")]
        at: Option<Target>,
        y: Option<f64>,
        #[arg(long, value_name = "NAME", conflicts_with_all = ["at", "y"])]
        name: Option<String>,
        /// Only something of this type. Without a name, the only search_field or text_field there
        #[arg(long = "type", value_name = "TYPE", conflicts_with_all = ["at", "y"])]
        kind: Option<ElementKind>,
        #[arg(long, conflicts_with = "hold")]
        double: bool,
        #[arg(long, value_name = "SECONDS")]
        hold: Option<f64>,
        /// Only if it is inside of this zone from `ohand zone`. Not for a point
        #[arg(long = "in", value_name = "ZONE")]
        zone: Option<String>,
    },
    /// Move a finger by about a third of the screen, or from one point to another
    Swipe {
        #[arg(required = true, num_args = 1..=4, value_name = "up|down|X1 Y1 X2 Y2")]
        path: Vec<String>,
        #[arg(long, value_name = "SECONDS")]
        time: Option<f64>,
        /// Between two points: rest the finger this long before it moves, as for an icon
        #[arg(long, value_name = "SECONDS")]
        hold: Option<f64>,
    },
    /// Zoom with two fingers around a point
    Pinch {
        x: f64,
        y: f64,
        #[arg(long, value_name = "FACTOR", value_parser = super::zoom)]
        zoom: f64,
        #[arg(long, value_name = "SECONDS", default_value_t = SWIPE_SECONDS)]
        time: f64,
    },
    /// Turn two fingers around a point
    Rotate {
        x: f64,
        y: f64,
        #[arg(long, value_name = "DEGREES", allow_negative_numbers = true)]
        by: f64,
        #[arg(long, value_name = "SECONDS", default_value_t = SWIPE_SECONDS)]
        time: f64,
    },
    /// Type into the field that the step before it tapped, or that has the keyboard already
    Type {
        text: String,
        #[arg(long)]
        keyboard: Option<Keyboard>,
        /// Only if the field with this name has the cursor
        #[arg(long, value_name = "NAME", conflicts_with = "keyboard")]
        name: Option<String>,
        /// Only a field of this type. Without a name, the only one there
        #[arg(long = "type", value_name = "TYPE", conflicts_with = "keyboard")]
        kind: Option<ElementKind>,
    },
    /// Press a key in the field that the text before it went into: backspace, tab, up, down, left or right
    Key { key: Key },
    /// Bring an app to the front
    Open {
        app: String,
        /// A link for this app to open. It needs the bundle ID
        #[arg(long)]
        link: Option<String>,
    },
    /// Go to the Home Screen
    Home,
    /// Go back to the app that was in front before
    Back,
    /// Open the app switcher
    Recents,
    /// Wait for this many seconds
    Wait { seconds: f64 },
}

/// Reads all lines before anything is done, so that a mistake in the last one
/// does not stop halfway. Every step comes with the number of its line. `place` finds
/// what a saved place stands for, and `zone` the zones with a name. With `all`, every
/// mistake is told and not only the first one.
pub fn steps(
    text: &str,
    all: bool,
    mut place: impl FnMut(&str) -> Result<Spot>,
    mut zone: impl FnMut(&str) -> Result<Vec<Bounds>>,
) -> Result<Vec<(usize, Move)>> {
    let mut steps = Vec::new();
    let mut mistakes: Vec<String> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        match step((i + 1, line), &mut place, &mut zone) {
            Ok(step) => steps.extend(step.map(|step| (i + 1, step))),
            Err(mistake) if all => mistakes.push(mistake.to_string()),
            Err(mistake) => return Err(mistake),
        }
    }
    if !mistakes.is_empty() {
        return Err(Error::Invalid(mistakes.join("\n")));
    }
    if steps.is_empty() {
        return Err(Error::Invalid("there are no steps in it".into()));
    }
    Ok(steps)
}

/// The step in one line. `None` for an empty one.
fn step(
    (number, line): (usize, &str),
    place: &mut impl FnMut(&str) -> Result<Spot>,
    zone: &mut impl FnMut(&str) -> Result<Vec<Bounds>>,
) -> Result<Option<Move>> {
    let step =
        parse::<StepLine>(line).map_err(|e| Error::Invalid(format!("line {number}: {e}")))?;
    let Some(StepLine { step }) = step else {
        return Ok(None);
    };
    let chosen = |name, kind| {
        Named::chosen(name, kind).map_err(|why| Error::Invalid(format!("line {number}: {why}")))
    };
    let step = match step {
        StepCommand::Tap {
            at,
            y,
            name,
            kind,
            double,
            hold,
            zone: inside,
        } => {
            let press = Press::from_options(double, hold);
            let step = match (at, y) {
                (Some(Target::Across(x)), Some(y)) => Move::Tap { x, y, press },
                (Some(Target::Center), None) => Move::Tap {
                    x: 0.5,
                    y: 0.5,
                    press,
                },
                (Some(Target::Place(name)), None) => Move::TapSpot {
                    spot: place(&name)
                        .map_err(|e| Error::Invalid(format!("line {number}: {e}")))?,
                    press,
                },
                (None, None) => {
                    let Named { name, kind, .. } = chosen(name, kind)?;
                    Move::TapNamed { name, kind, press }
                }
                (Some(Target::Beside(..)), None) => {
                    return Err(Error::Invalid(format!(
                        "line {number}: a point beside a place does not work in run yet"
                    )));
                }
                _ => {
                    return Err(Error::Invalid(format!(
                        "line {number}: give a point, a place or a name"
                    )));
                }
            };
            match inside {
                None => step,
                Some(name) => zone(&name)
                    .and_then(|zones| step.inside(zones))
                    .map_err(|e| Error::Invalid(format!("line {number}: {e}")))?,
            }
        }
        StepCommand::Swipe { path, time, hold } => Move::Swipe {
            path: super::swipe_path(&path, time, hold)
                .map_err(|e| Error::Invalid(format!("line {number}: {e}")))?,
        },
        StepCommand::Pinch { x, y, zoom, time } => Move::Swipe {
            path: super::pinch((x, y), zoom, time),
        },
        StepCommand::Rotate { x, y, by, time } => Move::Swipe {
            path: super::rotation((x, y), by, time),
        },
        StepCommand::Type {
            text,
            keyboard,
            name,
            kind,
        } => Move::Type {
            text,
            keyboard,
            into: match (&name, kind) {
                (None, None) => None,
                _ => Some(chosen(name, kind)?),
            },
        },
        StepCommand::Key { key } => Move::Key { key },
        StepCommand::Open { app, link } => Move::Open { app, link },
        StepCommand::Home => Move::Go { to: Go::Home },
        StepCommand::Back => Move::Go { to: Go::Back },
        StepCommand::Recents => Move::Go { to: Go::Recents },
        StepCommand::Wait { seconds } => {
            if Duration::try_from_secs_f64(seconds).is_err() {
                return Err(Error::Invalid(format!(
                    "line {number}: give the seconds as a number from 0"
                )));
            }
            Move::Wait { seconds }
        }
    };
    Ok(Some(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(text: &str) -> Result<Vec<(usize, Move)>> {
        super::steps(
            text,
            false,
            |_| Err(Error::Invalid("there is no such place".into())),
            |_| Ok(Vec::new()),
        )
    }

    #[test]
    fn lines_are_split_like_in_a_shell() {
        let split = |line: &str| words(line).unwrap();
        assert_eq!(
            split(r#"type "a  b" 'c"d' e\ f"#),
            ["type", "a  b", "c\"d", "e f"]
        );
        assert_eq!(split("open x # not this"), ["open", "x"]);
        assert_eq!(split("type a#b ''"), ["type", "a#b", ""]);
        // Nothing is expanded or run.
        assert_eq!(split("type $HOME;ls *"), ["type", "$HOME;ls", "*"]);
        assert!(split("  # only a comment").is_empty());
        assert!(words("type 'open").is_err());
        assert!(words("type a\\").is_err());
    }

    #[test]
    fn a_mistake_names_its_line_before_anything_is_done() {
        let found = steps("open com.example.notes\n\n# then\nwait 0.5\ntap 0.5 0.5 --double\n");
        let numbers: Vec<usize> = found.unwrap().iter().map(|(n, _)| *n).collect();
        assert_eq!(numbers, [1, 4, 5]);
        let drawn =
            "swipe 0.2 0.7 0.8 0.3 --hold 1\npinch 0.5 0.5 --zoom 2\nrotate 0.5 0.5 --by -45";
        assert!(steps(drawn).is_ok());
        let named = "tap --name Save --type button --hold 1\ntype hi --name To --type text_field";
        assert!(steps(named).is_ok());
        assert!(steps("tap --name To\ntype hi\nkey backspace\nkey tab").is_ok());
        assert!(steps("tap @screen.center").is_ok());
        for bad in [
            "tap 0.5",
            "wait -1",
            "stop",
            "tap 0.5 0.5 --image x",
            "swipe",
            "swipe 0.2 0.7 0.8",
            "swipe up --time 1",
            "pinch 0.5 0.5 --zoom 1",
            "rotate 0.5 0.5",
            "tap",
            "tap 0.5 0.5 --name Save",
            "tap --type button",
            "tap --name 7 --number 2",
            "key",
            "key x",
            "key left right",
            "tap @a.b",
            "tap @a.b 0.5",
            "tap @a.b --name Save",
            "tap @screen.center 0.5",
            "tap @screen.top",
            "type hi --name To --keyboard english",
            "type hi --type button",
            "type hi --type text_field --keyboard english",
        ] {
            let error = steps(&format!("swipe up\n{bad}"))
                .err()
                .unwrap()
                .to_string();
            assert!(error.starts_with("line 2:"), "{error}");
        }
        assert!(steps("# nothing").is_err());
    }

    #[test]
    fn a_check_names_every_line_with_a_mistake() {
        let text = "swipe up\ntap 0.5\n\nhome\nwait -1";
        let no_place = |_: &str| Err(Error::Invalid("there is no such place".into()));
        let told = super::steps(text, true, no_place, |_| Ok(Vec::new()));
        let told = told.err().unwrap().to_string();
        assert!(told.starts_with("line 2:"), "{told}");
        assert!(told.contains("\nline 5:"), "{told}");
        // A run ends at the first one.
        let first = steps(text).err().unwrap().to_string();
        assert!(!first.contains("line 5:"), "{first}");
    }

    #[test]
    fn a_zoom_is_a_factor_and_an_angle_can_be_negative() {
        for good in [
            "pinch 0.5 0.5 --zoom 2",
            "pinch 0.5 0.5 --zoom 0.5 --time 1",
            "rotate 0.5 0.5 --by 90",
            "rotate 0.5 0.5 --by -45",
        ] {
            assert!(command(good).is_ok(), "{good}");
        }
        for bad in [
            "pinch 0.5 0.5",
            "pinch 0.5 0.5 --zoom 1",
            "pinch 0.5 0.5 --zoom 0",
            "pinch 0.5 0.5 --zoom NaN",
            "pinch 0.5 0.5 --zoom 5.1",
            "pinch 0.5 0.5 --zoom 0.19",
            "rotate 0.5 0.5",
        ] {
            assert!(command(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_least_and_the_most_zoom_arrive_at_the_iphone() {
        use crate::{
            cli::{answer::Ending, answer::Request, rules::Rules, session::Session},
            control::Limits,
            fake::Fake,
        };
        for zoom in ["0.2", "5"] {
            let phone = Fake::default();
            let folder = format!("ohand-zoom-{}", uuid::Uuid::new_v4().simple());
            let rules = Rules::in_folder(std::env::temp_dir().join(folder));
            let mut session = Session::start(phone.clone(), Limits::default(), rules);
            session.handle(&Request::Screen, &|_| {}).await;
            let line = format!("pinch 0.5 0.5 --zoom {zoom}");
            let asked = super::super::request(command(&line).unwrap().unwrap());
            let answer = session.handle(&asked.unwrap().0, &|_| {}).await;
            assert_eq!(answer.outcome, Ending::Sent, "{:?}", answer.reason);
            let actions = phone.actions();
            let count = |way| actions.iter().filter(|a| a.starts_with(way)).count();
            assert_eq!((count("down"), count("up")), (2, 2), "{actions:?}");
        }
    }

    #[test]
    fn a_swipe_takes_a_direction_or_two_points() {
        let path = |line: &str| match command(line).unwrap() {
            Some(Command::Swipe {
                path, time, hold, ..
            }) => super::super::swipe_path(&path, time, hold),
            _ => panic!("not a swipe"),
        };
        for good in [
            "swipe up",
            "swipe 0.9 0.5 0.1 0.5 --time 1",
            "swipe 0.9 0.5 0.1 0.5 --hold 1",
        ] {
            assert!(path(good).is_ok(), "{good}");
        }
        for bad in [
            "swipe left",
            "swipe up --time 1",
            "swipe up --hold 1",
            "swipe 0.1 0.2",
            "swipe 0.1 0.2 0.3 x",
        ] {
            assert!(path(bad).is_err(), "{bad}");
        }
    }
}
