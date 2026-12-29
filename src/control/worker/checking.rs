//! Typing that is checked: the field is read before the first key and after the last
//! one. What it holds is only compared here and never leaves the control module.

use super::*;
use crate::control::{
    Picker,
    tree::{Focus, FocusedField, Rest, Tapped},
};

/// The field that has the keyboard, and which keyboard is up.
pub(super) type Ready = (FocusedField, Option<Layout>);

/// The field for a text, and the reading that it is from.
pub(super) struct Found {
    pub(super) ready: Ready,
    /// The screen still has to say the same once our keyboard is connected.
    pub(super) first: Option<First>,
}

/// A complete reading before the keyboard is connected. The screen was the one that the
/// caller has read.
pub(super) struct First {
    pub(super) how: Read,
    pub(super) rest: Rest,
}

/// Our keyboard is connected, or the screen is another one.
pub(super) enum Armed {
    Ready(Instant, Option<FocusedField>),
    Moved(Box<Report>),
}

/// The most to wait until the field shows the text. After an empty screen, one reading
/// took almost 3 seconds.
const APPEARS: Duration = Duration::from_secs(6);
/// Once it stays the same for this long, nothing more comes.
const SETTLES: Duration = Duration::from_millis(400);
/// How often to read again before the first key when the phone gives an empty screen.
const EMPTY: usize = 5;
/// The most readings in a row that may fail while it looks for a field.
const FAILURES: usize = 2;
/// The most keys after the first change of the keyboard, before a look whether it
/// did change.
const FIRST_LETTERS: usize = 6;
/// So many letters or digits of a text tell a field that has moved from another one.
const SAYS_ENOUGH: usize = 3;

/// The keys for a text and the keyboard they start on.
#[derive(Clone)]
pub(super) struct Planned {
    pub(super) strokes: Vec<Stroke>,
    pub(super) start: Option<Layout>,
    pub(super) end: Option<Layout>,
    method: Method,
}

impl Planned {
    pub(super) fn new(text: &str, start: Option<Layout>, method: Method) -> Result<Self, Reason> {
        let plan = keys::plan_words(text, start, method).map_err(|e| match e {
            keys::Refused::LayoutUnknown => Reason::KeyboardUnknown,
            e => Reason::CannotType(e),
        })?;
        Ok(Self {
            strokes: plan.strokes,
            start,
            end: plan.layout,
            method,
        })
    }

    pub(super) fn has_switch(&self) -> bool {
        self.strokes.contains(&Stroke::SWITCH)
    }

    /// Without letters both keyboards give the same text, so either will do.
    fn starts_on(&self) -> Layout {
        self.start.unwrap_or(Layout::English)
    }

    /// The first change of the keyboard, and the end of the letters that show it.
    fn first_letters(&self) -> Option<(usize, usize)> {
        let is_switch = |s: &Stroke| *s == Stroke::SWITCH;
        let first = self.strokes.iter().position(is_switch)?;
        let after = &self.strokes[first + 1..];
        // iOS may correct a word once a space follows it, and the cursor has to stay behind
        // the letters in case they are deleted again.
        let is_end = |s: &Stroke| is_switch(s) || [Stroke::SPACE, Stroke::LEFT].contains(s);
        let next = after.iter().position(is_end).unwrap_or(after.len());
        Some((first, first + 1 + next.min(FIRST_LETTERS)))
    }
}

/// Whether a field holds the text, but for some words, signs or spaces that the app or iOS
/// changed.
fn is_corrected(before: &str, value: &str, text: &str) -> bool {
    use Verdict::*;
    let verdict = keys::judge(Some(before), Some(value), text);
    matches!(verdict, Exact | Restyled | OtherWords(_) | MissingSpaces(_))
}

/// Whether the text replaced what the field held, as in an address bar.
fn is_new_alone(value: &str, text: &str) -> bool {
    matches!(
        keys::judge(Some(""), Some(value), text),
        Verdict::Exact | Verdict::Restyled
    )
}

/// What a field held when its text was checked. It never leaves the control module.
pub(super) struct Written {
    field: FocusedField,
    value: String,
    /// The text went into a field that already held something.
    pub(super) is_added: bool,
}

