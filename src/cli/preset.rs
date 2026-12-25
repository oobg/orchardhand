//! Built-in presets: a few presses in one app under a name, with blanks to fill.
//!
//! Like those that the owner makes, see [`super::own`], they find a key by its name on
//! the screen and never by its place. Before the first press every key has to be there,
//! so that a page with only one button of the same name is not taken for the keys.

use std::{collections::BTreeMap, path::Path, time::Duration};

use serde::Deserialize;
use tokio::time::{Instant, sleep};

use super::{
    alias::{check_name, plain},
    answer::{self, Answer, Ending, Press, Request, Wait, Why},
    ask, links,
    own::{Page, overall, word},
    reason::Code,
    saved::Address,
};
use crate::{
    control::Limits,
    elements::{Kind, Named, written},
    phone::{Error, Result},
};

const VERSION: u32 = 2;
const BUILT_IN: [(&str, &str); 1] = [("calc", include_str!("presets/calc.json"))];
/// How long the keys may take to appear.
const PATIENCE: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_millis(300);
/// What a key can be on the screen.
const KINDS: [Kind; 2] = [Kind::Key, Kind::Button];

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
    /// `press KEY`, and `press-each {VALUE}` for a key per character.
    steps: Vec<String>,
    /// The names that each key may have on the screen.
    keys: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blank {
    pub name: String,
    /// The characters it may have.
    pub letters: String,
}

enum Step {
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
        let pressed = steps.iter().flat_map(|step| match step {
            Step::Press(key) => vec![key.clone()],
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
                Step::Press(key) => keys.push(key),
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
            let all = page.any(&KINDS, names);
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
            answer.screen = Some(page.names_of(&KINDS));
        }
        answer
    }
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
    dir: &'a Path,
    address: &'a Address,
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
        dir,
        address,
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
    answer.timing = running.timing;
    Ok(answer)
}

impl Running<'_> {
    async fn ask(&mut self, request: &Request) -> Result<Answer> {
        let mut answer = ask(self.dir, self.address, request).await?;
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
        let mut result = self.ask(&open).await?;
        if result.outcome != Ending::Sent || result.reason.is_some() {
            return Ok(self.stopped(result));
        }
        let mut page = None;
        for (at, key) in presses.iter().enumerate() {
            let is_last = at + 1 == presses.len();
            result = self.press(key, &mut page, show && is_last).await?;
            if result.outcome != Ending::Sent {
                return Ok(self.stopped(result));
            }
            self.done += 1;
        }
        Ok(result)
    }

    /// Every tap names the page on which all keys were found. If the screen says something
    /// else by then, nothing is tapped, and all keys are looked for again.
    async fn press(&mut self, key: &str, page: &mut Option<Page>, show: bool) -> Result<Answer> {
        let until = Instant::now() + PATIENCE;
        loop {
            let answer = self.try_press(key, page, show).await?;
            let again = [Code::ScreenChanged, Code::AppChanged, Code::ScreenDiffers];
            let again = again.map(Code::as_str);
            let is_again = answer.outcome != Ending::Sent
                && matches!(&answer.reason, Some(why) if again.contains(&&*why.code));
            let is_sure = matches!(answer.outcome, Ending::NotSent | Ending::Failed);
            if !(is_again && is_sure) || Instant::now() >= until {
                return Ok(answer);
            }
            *page = None;
            sleep(PAUSE).await;
        }
    }

    async fn try_press(
        &mut self,
        key: &str,
        page: &mut Option<Page>,
        show: bool,
    ) -> Result<Answer> {
        let on = match page.take() {
            Some(page) => page,
            None => {
                let mut read = self.ask(&Page::request()).await?;
                if read.outcome != Ending::Ok {
                    return Ok(read);
                }
                Page::of(&mut read)?
            }
        };
        let found = match self.preset.keys_on(&on) {
            Ok(mut keys) => keys.remove(key),
            Err(why) => return Ok(self.preset.differs(&on, Ending::NotSent, why)),
        };
        let Some((kind, name)) = found else {
            return invalid(format!("there is no key {key}"));
        };
        let tap = Request::TapNamed {
            named: Named {
                name,
                kind: Some(kind),
                number: None,
                screen: Some(on.screen_id.clone()),
            },
            press: Press::Once,
            wait: Wait::Seen,
            show,
        };
        *page = Some(on);
        self.ask(&tap).await
    }
}
