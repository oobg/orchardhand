//! Built-in presets: a few presses in one app under a name, with blanks to fill.
//!
//! Like those that the owner makes, see [`super::own`], they find a key by its name on
//! the screen and never by a saved place. Before the first press every key has to be there,
//! so that a page with only one button of the same name is not taken for the keys.

use std::{collections::BTreeMap, path::Path, time::Duration};

use serde::Deserialize;
use tokio::time::{Instant, sleep};

use super::{
    Asker,
    alias::{check_name, plain},
    answer::{self, Answer, Ending, Press, Request, Wait, Why},
    ask, links,
    own::{Page, overall, word},
    reason::Code,
    saved::Address,
};
use crate::{
    control::{Limits, When, tree::Tree},
    elements::{KEYS, Kind, Named, Row, written},
    phone::{Error, Result},
};

const VERSION: u32 = 2;
const BUILT_IN: [(&str, &str); 1] = [("calc", include_str!("presets/calc.json"))];
/// How long the keys may take to appear.
const PATIENCE: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_millis(300);
/// Presses of the key that clears, until nothing is left of what was there before.
const MOST_CLEARS: usize = 12;

/// The type and the name of a key on the screen, or why it is not clear.
type Found = std::result::Result<(Kind, String), String>;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    version: u32,
    pub about: String,
    /// A bundle ID.
    pub app: String,
    #[serde(default)]
    pub values: Vec<Blank>,
    /// First `clear KEY`, which presses it until nothing is left to clear. Then `press KEY`,
    /// and `press-each {VALUE}` for a key per character.
    steps: Vec<String>,
    /// The names that each key may have on the screen.
    keys: BTreeMap<String, Vec<String>>,
    /// The names of the key that clears when one more press clears everything.
    cleared: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blank {
    pub name: String,
    /// The characters it may have.
    pub letters: String,
}

enum Step {
    Clear(String),
    Press(String),
    PressEach(usize),
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

impl Preset {
    fn read(text: &str) -> Result<Self> {
        let preset: Self = serde_json::from_str(text)
            .map_err(|e| Error::Invalid(format!("this is not a preset: {e}")))?;
        preset.check()?;
        Ok(preset)
    }

    fn check(&self) -> Result<()> {
        if self.version != VERSION {
            return invalid("this preset is for another version of ohand");
        }
        for blank in &self.values {
            check_name(&blank.name)?;
        }
        let steps = self.parsed()?;
        if !matches!(steps[..], [Step::Clear(_), ..]) {
            return invalid("this preset does not begin with a clear");
        }
        let pressed = steps.iter().flat_map(|step| match step {
            Step::Clear(key) | Step::Press(key) => vec![key.clone()],
            Step::PressEach(value) => {
                let letters = self.values[*value].letters.chars();
                letters.map(String::from).collect()
            }
        });
        for key in pressed {
            if self.keys.get(&key).is_none_or(Vec::is_empty) {
                return invalid(format!("there is no key {key}"));
            }
        }
        Ok(())
    }

    fn parsed(&self) -> Result<Vec<Step>> {
        let parse = |line: &String| {
            let step = match line.split_once(' ') {
                Some(("clear", key)) => Some(Step::Clear(key.into())),
                Some(("press", key)) => Some(Step::Press(key.into())),
                Some(("press-each", value)) => {
                    let name = value.strip_prefix('{').and_then(|v| v.strip_suffix('}'));
                    let at = self.values.iter().position(|v| Some(&*v.name) == name);
                    at.map(Step::PressEach)
                }
                _ => None,
            };
            step.ok_or_else(|| Error::Invalid(format!("this step is not known: {line}")))
        };
        self.steps.iter().map(parse).collect()
    }