impl<C: Connect> Worker<C> {
    /// Before Return, right after a text: an app may have completed it since. When the field
    /// cannot be read, what the caller saw has to do, except for Safari's new editor.
    pub(super) async fn still_holds(&mut self, written: &Written) -> Result<(), Reason> {
        let reading = self.start_reading(false)?;
        let Some(tree) = self.wait_for_tree(reading).await? else {
            if written.field.safari_editor {
                return Err(Reason::FieldUnclear);
            }
            return Ok(());
        };
        match tree.focus() {
            Focus::Password => Err(Reason::SecureField),
            _ if written.field.safari_editor && !tree.has_ids => Err(Reason::FieldUnclear),
            Focus::Field(now) if !now.same_source(&written.field) => Err(Reason::FieldChanged),
            Focus::Field(now) if now.lacks_value() => Err(Reason::NotConfirmed),
            Focus::Field(now)
                if now.is_same_field(&written.field)
                    || now.is_only_one_like(&written.field)
                    || now.is_same_row(&written.field)
                    || now.is_as_nameless_as(&written.field) =>
            {
                match now.value == written.value {
                    true => Ok(()),
                    false => Err(Reason::ChangedSince),
                }
            }
            _ if written.field.safari_editor => Err(Reason::FieldUnclear),
            Focus::Field(_) | Focus::Unclear => Ok(()),
        }
    }

    /// Connect the keyboard for a key in a batch, which nobody looked at, and see that the
    /// cursor is still in the field of the text. A field that cannot be read, or that may be
    /// another one, gets no key. After the `first` one it holds something else, and then
    /// only its name or place can tell. Gives a time at which the right app was in front.
    pub(super) async fn arm_in_field(
        &mut self,
        expect: &Expect,
        written: &Written,
        first: bool,
    ) -> Result<Instant, Reason> {
        let field = &written.field;
        let (known, tree) = self.arm_and_read(expect).await?;
        let identified = tree
            .as_ref()
            .is_some_and(|t| t.has_ids && !t.has_gaps && !t.is_ambiguous_after(field));
        let now = self.field_of(tree).await?;
        let secure = now.as_ref().and_then(FocusedField::is_for_a_secret);
        let missing = match now {
            _ if secure == Some(true) => Reason::SecureField,
            _ if !identified || secure.is_none() => Reason::FieldUnclear,
            Some(now) if now.lacks_value() => Reason::FieldUnclear,
            Some(now)
                if now.is_only_one_like(field)
                    || now.is_same_field(field) && !now.is_nameless()
                    || first && now.is_as_nameless_as(field) =>
            {
                match first && now.value != written.value {
                    true => Reason::ChangedSince,
                    false => return Ok(known),
                }
            }
            _ => Reason::FieldUnclear,
        };
        self.release().await;
        Err(missing)
    }

    /// Wait for a field that has the keyboard and can take the text. While another
    /// one than `tapped` has it, the tap before has not worked. `into` chooses the one
    /// that has to have it.
    pub(super) async fn find_field(
        &mut self,
        expect: &Expect,
        text: &str,
        method: Method,
        tapped: Option<&Tapped>,
        into: Option<&Picker>,
    ) -> Result<Ready, Reason> {
        self.may_show()?;
        self.show_keyboard().await;
        let until = Instant::now() + self.limits.settle;
        let mut failures = 0;
        loop {
            self.go_on()?;
            // One reading says it all: the field, its keyboard and its identifier.
            let Some(tree) = self.read_with_identifiers(expect, tapped).await? else {
                failures += 1;
                if failures >= FAILURES {
                    self.check_front(expect).await?;
                    return Err(Reason::KeyboardUnknown);
                }
                self.hold(NOTICE).await?;
                continue;
            };
            failures = 0;
            let is_chosen = into.is_none_or(|into| {
                let tree = Tree::new(tree.clone(), true, None);
                let chosen = (into.select)(&tree);
                chosen.is_ok_and(|id| {
                    let mut elements = tree.elements.iter();
                    elements.any(|e| e.id == id && e.focused == Some(true))
                })
            });
            let has_ids = tree.has_ids;
            let found = tree.ready_field().and_then(|(mut field, keyboard)| {
                if !is_chosen {
                    return Err(Reason::FieldUnclear);
                }
                if let Some(tapped) = tapped {
                    tapped.check_focus(&mut field)?;
                }
                Planned::new(text, keyboard, method).map(|_| (field, keyboard))
            });
            match found {
                Ok(ready) if has_ids => return Ok(ready),
                Ok(ready) => match self.with_identifier(ready, expect, tapped).await? {
                    Some(ready) => return Ok(ready),
                    None if Instant::now() >= until => return Err(Reason::FieldUnclear),
                    None => self.hold(NOTICE).await?,
                },
                Err(missing)
                    if Instant::now() >= until
                        || tapped.is_some()
                            && matches!(missing, Reason::SecureField | Reason::FieldChanged) =>
                {
                    // Another app says more than a missing field.
                    self.check_front(expect).await?;
                    return Err(missing);
                }
                Err(_) => self.hold(NOTICE).await?,
            }
        }
    }

