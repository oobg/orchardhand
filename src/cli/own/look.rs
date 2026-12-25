//! Compares a preset of the owner with the screen that is in front now. It presses and
//! opens nothing, so it cannot know the pages that come after the first tap.

use std::path::Path;

use super::{App, Own, Page, Step};
use crate::{
    cli::{
        answer::{Answer, Ending, Request, Why},
        ask,
        reason::Code,
        saved::Address,
    },
    elements::Part,
    phone::{Error, Result},
};

/// Also one line for each step. Without them when the screen could not be read.
pub async fn look(dir: &Path, address: &Address, own: &Own) -> Result<(Answer, Option<String>)> {
    // The same reading as before each step of a run.
    let read = Request::Read {
        json: true,
        ids: false,
        part: Part::All,
    };
    let mut answer = ask(dir, address, &read).await?;
    let text = answer.text.take();
    if answer.outcome != Ending::Ok {
        return Ok((answer, None));
    }
    // What serde says could quote the screen.
    let page: Page = serde_json::from_str(&text.unwrap_or_default())
        .map_err(|_| Error::Invalid("the screen cannot be read".into()))?;
    let (lines, differs) = compare(own, &page);
    if let Some((at, why)) = differs {
        answer.outcome = Ending::Failed;
        let message = format!("step {} ({}): {why}", at + 1, own.steps[at]);
        answer.reason = Some(Why::new(Code::ScreenDiffers, message));
        // What another app shows has nothing to do with this.
        let App { bundle_id } = &page.app;
        if bundle_id.as_deref() == Some(&own.app) {
            answer.screen = Some(page.similar(&own.steps[at]));
        }
    }
    Ok((answer, Some(lines)))
}

/// The second part is the first step that does not fit, and why.
fn compare(own: &Own, page: &Page) -> (String, Option<(usize, String)>) {
    let is_see = |step: &Step| matches!(step, Step::See { .. });
    // Whatever comes after this one may be on another page.
    let first = own.steps.iter().position(|step| !is_see(step));
    let first = first.unwrap_or(own.steps.len());
    let mut differs = None;
    let mut text = String::new();
    for (at, step) in own.steps.iter().enumerate() {
        let is_here = at <= first;
        let found = if !is_here {
            "cannot be told from this screen".into()
        } else if let Some(why) = page.differs(&own.app, step) {
            let line = format!("does not fit, {why}");
            differs = differs.or(Some((at, why)));
            line
        } else {
            "fits".into()
        };
        let asks = if own.asks_at(at) {
            "   ! asks a person each time"
        } else if !step.asks_near_risk() {
            ""
        } else if !is_here {
            "   ? asks if the screen has a word like delete"
        } else if page.app.bundle_id.as_deref() == Some(&own.app) && page.risk().is_some() {
            "   ! asks a person on this screen"
        } else {
            ""
        };
        text += &format!("{}. {step}: {found}{asks}\n", at + 1);
    }
    if differs.is_none() {
        let last = own.steps.len();
        text += &match first + 1 {
            here if here < last => {
                format!("It fits up to step {here}. The rest is not known.\n")
            }
            here => format!("It fits up to step {here}. What that step does is not known.\n"),
        };
    }
    (text, differs)
}
