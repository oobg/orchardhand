//! Says how far somebody gets who only has what a screen reader gets. A preset names what
//! it taps, and finds it only by that name in the reading. So where it cannot go on,
//! neither may a person who listens.

use std::path::Path;

use serde::Serialize;

use super::{Element, Own, Page, Person, Step, go_through, word};
use crate::{
    cli::{
        answer::{Answer, Ending, Request},
        ask,
        saved::Address,
    },
    elements::{Kind, Part},
    phone::Result,
};

/// A reading before a step, or after the last one.
pub(super) struct Seen {
    pub at: usize,
    pub page: Page,
    /// Whether the step could be done there.
    pub fits: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reached {
    Yes,
    /// It is not there by this name and type.
    No,
    /// The step was not done for another reason, which the answer has.
    NotKnown,
    /// An earlier step stopped it.
    NotReached,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Walked {
    /// From 1.
    pub step: usize,
    /// Such as `tap button "New"`.
    pub does: String,
    pub reached: Reached,
    /// How many elements a screen reader has before it, from the top.
    pub before: Option<usize>,
    /// Why it cannot go on.
    pub why: Option<String>,
    /// The same name is there with another type, so nobody hears that it can be tapped.
    pub said_as: Option<Kind>,
    /// Things of this type without a name. One of them can be the wanted one.
    pub without_name: usize,
    /// A tap after which the reading was the same. `None` when nobody looked.
    pub changed: Option<bool>,
}

/// Does the steps like [`super::run`], with the same rules, and also says what a screen
/// reader gets at each one.
pub async fn walk(
    dir: &Path,
    address: &Address,
    own: &Own,
    values: &[String],
    person: Option<&Person>,
) -> Result<(Answer, Vec<Walked>)> {
    let mut seen = Vec::new();
    let answer = go_through(dir, address, own, values, false, person, Some(&mut seen)).await?;
    let ends_with_tap = matches!(own.steps.last(), Some(Step::Tap { .. }));
    if ends_with_tap && answer.done == Some(own.steps.len()) {
        // Nothing else looks at what the last tap did.
        let read = Request::Read {
            json: true,
            ids: false,
            part: Part::All,
        };
        // The steps were done, whatever comes of this.
        if let Ok(answer) = ask(dir, address, &read).await
            && answer.outcome == Ending::Ok
            && let Ok(page) = serde_json::from_str(&answer.text.unwrap_or_default())
        {
            seen.push(Seen {
                at: own.steps.len(),
                page,
                fits: true,
            });
        }
    }
    let done = answer.done.unwrap_or_default();
    Ok((answer, judge(own, &seen, done)))
}

/// `done`: so many steps were done.
fn judge(own: &Own, seen: &[Seen], done: usize) -> Vec<Walked> {
    let mut has_stopped = false;
    let steps = own.steps.iter().enumerate();
    let walked = steps.map(|(at, step)| {
        let mut it = Walked {
            step: at + 1,
            does: step.to_string(),
            reached: Reached::NotReached,
            before: None,
            why: None,
            said_as: None,
            without_name: 0,
            changed: None,
        };
        if has_stopped {
            return it;
        }
        // A `see` step is looked for together with the one after it.
        let Some(now) = seen
            .iter()
            .rev()
            .find(|s| s.at >= at && is_next(own, at, s.at))
        else {
            has_stopped = true;
            it.reached = Reached::NotKnown;
            return it;
        };
        let page = &now.page;
        if now.fits || page.differs(&own.app, step).is_none() {
            let is_it = |e: &Element| is(e, step.wants());
            it.before = page.elements.iter().position(is_it);
            it.reached = Reached::Yes;
            // It is there, but the step itself was refused or did not work.
            if at >= done && now.at == at {
                has_stopped = true;
                it.reached = Reached::NotKnown;
            }
        } else {
            has_stopped = true;
            it.why = page.differs(&own.app, step);
            let is_known = page.complete && page.app.bundle_id.as_deref() == Some(&own.app);
            it.reached = match is_known {
                true => Reached::No,
                false => Reached::NotKnown,
            };
            if is_known && page.all(step.wants()).is_empty() {
                let (kind, name) = step.wants();
                let same = |e: &&Element| e.name.as_deref() == Some(name);
                it.said_as = page.elements.iter().find(same).map(|e| e.kind);
                let nameless = |e: &&Element| {
                    let name = e.name.as_deref();
                    e.kind == kind && name.is_some_and(|name| name.trim().is_empty())
                };
                it.without_name = page.elements.iter().filter(nameless).count();
            }
        }
        if matches!(step, Step::Tap { .. }) && at < done {
            let after = seen.iter().find(|s| s.at > at);
            it.changed = after.map(|after| heard(&after.page) != heard(page));
        }
        it
    });
    walked.collect()
}

/// Whether only `see` steps lie between this step and the one that was looked for.
fn is_next(own: &Own, at: usize, looked: usize) -> bool {
    let between = own.steps.get(at..looked).unwrap_or_default();
    between.iter().all(|step| matches!(step, Step::See { .. }))
}

fn is(element: &Element, (kind, name): (Kind, &str)) -> bool {
    element.kind == kind && element.name.as_deref() == Some(name)
}

/// All that could be said about the elements, in their order.
fn heard(page: &Page) -> Vec<impl PartialEq> {
    let one = |e: &Element| {
        let states = (e.enabled, e.focused, e.on);
        (e.kind, e.name.clone(), e.value.clone(), states)
    };
    page.elements.iter().map(one).collect()
}

/// One line for each step, the result first.
pub fn plain(walked: &[Walked]) -> String {
    let stop = walked.iter().find(|it| it.reached != Reached::Yes);
    let mut lines = vec![match stop {
        None => format!(
            "All {} steps were found with only what a screen reader gets.",
            walked.len()
        ),
        Some(it) if it.reached == Reached::No => format!(
            "With only what a screen reader gets, it cannot go on at step {} of {}.",
            it.step,
            walked.len()
        ),
        Some(it) => format!(
            "It stopped at step {} of {}, but not because of what a screen reader gets.",
            it.step,
            walked.len()
        ),
    }];
    lines.extend(walked.iter().map(line));
    if stop.is_some_and(|it| it.reached == Reached::No) {
        lines.push(
            "It can also be another page than the preset expects. Look at the iPhone to be sure."
                .into(),
        );
    }
    lines.push(
        "Not known from this: where a screen reader is after something opens, states that are \
         only shown, and whether the names make sense by ear."
            .into(),
    );
    lines.join("\n")
}

fn line(it: &Walked) -> String {
    let mut parts = vec![match (it.reached, it.before) {
        (Reached::Yes, Some(0)) => "found, as the first element".into(),
        (Reached::Yes, Some(1)) => "found, after 1 other element".into(),
        (Reached::Yes, Some(n)) => format!("found, after {n} other elements"),
        (Reached::Yes, None) => "found".into(),
        (Reached::No, _) => "cannot go on".into(),
        (Reached::NotKnown, _) => "not done".into(),
        (Reached::NotReached, _) => "not reached".into(),
    }];
    if let Some(why) = &it.why {
        parts[0] += &format!(": {why}");
    }
    match it.said_as {
        Some(Kind::Unknown) => parts.push(
            "Something has this name, but the iPhone did not say what kind of element it is".into(),
        ),
        Some(kind) => parts.push(format!(
            "This name is there as {}, so a screen reader may not say what can be done with it",
            word(kind)
        )),
        None => {}
    }
    match it.without_name {
        0 => {}
        1 => parts.push("One of this type has no name, and it may be the one".into()),
        n => parts.push(format!(
            "{n} of this type have no name, and one of them may be it"
        )),
    }
    if it.changed == Some(false) {
        parts.push(
            "To confirm: after this tap, a screen reader gets the same as before. If something \
             changed, it may not be heard"
                .into(),
        );
    }
    format!("{}. {}: {}.", it.step, it.does, parts.join(". "))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const APP: &str = "com.example.shop";
    const STEPS: &str = "see --type heading --name Cart\ntap --type button --name Pay\n\
                         see --type text --name Thanks";

    fn page(things: &[(&str, Value)]) -> Page {
        let thing = |(kind, name): &(&str, Value)| json!({"type": kind, "name": name, "value": null, "enabled": null, "focused": null});
        let elements: Vec<_> = things.iter().map(thing).collect();
        serde_json::from_value(json!({
            "screen_id": "a-1", "complete": true, "app": {"bundle_id": APP}, "elements": elements,
        }))
        .unwrap()
    }

    fn seen(at: usize, fits: bool, things: &[(&str, Value)]) -> Seen {
        Seen {
            at,
            page: page(things),
            fits,
        }
    }

    fn walked(seen: &[Seen], done: usize) -> Vec<Walked> {
        judge(&Own::read(APP, STEPS).unwrap(), seen, done)
    }

    fn reached(walked: &[Walked]) -> Vec<Reached> {
        walked.iter().map(|it| it.reached).collect()
    }

    #[test]
    fn it_says_how_much_comes_before_each_thing() {
        let cart = [
            ("button", json!("Back")),
            ("heading", json!("Cart")),
            ("button", json!("Pay")),
        ];
        let end = [("text", json!("Thanks"))];
        let it = walked(&[seen(1, true, &cart), seen(2, true, &end)], 3);
        assert_eq!(reached(&it), [Reached::Yes; 3]);
        let before: Vec<_> = it.iter().map(|it| it.before).collect();
        assert_eq!(before, [Some(1), Some(2), Some(0)]);
        assert_eq!(it[1].changed, Some(true));
        let text = plain(&it);
        assert!(
            text.starts_with(
                "All 3 steps were found with only what a screen reader gets.\n\
                 1. see heading \"Cart\": found, after 1 other element.\n\
                 2. tap button \"Pay\": found, after 2 other elements.\n\
                 3. see text \"Thanks\": found, as the first element.\n"
            ),
            "{text}"
        );
        assert!(text.contains("Not known from this: "), "{text}");
    }

    #[test]
    fn it_says_where_it_cannot_go_on_and_what_may_be_the_reason() {
        let there = [
            ("heading", json!("Cart")),
            ("text", json!("Pay")),
            ("button", json!("")),
            ("button", json!(" ")),
            // Not known, which is not the same as none.
            ("button", Value::Null),
        ];
        let it = walked(&[seen(1, false, &there)], 0);
        let expected = [Reached::Yes, Reached::No, Reached::NotReached];
        assert_eq!(reached(&it), expected);
        assert_eq!((it[1].said_as, it[1].without_name), (Some(Kind::Text), 2));
        let text = plain(&it);
        for part in [
            "it cannot go on at step 2 of 3.",
            "2. tap button \"Pay\": cannot go on: there is no button \"Pay\". This name is there as text, ",
            "2 of this type have no name, and one of them may be it.",
            "3. see text \"Thanks\": not reached.",
            "It can also be another page than the preset expects.",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
    }

    #[test]
    fn a_tap_that_changes_nothing_by_ear_is_a_question() {
        let same = [("heading", json!("Cart")), ("button", json!("Pay"))];
        let it = walked(&[seen(1, true, &same), seen(2, false, &same)], 2);
        assert_eq!(it[1].changed, Some(false));
        assert_eq!(it[2].reached, Reached::No);
        assert!(plain(&it).contains("To confirm: after this tap"));
        // Nobody looked again.
        let it = walked(&[seen(1, true, &same)], 2);
        assert_eq!(it[1].changed, None);
    }

    #[test]
    fn what_has_nothing_to_do_with_the_screen_is_not_blamed_on_it() {
        let same = [("heading", json!("Cart")), ("button", json!("Pay"))];
        // Nobody agreed to it, or the app could not be opened.
        let refused = walked(&[seen(1, true, &same)], 0);
        assert_eq!(refused[1].reached, Reached::NotKnown);
        let closed = walked(&[], 0);
        assert_eq!(closed[0].reached, Reached::NotKnown);
        let mut other = seen(1, false, &same);
        other.page.app.bundle_id = Some("com.example.other".into());
        let mut part = seen(1, false, &[]);
        part.page.complete = false;
        let [other, part] = [other, part].map(|seen| walked(&[seen], 0));
        for it in [&refused, &closed, &other, &part] {
            assert!(it.iter().all(|it| it.reached != Reached::No), "{it:?}");
            let text = plain(it);
            assert!(
                text.contains("but not because of what a screen reader gets"),
                "{text}"
            );
        }
    }
}