    /// Only the identifier of some fields says that they are for a password, so a reading
    /// without identifiers is not enough. `None` when another field has the keyboard by
    /// now.
    async fn with_identifier(
        &mut self,
        (field, keyboard): Ready,
        expect: &Expect,
        tapped: Option<&Tapped>,
    ) -> Result<Option<Ready>, Reason> {
        let tree = self.read_with_identifiers(expect, tapped).await?;
        let tree = tree.ok_or(Reason::KeyboardUnknown)?;
        let has_ids = tree.has_ids;
        match tree.focus() {
            Focus::Password => Err(Reason::SecureField),
            Focus::Field(now) => {
                // Only this initial reading was known not to include identifiers.
                let field = field.identified_by(&now);
                match now.is_for_a_secret() {
                    Some(true) => Err(Reason::SecureField),
                    _ if !now.is_still(&field) => Ok(None),
                    Some(false) if has_ids => Ok(Some((field, keyboard))),
                    _ => Err(Reason::FieldUnclear),
                }
            }
            Focus::Unclear => Ok(None),
        }
    }

    async fn read_with_identifiers(
        &mut self,
        expect: &Expect,
        tapped: Option<&Tapped>,
    ) -> Result<Option<RawTree>, Reason> {
        let reading = self.start_reading(false)?;
        let tree = self.wait_for_tree(reading).await?;
        if let (Some(tapped), Some(tree)) = (tapped, &tree)
            && let Err(reason) = tapped.check(tree, expect)
        {
            self.check_front(expect).await?;
            return Err(reason);
        }
        Ok(tree)
    }

    /// Never copy an identifier across readings. Only the new full tree
    /// can authorize a key or confirm the text.
    pub(super) async fn retry_field_ids(
        &mut self,
        tree: &RawTree,
        before: &FocusedField,
    ) -> Result<RawTree, Reason> {
        tree.check_id_retry(before)?;
        self.go_on()?;
        let reading = self.start_reading(false)?;
        let again = self
            .wait_for_tree(reading)
            .await?
            .ok_or(Reason::FieldUnclear)?;
        again.check_id_retry(before)?;
        if !again.has_ids {
            return Err(Reason::FieldUnclear);
        }
        Ok(again)
    }

    /// The field that a tap on this point gives the keyboard to. After an input, `is_later`,
    /// its page may still be on the way.
    pub(super) async fn field_to_tap(
        &mut self,
        point: Point,
        is_later: bool,
    ) -> Result<Tapped, Reason> {
        self.may_show()?;
        self.show_keyboard().await;
        if is_later {
            self.until_drawn(Instant::now() + BEFORE_CAPTURE).await?;
        }
        // This full reading also checks the cover for the tap before typing.
        self.watch_point();
        let reading = self.start_reading(false)?;
        match self.wait_for_filled(reading).await? {
            Some(tree) if !tree.elements.is_empty() => {
                self.check_point_root(&tree)?;
                tree.field_at(point)
            }
            _ => Err(Reason::KeyboardUnknown),
        }
    }