    /// The keys to press for these values. Errors leave the values out, because they
    /// may be private.
    fn presses(&self, values: &[String]) -> Result<Vec<String>> {
        if values.len() != self.values.len() {
            let names: Vec<_> = self.values.iter().map(|v| v.name.as_str()).collect();
            return invalid(match names.is_empty() {
                true => "this preset takes no values".into(),
                false => format!("this preset needs: {}", names.join(", ")),
            });
        }
        for (blank, value) in self.values.iter().zip(values) {
            if value.is_empty() || !value.chars().all(|c| blank.letters.contains(c)) {
                return invalid(format!("{} can only have {}", blank.name, blank.letters));
            }
        }
        let mut keys = Vec::new();
        for step in self.parsed()? {
            match step {
                Step::Clear(key) | Step::Press(key) => keys.push(key),
                Step::PressEach(value) => keys.extend(values[value].chars().map(String::from)),
            }
        }
        let most = Limits::default().batch_steps;
        if keys.len() > most {
            return invalid(format!(
                "this makes {} steps, and at most {most} are possible",
                keys.len()
            ));
        }
        Ok(keys)
    }

    fn row(&self, presses: &[String]) -> Result<Row> {
        let place = |key: &String| self.keys.keys().position(|known| known == key);
        let places = presses.iter().map(place).collect::<Option<Vec<_>>>();
        Ok(Row {
            orientation: None,
            app: self.app.clone(),
            keys: self.keys.values().cloned().collect(),
            presses: places.ok_or_else(|| Error::Invalid("there is no such key".into()))?,
            first: self.cleared.clone(),
        })
    }

    /// For people, before they run it.
    pub fn describe(&self) -> String {
        let mut text = format!("{}\napp: {}\n", self.about, self.app);
        for blank in &self.values {
            text += &format!("value {}: any of {}\n", blank.name, blank.letters);
        }
        text += "steps:\n";
        for step in &self.steps {
            text += &format!("  {step}\n");
        }
        text += "names on the screen, one of:\n";
        for (key, names) in &self.keys {
            text += &format!("  {key}: {}\n", names.join(", "));
        }
        text.trim_end().into()
    }

    /// What each key is on this page, or why it is not clear.
    fn found(&self, page: &Page) -> Vec<(&str, Found)> {
        let find = |names: &[String]| {
            let all = page.any(&KEYS, names);
            match all[..] {
                [] => Err("not there".into()),
                [one] if one.enabled == Some(false) => Err("turned off".into()),
                [one] => Ok((one.kind, one.name.clone().unwrap_or_default())),
                _ => Err(format!("there {} times", all.len())),
            }
        };
        let each = self.keys.iter();
        each.map(|(key, names)| (key.as_str(), find(names)))
            .collect()
    }

    /// The type and the name of every key, or why nothing may be pressed on this page.
    fn keys_on(&self, page: &Page) -> std::result::Result<BTreeMap<&str, (Kind, String)>, String> {
        page.is_whole(&self.app)?;
        let (mut keys, mut unclear) = (BTreeMap::new(), Vec::new());
        for (key, found) in self.found(page) {
            match found {
                Ok(found) => {
                    keys.insert(key, found);
                }
                Err(why) => unclear.push(format!("{key} is {why}")),
            }
        }
        match unclear.is_empty() {
            true => Ok(keys),
            false => Err(format!(
                "not every key was found by its name: {}",
                unclear.join(", ")
            )),
        }
    }

