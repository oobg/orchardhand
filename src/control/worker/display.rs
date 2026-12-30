//! A one-use Calculator display from the monitored scan that supplied the keys.
//! Never put a handle in a reusable screen or replay any pre-tap text.

use super::*;
use crate::elements::{CALCULATOR, calculator_key};

pub(super) struct Display {
    handle: Vec<u8>,
    view: snapshot::View,
    how: Read,
    began: Instant,
    way: Orientation,
    size: (f64, f64),
    name: &'static str,
}

impl Display {
    pub(super) fn from_pad(
        shown: &Shown,
        keys: &[tree::Element],
        view: snapshot::View,
        how: &Read,
    ) -> Option<Self> {
        let tree = &shown.tree;
        if !tree.is_known_screen()
            || tree.repeats_withheld
            || !matches!(&view.front, Front::App(id) if id == CALCULATOR)
            || tree.elements.iter().any(|e| {
                e.kind.is_field()
                    || !e.withheld.is_empty()
                    || e.value_status == tree::ValueStatus::Withheld
            })
        {
            return None;
        }
        // Quick scans omit identifiers. Only nominate the unique plain,
        // blank display above the keys. The reply must identify it afresh.
        let mut blank = tree.elements.iter().filter(|e| {
            e.raw.bits == [33]
                && e.name.as_deref().is_none_or(str::is_empty)
                && e.value.is_none()
                && e.identifier.is_none()
        });
        let display = blank.next()?;
        let frame = display.frame?;
        if !keys.iter().all(|key| calculator_key(tree, key))
            || frame.width <= 0.
            || frame.height <= 0.
            || !keys
                .iter()
                .all(|key| key.frame.is_some_and(|k| frame.y + frame.height <= k.y))
        {
            return None;
        }
        Some(Self {
            handle: display
                .handle
                .as_ref()
                .filter(|h| h.len() <= 4096 && blank.next().is_none() && display.unique_focus(tree))
                .cloned()?,
            view,
            how: how.clone(),
            began: shown.began,
            way: tree.screen.direction().ok()?,
            size: (tree.screen.width?, tree.screen.height?),
            name: match tree.app.name.as_deref()? {
                "Calculator" => "Calculator",
                "계산기" => "계산기",
                _ => return None,
            },
        })
    }
}

// Other formats (including localized decimal separators and expressions)
// still get the full scan. Never extract a number from arbitrary AX text.
fn numeric_identifier(id: &str) -> bool {
    let Some(value) = id.strip_prefix("StandardInputView;value:") else {
        return false;
    };
    let value = value.strip_prefix(['-', '−']).unwrap_or(value);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (integer, fraction) = value.split_once('.').unwrap_or((value, "0"));
    let mut groups = integer.split(',');
    let first = groups.next().unwrap_or_default();
    value.len() <= 64
        && digits(fraction)
        && digits(first)
        && (first.len() <= 3 || !integer.contains(','))
        && groups.all(|g| g.len() == 3 && digits(g))
}

impl<C: Connect> Worker<C> {
    // Neither a display identifier nor a matching AX root identifies the bundle.
    // Ask once, independently of the listener. AX samples orientation at the
    // start of a dump, so check again alongside the closing process list.
    pub(super) async fn close_result(
        &mut self,
        expected: &Front,
        orientation: Option<Orientation>,
    ) -> Result<Front, Unread> {
        let asked = Instant::now();
        let mut question = self.question().map_err(Unread::Refused)?;
        let (send, ready) = oneshot::channel();
        let turning = self
            .device
            .as_mut()
            .ok_or(Unread::Refused(Reason::Interrupted))?
            .ask_orientation(ready);
        let _ = send.send(());
        let limit = self.limits.call;
        let (front, way) = tokio::join!(self.answer(&mut question, limit), timeout(limit, turning));
        let front = front
            .map_err(Unread::Refused)?
            .unwrap_or(Err(Fault::Slow))
            .map_err(|e| Unread::Refused(Reason::Phone(e)))?;
        self.saw(front.clone(), asked);
        if &front != expected {
            self.block_screen();
            if front == Front::Locked {
                return Err(Unread::Locked);
            }
            self.allowed(&front).map_err(Unread::Refused)?;
            return Err(Unread::Refused(Reason::ScreenMoved));
        }
        if orientation.is_none() || way.ok().flatten() != orientation {
            return Err(Unread::Refused(Reason::ScreenMoved));
        }
        Ok(front)
    }

    pub(super) async fn read_display(
        &mut self,
        how: &Read,
        end: &mut SequenceEnd,
        display: Display,
    ) -> Result<Option<(Tree, Option<Front>)>, Unread> {
        if end.way != Some(display.way)
            || end.view.as_ref() != Some(&display.view)
            || self.trusted_root(&display.view) != Some(end.app_mark)
            || display.how.reader != how.reader
            || display.how.keep_out != how.keep_out
            || !how.gone.is_empty()
            || self.reader.verify_front
            || self.screen_blocked()
            || self.is_settled().is_err()
            || self.switcher.is_some()
            || display.began.elapsed() > self.limits.seen
            || self.is_flickering()
        {
            return Ok(None);
        }
        let video = self.watched_still();
        if video.is_none() && self.scene().is_some() {
            return Ok(None);
        }
        let Some(device) = self.device.as_mut() else {
            return Ok(None);
        };
        let limit = Duration::from_millis(500);
        let began = Instant::now();
        let answer = tokio::select! {
            biased;
            () = over(self.turn.clone(), self.closing.clone()) => return Err(Unread::Refused(Reason::Interrupted)),
            answer = timeout(limit, device.element_identifier(&display.handle)) => answer.ok().flatten(),
        };
        let took = began.elapsed();
        self.last_call = Instant::now();
        self.check_sequence_end(end, true)?;
        let Some(id) = answer.filter(|id| took < limit && numeric_identifier(id)) else {
            return Ok(None);
        };
        let front = self
            .close_result(&display.view.front, Some(display.way))
            .await?;
        self.check_sequence_end(end, true)?;
        self.still_wanted().map_err(Unread::Refused)?;
        let still = match (video, self.watched_still()) {
            (None, None) => self.scene().is_none(),
            (Some((old, stream)), Some((now, live))) => old == now && stream.same_channel(&live),
            _ => false,
        };
        if !still || self.is_flickering() || display.began.elapsed() > self.limits.seen {
            return Ok(None);
        }
        let raw = RawTree {
            size: Some(display.size),
            orientation: Some(display.way),
            app_name: Some(display.name.into()),
            elements: vec![tree::RawElement {
                identifier: Some(id),
                traits: Some(1 << 33),
                ..Default::default()
            }],
            has_gaps: true,
            has_ids: true,
            has_ended: true,
            took,
            ..Default::default()
        };
        if self.protected_root(&raw) {
            self.block_screen();
            return Err(Unread::Refused(Reason::ScreenMoved));
        }
        Ok(Some((Tree::new(raw, false, Some(&front)), Some(front))))
    }
}