    /// [`Self::arm_and_look`], for letters that may only go into this field.
    pub(super) async fn arm_for(
        &mut self,
        expect: &Expect,
        wanted: &FocusedField,
        span: &mut typing::Continuity,
    ) -> Result<(Instant, Option<FocusedField>), Reason> {
        // A different field can have the same name and value. Check its identifier
        // (including one that only now says it takes a password) as the keyboard connects.
        let mut started = self.field_revision(span)?;
        let (mut known, mut tree) = self.arm_and_read(expect).await?;
        let armed = self.field_revision(span)?;
        let changed = span.recheck_front
            && matches!((started, armed), (Some(a), Some(b)) if a.app_changes != b.app_changes);
        // A tree requested alongside the keyboard may already be stale.
        // Share the single, strict reread with the missing-identifier case.
        let retry = if let Some(raw) = &tree
            && (!raw.has_ids || changed)
            && wanted.has_identifier()
        {
            started = armed;
            tree = Some(self.retry_field_ids(raw, wanted).await?);
            span.recheck_front = true;
            true
        } else {
            false
        };
        let missing = match tree
            .ok_or(Reason::NoField)
            .and_then(|t| t.after_arming(wanted))
        {
            Ok(field) => {
                if span.recheck_front {
                    span.field_read = started;
                    self.check_field_history(span, expect, Some(&field))?;
                }
                if retry {
                    // The arming answer predates the retry. Keep the separate
                    // direct check after orientation and the last wait too.
                    known = Instant::now();
                    self.ask_for(expect).await?;
                }
                return Ok((known, Some(field.before_typing())));
            }
            Err(why) => why,
        };
        self.release().await;
        Err(missing)
    }

    /// For a paste or a Return, start a full reading only once our keyboard is connected.
    pub(super) async fn arm_and_recheck(
        &mut self,
        expect: &Expect,
        wanted: &FocusedField,
    ) -> Result<(Instant, Option<FocusedField>), Reason> {
        let known = self.arm_keys(expect).await?;
        let tree = self
            .read_with_identifiers(expect, None)
            .await?
            .ok_or(Reason::NoField)?;
        Ok((known, Some(tree.after_arming(wanted)?)))
    }

    /// [`Self::arm_for`], when the whole screen still has to say what it said in `first`. The
    /// keyboard on it is gone by then, and what it covered may show. Where anything else is different or missing, one more
    /// reading without ours tells whether only the keyboard did that.
    pub(super) async fn arm_on_same(
        &mut self,
        expect: &Expect,
        wanted: &FocusedField,
        first: &First,
        span: &mut typing::Continuity,
    ) -> Result<Armed, Reason> {
        let (known, tree) = self.arm_and_read(expect).await?;
        let rest = tree.as_ref().map(RawTree::whole_rest);
        let is_as_before =
            |rest: &Rest| *rest == first.rest || rest.only_lost_the_keyboard(&first.rest);
        let is_same = matches!(&rest, Some(Ok(rest)) if is_as_before(rest));
        let why = match &rest {
            None => "the screen was not read".into(),
            Some(Err(why)) => (*why).into(),
            Some(Ok(rest)) if !is_same => rest.differs_from(&first.rest),
            Some(Ok(_)) => "the field is not certainly the same".into(),
        };
        match self.field_of(tree).await? {
            Some(field)
                if is_same && field.is_for_a_secret() == Some(false) && field.is_still(wanted) =>
            {
                return Ok(Armed::Ready(known, Some(field.before_typing())));
            }
            _ => {
                if let Some(device) = &mut self.device {
                    device.note(format!("connects the keyboard twice: {why}"));
                }
                self.release().await;
            }
        };
        let (shown, raw) = self.read_to_type(&first.how, expect).await?;
        if raw.rest().as_ref() != Some(&first.rest) {
            let moved = self.moved(&first.how, shown).await?;
            return Ok(Armed::Moved(Box::new(moved)));
        }
        let (known, field) = self.arm_for(expect, wanted, span).await?;
        Ok(Armed::Ready(known, field))
    }

    /// Connect the keyboard and see where its letters will go, both at once. Gives a
    /// time at which the right app was in front, and the field if it can be read.
    pub(super) async fn arm_and_look(
        &mut self,
        expect: &Expect,
    ) -> Result<(Instant, Option<FocusedField>), Reason> {
        let (known, tree) = self.arm_and_read(expect).await?;
        let field = self.field_of(tree).await?;
        Ok((known, field.map(FocusedField::before_typing)))
    }

    async fn arm_and_read(
        &mut self,
        expect: &Expect,
    ) -> Result<(Instant, Option<RawTree>), Reason> {
        self.still_wanted()?;
        self.may_show()?;
        // A quick reading can omit both an existing prefix and a password identifier.
        let reading = self.start_reading(false)?;
        let known = self.arm_keys(expect).await?;
        Ok((known, self.wait_for_filled(reading).await?))
    }