    /// Says what the screen has instead, unless another app is there.
    fn differs(&self, page: &Page, outcome: Ending, why: String) -> Answer {
        let mut answer = Answer::new(outcome, Some(Why::new(Code::ScreenDiffers, why)));
        if page.is_of(&self.app) {
            answer.screen = Some(page.names_of(&KEYS));
        }
        answer
    }
}

/// Reuse the built-in keypad, never the steps that open the app or clear it.
/// Require All Clear before pressing 7, but never press All Clear.
pub(super) fn seven() -> std::result::Result<Row, Why> {
    let build = || -> Result<Row> {
        let preset = load("calc")?;
        let mut row = preset.row(&["7".into()])?;
        row.first = vec!["7".into()];
        Ok(row)
    };
    build().map_err(|e| Why::new(Code::Invalid, e.to_string()))
}

/// The abbreviated reading omits the display. Refuse other views, extra text
/// (including a calculation in progress), and a second display.
pub(super) fn check_display(tree: &Tree, when: When) -> std::result::Result<(), String> {
    let expected = match when {
        When::Before => "StandardInputView;value:0",
        When::After => "StandardInputView;value:7",
    };
    let preset = load("calc").map_err(|e| e.to_string())?;
    let mut displays = 0;
    let mut cleared = false;
    for item in &tree.elements {
        let name = item.name.as_deref().unwrap_or_default();
        if item.identifier.as_deref() == Some(expected)
            && name.is_empty()
            && item.value.as_deref().unwrap_or_default().is_empty()
            && item.withheld.is_empty()
        {
            displays += 1;
            continue;
        }
        if name == "7" && !tree.point_of(item).is_ok_and(|point| point.y() > 0.15) {
            return Err("cannot confirm the seven key".into());
        }
        let fits = |names: &Vec<String>| names.iter().any(|known| known == name);
        cleared |= fits(&preset.cleared);
        // Only plain keys and buttons. Extra traits may mean a selected operator.
        if !matches!(item.raw.bits.as_slice(), [0] | [5] | [0, 5])
            || !(preset.keys.values().any(fits)
                || matches!(name, "Delete" | "삭제" | "Calculator" | "계산기"))
            || item.value.as_deref().is_some_and(|s| !s.is_empty())
            || item
                .identifier
                .as_deref()
                .is_some_and(|id| id.contains(";value:"))
        {
            return Err("unrecognized Calculator screen".into());
        }
    }
    if displays != 1 || !tree.warnings.is_empty() || (when == When::Before && !cleared) {
        return Err("cannot confirm the Calculator display".into());
    }
    Ok(())
}

// --- The list ---

pub fn load(name: &str) -> Result<Preset> {
    let (_, text) = BUILT_IN
        .iter()
        .find(|(known, _)| *known == name)
        .ok_or_else(|| Error::Invalid("this preset presses nothing".into()))?;
    Preset::read(text)
}

pub fn is_built_in(name: &str) -> bool {
    links::find(name).is_some() || {
        let name = plain(name);
        BUILT_IN.iter().any(|(known, _)| *known == name)
    }
}

/// Name and what it is for, of those that press keys.
pub fn list() -> Result<Vec<(&'static str, String)>> {
    let each = BUILT_IN.iter();
    each.map(|(name, text)| Ok((*name, Preset::read(text)?.about)))
        .collect()
}

// --- Using one ---

/// Compares it with the screen that is in front now, and presses nothing. Also one line
/// for each key, unless the screen could not be read.
pub async fn look(
    dir: &Path,
    address: &Address,
    preset: &Preset,
) -> Result<(Answer, Option<String>)> {
    let mut answer = ask(dir, address, &Page::request()).await?;
    if answer.outcome != Ending::Ok {
        return Ok((answer, None));
    }
    let page = Page::of(&mut answer)?;
    if let Err(why) = preset.keys_on(&page) {
        let differs = preset.differs(&page, Ending::Failed, why);
        answer = Answer {
            app: answer.app,
            timing: answer.timing,
            ..differs
        };
    }
    if !page.is_of(&preset.app) {
        return Ok((answer, None));
    }
    let line = |(key, found): (&str, Found)| match found {
        Ok((kind, name)) => format!("{key}: {} \"{}\"\n", word(kind), written(&name)),
        Err(why) => format!("{key}: {why}\n"),
    };
    let lines = preset.found(&page).into_iter().map(line).collect();
    Ok((answer, Some(lines)))
}

struct Running<'a> {
    asker: Asker<'a>,
    preset: &'a Preset,
    /// How many keys were pressed.
    done: usize,
    timing: Vec<answer::Step>,
}

/// Opens the app and presses the keys. Errors leave the values out.
pub async fn run(
    dir: &Path,
    address: &Address,
    preset: &Preset,
    values: &[String],
    show: bool,
) -> Result<Answer> {
    // Before anything is sent.
    let presses = preset.presses(values)?;
    let mut running = Running {
        asker: Asker::new(dir, address),
        preset,
        done: 0,
        timing: Vec::new(),
    };
    let mut answer = match running.go(&presses, show).await {
        // An error does not say that some keys were pressed already.
        Err(error) if running.done > 0 => {
            let why = Why::new(Code::Refused, error.to_string());
            Answer::new(Ending::Partial, Some(why))
        }
        answer => answer?,
    };
    answer.done = Some(running.done);
    answer.labs = running.asker.labs();
    answer.timing = running.timing;
    Ok(answer)
}