    /// The field with the cursor. Lets the keyboard go when it is for a password.
    async fn field_of(&mut self, tree: Option<RawTree>) -> Result<Option<FocusedField>, Reason> {
        match tree.as_ref().map(RawTree::focus) {
            Some(Focus::Field(field)) => Ok(Some(field)),
            Some(Focus::Password) => {
                self.release().await;
                Err(Reason::SecureField)
            }
            Some(Focus::Unclear) | None => Ok(None),
        }
    }

    /// A Return may send everything in the field. Start empty, confirm the entire
    /// prefix before each Return, then wait for the actual line break before
    /// allowing another key. Never replay a Return when checking a layout switch.
    pub(super) async fn type_lines(
        &mut self,
        expect: &Expect,
        text: &str,
        mut layout: Option<Layout>,
        field: &FocusedField,
        mut known: Option<Instant>,
        continuity: &mut Option<typing::Continuity>,
    ) -> Result<(Option<Verdict>, Option<Layout>), Reason> {
        field.require_empty()?;
        let mut current = field.clone();
        let text = keys::compose(text);
        for part in text.split_inclusive('\n') {
            let line = part.strip_suffix('\n');
            let body = line.unwrap_or(part);
            if !body.is_empty() {
                let plan = Planned::new(body, layout, Method::Multiline)?;
                let (seen, end) = self
                    .type_checked(expect, body, plan, &current, known.take(), continuity)
                    .await?;
                layout = end;
                if line.is_none() {
                    if let Some(written) = &mut self.written {
                        written.is_added = false;
                        let verdict = keys::judge(Some(""), Some(&written.value), &text);
                        return Ok((Some(verdict), layout));
                    }
                    return Ok((seen, layout));
                }
                current.value.push_str(body);
                if seen != Some(Verdict::Exact)
                    || self
                        .written
                        .take()
                        .is_none_or(|w| keys::compose(&w.value) != current.value)
                {
                    return Err(Reason::ReturnHeldBack);
                }
            }
            let span = continuity.as_mut().ok_or(Reason::Interrupted)?;
            span.submitting = true;
            span.return_started = false;
            self.press_sequence(expect, &[Stroke::RETURN], None, continuity)
                .await?;
            continuity.as_mut().ok_or(Reason::Interrupted)?.submitting = false;
            known = None;
            let value = self.wait_for_text(&current, "\n", false).await?;
            current.value.push('\n');
            if value.as_deref().map(keys::compose).as_ref() != Some(&current.value) {
                return Err(Reason::NotConfirmed);
            }
        }
        self.written = Some(Written {
            field: field.clone(),
            value: current.value,
            is_added: false,
        });
        Ok((Some(Verdict::Exact), layout))
    }

    /// Type and see that the field shows it. Gives how the field compares and the
    /// keyboard that is up at the end. A field that holds something else stays as it is.
    /// Leaves in `written` what it holds then. No verdict means the keys
    /// went out but the last reading did not stop cleanly.
    pub(super) async fn type_checked(
        &mut self,
        expect: &Expect,
        text: &str,
        planned: Planned,
        field: &FocusedField,
        mut known: Option<Instant>,
        continuity: &mut Option<typing::Continuity>,
    ) -> Result<(Option<Verdict>, Option<Layout>), Reason> {
        // A switch probe may require further keys or a deletion. Without
        // a baseline we cannot tell which letters belong to the probe.
        if field.lacks_value() && planned.has_switch() {
            return Err(Reason::NotConfirmed);
        }
        let text = keys::compose(text);
        let mut rest = planned.strokes.clone();
        let mut end = planned.end;
        let mut verified = None;
        if self.caps_switches.is_none()
            && let Some((first, until)) = planned.first_letters()
        {
            let start = planned.starts_on();
            let begun = &planned.strokes[..until];
            self.press_sequence(expect, begun, known.take(), continuity)
                .await?;
            let so_far = keys::play(begun, start);
            let Some(value) = self.wait_for_text(field, &so_far, false).await? else {
                return Err(Reason::NotConfirmed);
            };
            if value == so_far
                && keys::judge(Some(&field.value), Some(&value), &so_far) == Verdict::NotCompared
            {
                // What was already there can hide a lost prefix of the probe.
                return Err(Reason::NotConfirmed);
            }
            match keys::did_switch(&field.value, &value, begun, first, start) {
                Some(keys::Switched::Yes) => {
                    rest.drain(..until);
                    // With no identifier, a matching prefix alone cannot vouch for
                    // the cursor while the new keyboard is still coming up.
                    if !rest.is_empty() && !field.has_identifier() {
                        match self.wait_for_text(field, &so_far, false).await? {
                            None => return Err(Reason::NotConfirmed),
                            Some(now) if now != value => {
                                return Ok((Some(Verdict::Different), None));
                            }
                            Some(_) => {}
                        }
                    }
                    self.caps_switches = Some(true);
                    // A short switch probe may have sent and verified the
                    // entire text. Never reuse an intermediate or settling value.
                    if rest.is_empty() && so_far == text && keys::holds(&field.value, &value, &text)
                    {
                        verified = Some(value);
                    }
                }
                Some(keys::Switched::No(steps)) => {
                    let is_letter = |s: &&Stroke| **s != Stroke::SHIFT;
                    let sent = begun[first + 1..].iter().filter(is_letter).count();
                    if !self
                        .take_back(expect, field, &steps, sent, continuity)
                        .await?
                    {
                        return Ok((Some(Verdict::Different), None));
                    }
                    // If that press locked the capitals, this one unlocks them. If it
                    // got lost, this one changes the keyboard.
                    self.press_sequence(expect, &[Stroke::SWITCH], None, continuity)
                        .await?;
                    let up = self.see_keyboard(expect, field).await?;
                    self.caps_switches = Some(up != start);
                    let right = keys::play(&begun[..first], start);
                    let missing = text.strip_prefix(&*right).ok_or(Reason::NotConfirmed)?;
                    let again = Planned::new(missing, Some(up), planned.method)?;
                    (rest, end) = (again.strokes, again.end);
                }
                None => return Ok((Some(Verdict::Different), None)),
            }
        }
        if !rest.is_empty() {
            self.press_text(expect, &rest, known.take(), continuity)
                .await?;
        }
        let seen = match verified {
            Some(value) => Some(value),
            // A multiline body can still be followed by Return.
            None => match self
                .wait_for_text(field, &text, planned.method != Method::Multiline)
                .await
            {
                Err(Reason::NoScreen(_)) => return Ok((None, end)),
                result => result?,
            },
        };
        let seen = seen.as_deref();
        let Some(value) = seen.and_then(|value| field.compared(value, &text)) else {
            return Ok((Some(Verdict::NotCompared), end));
        };
        // A prefix in an unnamed search field might have been real text.
        // judge already recognizes unambiguous replacements of selected text.
        let verdict = keys::judge(Some(&field.value), Some(value), &text);
        let end = end.filter(|_| !verdict.is_other());
        let had_more = !field.value.trim().is_empty() && !is_new_alone(value, &text);
        self.written = matches!(verdict, Verdict::Exact | Verdict::Restyled).then(|| Written {
            is_added: had_more,
            field: field.clone(),
            value: value.to_owned(),
        });
        Ok((Some(verdict), end))
    }

    /// Changes the keyboard in the way that works on this iPhone.
    pub(super) async fn press_text(
        &mut self,
        expect: &Expect,
        strokes: &[Stroke],
        known: Option<Instant>,
        continuity: &mut Option<typing::Continuity>,
    ) -> Result<(), Reason> {
        let is_slow = self.caps_switches != Some(true);
        let keys = strokes.iter().map(|s| match *s {
            Stroke::SWITCH if is_slow => Stroke::SLOW_SWITCH,
            s => s,
        });
        let keys: Vec<_> = keys.collect();
        self.check_remaining(&keys)?;
        self.press_sequence(expect, &keys, known, continuity).await
    }

    /// Which keyboard is up. The one on the screen hides while ours is connected, so
    /// ours goes away for that and comes back.
    async fn see_keyboard(
        &mut self,
        expect: &Expect,
        field: &FocusedField,
    ) -> Result<Layout, Reason> {
        let up = self
            .keyboard_on_screen(field.safari_editor.then_some(field))
            .await?;
        let up = up.ok_or(Reason::KeyboardUnknown)?;
        self.arm_keys(expect).await?;
        match self.wait_until(field, false, |_| true, |_| false).await? {
            Some(_) => Ok(up),
            None => Err(Reason::NotConfirmed),
        }
    }