impl Running<'_> {
    async fn ask(&mut self, request: &Request) -> Result<Answer> {
        let mut answer = self.asker.ask(request).await?;
        self.timing.append(&mut answer.timing);
        Ok(answer)
    }

    /// Ends it with this answer. What was pressed before counts too.
    fn stopped(&self, mut answer: Answer) -> Answer {
        answer.outcome = overall(answer.outcome, self.done > 0);
        answer.text = None;
        answer
    }

    async fn go(&mut self, presses: &[String], show: bool) -> Result<Answer> {
        let open = Request::Open {
            app: self.preset.app.clone(),
            show: false,
        };
        let result = self.ask(&open).await?;
        if result.outcome != Ending::Sent || result.reason.is_some() {
            return Ok(self.stopped(result));
        }
        self.press(presses, show).await
    }

    /// Presses all keys in a row once nothing is left to clear. If the keys are not all
    /// there yet, nothing is pressed, and they are looked for again.
    async fn press(&mut self, presses: &[String], show: bool) -> Result<Answer> {
        let mut row = self.preset.row(presses)?;
        let mut until = Instant::now() + PATIENCE;
        let mut clears = 0;
        loop {
            let mut answer = self
                .ask(&Request::Keys {
                    row: row.clone(),
                    show,
                })
                .await?;
            self.done += answer.done.unwrap_or_default();
            if answer.outcome == Ending::Sent {
                return Ok(answer);
            }
            if !is_worth_a_try(&answer) {
                return Ok(self.stopped(answer));
            }
            // Why they were not pressed.
            let mut read = self.ask(&Page::request()).await?;
            if read.outcome != Ending::Ok {
                return Ok(self.stopped(read));
            }
            let page = Page::of(&mut read)?;
            if page.is_of(&self.preset.app)
                && let Err(why) = page.direction(&mut row.orientation)
            {
                return Ok(self.stopped(Answer::new(Ending::NotSent, Some(why))));
            }
            match self.preset.keys_on(&page) {
                Err(why) => answer = self.preset.differs(&page, Ending::NotSent, why),
                Ok(keys) => match keys.get(presses[0].as_str()) {
                    Some((kind, name)) if !self.preset.cleared.contains(name) => {
                        if clears == MOST_CLEARS {
                            let why = "something is still there after clearing it several times";
                            let answer = self.preset.differs(&page, Ending::NotSent, why.into());
                            return Ok(self.stopped(answer));
                        }
                        answer = self.clear((*kind, name), &page).await?;
                        if answer.outcome == Ending::Sent {
                            clears += 1;
                            self.done += 1;
                            until = Instant::now() + PATIENCE;
                            continue;
                        }
                    }
                    _ => {}
                },
            }
            if !is_worth_a_try(&answer) || Instant::now() >= until {
                return Ok(self.stopped(answer));
            }
            sleep(PAUSE).await;
        }
    }

    /// One press by its name, because it may have another one afterwards.
    async fn clear(&mut self, (kind, name): (Kind, &str), page: &Page) -> Result<Answer> {
        let tap = Request::TapNamed {
            named: Named {
                name: name.into(),
                kind: Some(kind),
                number: None,
                screen: Some(page.screen_id.clone()),
            },
            press: Press::Once,
            wait: Wait::Seen,
            show: false,
        };
        self.ask(&tap).await
    }
}

/// Nothing was sent, and the screen may only need another moment.
fn is_worth_a_try(answer: &Answer) -> bool {
    let again = [Code::ScreenChanged, Code::AppChanged, Code::ScreenDiffers];
    let again = again.map(Code::as_str);
    answer.outcome == Ending::NotSent
        && matches!(&answer.reason, Some(why) if again.contains(&&*why.code))
}