    /// Delete the letters after the first change of the keyboard, at most as many as
    /// were sent. `steps` are the texts from what is there now to what is right. Stops
    /// and gives `false` when the field holds anything else.
    async fn take_back(
        &mut self,
        expect: &Expect,
        field: &FocusedField,
        steps: &[String],
        sent: usize,
        continuity: &mut Option<typing::Continuity>,
    ) -> Result<bool, Reason> {
        let [wrong, .., right] = steps else {
            return Ok(true);
        };
        let find = |value: &str| {
            let holds = |step: &&String| keys::holds(&field.value, value, step);
            steps.iter().rfind(holds)
        };
        let mut now = wrong;
        for _ in 0..sent {
            if now == right {
                break;
            }
            self.text_deleted = true;
            self.press_sequence(expect, &[Stroke::BACKSPACE], None, continuity)
                .await?;
            // Every time, because somebody may write or go to another field meanwhile.
            let is_done = |value: &str| find(value).is_some_and(|step| step != now);
            let Some(value) = self.wait_until(field, false, is_done, |_| false).await? else {
                return Err(Reason::NotConfirmed);
            };
            match find(&value) {
                Some(step) if step != now => now = step,
                _ => return Ok(false),
            }
        }
        if now != right {
            return Ok(false);
        }
        self.text_deleted = false;
        Ok(true)
    }

    /// What the app shows below a text can move its field. Then what it holds has to show
    /// that it is still the same one: all of the text, or at the end, when nothing else
    /// goes out, also one with a few corrections.
    async fn wait_for_text(
        &mut self,
        field: &FocusedField,
        text: &str,
        is_end: bool,
    ) -> Result<Option<String>, Reason> {
        // Without a name, what it held may have been a hint, which the first letter takes away.
        let is_hint = |value: &str| field.may_hold_a_hint() && value != field.value;
        // The first letter may have replaced what was there.
        let is_done = |value: &str| {
            keys::holds(&field.value, value, text) || value != field.value && value == text
        };
        let is_nearly = |value: &str| {
            is_corrected(&field.value, value, text)
                || is_hint(value) && is_corrected("", value, text)
        };
        let says_enough = text.chars().filter(|c| c.is_alphanumeric()).count() >= SAYS_ENOUGH;
        let is_ours = |now: &FocusedField| {
            let in_place = now.is_same_row(field);
            // An exact short text can confirm a resize at the end. It must
            // never authorize more letters after an uncertain layout switch.
            if !says_enough && !now.is_as_nameless_as(field) {
                return is_end && in_place && is_done(&now.value);
            }
            (says_enough || in_place) && (is_done(&now.value) || is_end && is_nearly(&now.value))
        };
        self.wait_until(field, is_end, is_done, is_ours).await
    }

    /// Read the field until it is as wanted or stays the same. Gives what it holds,
    /// or `None` when it cannot be read. A field that has moved has to be `is_ours` by
    /// then; the last letters may still be on their way. So does one without a name that is
    /// told in another way now, also when it is still in its place.
    async fn wait_until(
        &mut self,
        field: &FocusedField,
        is_end: bool,
        is_done: impl Fn(&str) -> bool,
        is_ours: impl Fn(&FocusedField) -> bool,
    ) -> Result<Option<String>, Reason> {
        let until = Instant::now() + APPEARS;
        let mut same: Option<(String, Instant)> = None;
        let mut is_another = false;
        let mut retry_missing_value = is_end && !field.has_identifier();
        let mut retry_ids = field.has_identifier();
        loop {
            let started = Instant::now();
            // A new identifier can be the only sign of a password field, even
            // when the previous field had none and the text matches exactly.
            let reading = self.start_reading(false)?;
            let mut tree = self.wait_for_tree(reading).await?;
            if let Some(raw) = &tree
                && !raw.has_ids
                && !raw.elements.is_empty()
                && retry_ids
            {
                retry_ids = false;
                tree = Some(self.retry_field_ids(raw, field).await?);
            }
            let ambiguous = tree.as_ref().is_some_and(|t| t.is_ambiguous_after(field));
            let has_ids = tree.as_ref().is_some_and(|t| t.has_ids);
            let has_gaps = tree.as_ref().is_some_and(|t| t.has_gaps);
            match tree.as_ref().map(RawTree::focus) {
                Some(Focus::Password) => return Err(Reason::SecureField),
                _ if ambiguous => return Err(Reason::FieldChanged),
                Some(Focus::Field(_)) if has_gaps => return Err(Reason::FieldUnclear),
                Some(Focus::Field(now)) => {
                    if !now.may_have_moved_from(field)
                        && !now.is_as_nameless_as(field)
                        && !now.is_same_row(field)
                    {
                        return Err(Reason::FieldChanged);
                    }
                    let is_same = now.is_same_field(field) || now.is_only_one_like(field);
                    if !has_ids {
                        // A standalone input without a starting value can only
                        // be reported as unconfirmed. It cannot authorize a key.
                        if is_end && field.lacks_value() && !field.has_identifier() && is_same {
                            return Ok(None);
                        }
                        return Err(Reason::FieldUnclear);
                    }
                    is_another = !is_same && !is_ours(&now);
                    if now.lacks_value() {
                        if !retry_missing_value {
                            return if is_another {
                                Err(Reason::FieldChanged)
                            } else {
                                Ok(None)
                            };
                        }
                        retry_missing_value = false;
                        same = None;
                    } else if !is_another && is_done(&now.value) {
                        return Ok(Some(now.value));
                    } else if same.as_ref().is_none_or(|(value, _)| *value != now.value) {
                        same = Some((now.value, started));
                    } else if let Some((value, _)) =
                        same.take_if(|(_, since)| started >= *since + SETTLES)
                    {
                        if is_another {
                            return Err(Reason::FieldChanged);
                        }
                        return Ok(Some(value));
                    }
                }
                // Right after some keys, the phone may give an empty screen for a moment.
                Some(Focus::Unclear) | None => same = None,
            }
            if Instant::now() >= until {
                return if is_another {
                    Err(Reason::FieldChanged)
                } else {
                    Ok(None)
                };
            }
            self.hold(NOTICE).await?;
        }
    }

    /// Reads again while the phone gives an empty screen.
    async fn wait_for_filled(&mut self, reading: TreeReading) -> Result<Option<RawTree>, Reason> {
        let mut tree = self.wait_for_tree(reading).await?;
        for _ in 0..EMPTY {
            if !tree.as_ref().is_some_and(|tree| tree.elements.is_empty()) {
                break;
            }
            self.hold(NOTICE).await?;
            let reading = self.start_reading(false)?;
            tree = self.wait_for_tree(reading).await?;
        }
        Ok(tree)
    }

    /// `None` when the phone does not show it.
    pub(super) async fn wait_for_tree(
        &mut self,
        reading: TreeReading,
    ) -> Result<Option<RawTree>, Reason> {
        let over = over(self.turn.clone(), self.closing.clone());
        let result = tokio::select! {
            biased;
            () = over => return Err(self.why(Reason::Interrupted)),
            result = timeout(self.limits.call, reading) => result,
        };
        self.last_call = Instant::now();
        self.input_tree(result.ok())
    }

    /// A missing field can sometimes be tolerated. A reading whose stop
    /// was not confirmed must never give permission for another input.
    pub(super) fn input_tree(
        &mut self,
        result: Option<Result<RawTree, Unread>>,
    ) -> Result<Option<RawTree>, Reason> {
        match result {
            Some(Ok(tree)) if tree.has_ended => {
                if self.protected_root(&tree) {
                    self.protected_seen = true;
                    self.block_screen();
                    return Err(Reason::ScreenMoved);
                }
                if !tree.elements.is_empty() {
                    let way = self.pin_direction(tree.orientation)?;
                    if let Some(size) = tree.size {
                        way.check_size(size)?;
                    }
                }
                return Ok(Some(tree));
            }
            // When our wait expires the service can still be stopping.
            // Only a completed read can report a retryable missing field.
            None | Some(Ok(_) | Err(Unread::CleanupUnconfirmed)) => {}
            // The original read error may have hidden a failed stop.
            _ if self.device.as_ref().is_some_and(Device::is_reading_stuck) => {}
            _ => return Ok(None),
        }
        Err(unread_to_tap(Unread::CleanupUnconfirmed))
    }
}
