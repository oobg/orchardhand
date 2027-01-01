//! A one-use Calculator display from the monitored scan that supplied the keys.
//! Never put a handle in a reusable screen or replay any pre-tap text.

use super::*;
use crate::elements::{CALCULATOR, calculator_key};

// A learned row has no handle. Only for an explicit --read, overlap a
// quick handle scan with the remaining taps. No result text from this scan
// is returned. Dropping a stopped row also cancels the reading.
pub(super) struct Pending {
    picture: Option<(crate::control::TapFrame, Changes)>,
    view: snapshot::View,
    began: Instant,
    how: Read,
    task: tokio::task::JoinHandle<Result<RawTree, Unread>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct Display {
    handle: Vec<u8>,
    clear: Option<snapshot::Clear>,
    settled: Option<(seen::FrameMark, bool)>,
    view: snapshot::View,
    how: Read,
    began: Instant,
    way: Orientation,
    size: (f64, f64),
    name: &'static str,
}

// Exact combinations observed on Calculator, including the iOS 27 display.
fn display_traits(e: &tree::Element) -> bool {
    matches!(e.raw.bits.as_slice(), [33] | [33, 42])
}

impl Display {
    pub(super) fn from_pad(
        tree: &Tree,
        began: Instant,
        keys: &[tree::Element],
        view: snapshot::View,
        how: &Read,
    ) -> Option<Self> {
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
        // Some first dumps already include the identifier or a localized
        // numeric value. Never use that value as the result.
        let mut candidates = tree.elements.iter().filter(|e| {
            display_traits(e)
                && [&e.name, &e.value]
                    .into_iter()
                    .all(|field| field.as_deref().is_none_or(|s| s.is_empty() || numeric(s)))
                && e.identifier
                    .as_deref()
                    .is_none_or(|s| s.is_empty() || numeric_identifier(s))
        });
        let display = candidates.next()?;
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
            clear: None,
            settled: None,
            handle: display
                .handle
                .as_ref()
                .filter(|h| {
                    h.len() <= 4096 && candidates.next().is_none() && display.unique_focus(tree)
                })
                .cloned()?,
            view,
            how: how.clone(),
            began,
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
    numeric(value)
}

fn numeric(value: &str) -> bool {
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
    pub(super) fn begin_display_scan(
        &mut self,
        reader: &str,
        picture: Option<(crate::control::TapFrame, Changes)>,
    ) -> Option<Box<Pending>> {
        let view = self.monitored()?;
        if self.prepared_view.as_ref() != Some(&view)
            || self.screen_blocked()
            || self.reader.verify_front
            || self.may_show().is_err()
        {
            return None;
        }
        let began = Instant::now();
        let reading = self.start_reading(true).ok()?;
        let limit = self.limits.read;
        Some(Box::new(Pending {
            picture,
            view,
            began,
            how: Read {
                reader: reader.into(),
                keep_out: self.keep_out.clone(),
                quick: true,
                ..Read::default()
            },
            task: tokio::spawn(async move {
                timeout(limit, reading)
                    .await
                    .unwrap_or(Err(Unread::NoData(limit)))
            }),
        }))
    }

    pub(super) async fn finish_display_scan(
        &mut self,
        end: &mut SequenceEnd,
        mut reading: Box<Pending>,
    ) -> Result<Option<Box<Display>>, Unread> {
        let raw = tokio::select! {
            biased;
            () = over(self.turn.clone(), self.closing.clone()) => return Err(Unread::Refused(Reason::Interrupted)),
            answer = &mut reading.task => answer.map_err(|_| Unread::Refused(Reason::Interrupted))??,
        };
        if !raw.has_ended {
            return Err(Unread::CleanupUnconfirmed);
        }
        self.check_sequence_end(end, true)?;
        if end.view.as_ref() != Some(&reading.view)
            || self.protected_root(&raw)
            || raw.app_mark() != end.app_mark
            || raw.orientation != end.way
            || self
                .trusted_root(&reading.view)
                .is_some_and(|mark| mark != end.app_mark)
        {
            self.block_screen();
            return Err(Unread::Refused(Reason::ScreenMoved));
        }
        let mut pad = Tree::new(raw, true, Some(&reading.view.front));
        if !self.reader.state.layouts.matches_pad(&pad) {
            self.skip(CalculatorSkip::Display(SkipReason::Keypad));
            self.reader.state.layouts.invalidate();
            return Ok(None);
        }
        // The reconciled launch and the same listener cover this entire
        // dump. The final identifier still needs an independent closing list.
        let keys: Vec<_> = pad
            .elements
            .iter()
            .filter(|e| calculator_key(&pad, e))
            .cloned()
            .collect();
        let display = self.display_from_pad(
            &mut pad,
            reading.began,
            &keys,
            reading.view.clone(),
            &reading.how,
            reading.picture.take(),
        );
        self.app_label = Some((reading.view.source, reading.view.app_changes, end.app_mark));
        Ok(display)
    }

    pub(super) fn display_from_pad(
        &mut self,
        tree: &mut Tree,
        began: Instant,
        keys: &[tree::Element],
        view: snapshot::View,
        how: &Read,
        picture: Option<(crate::control::TapFrame, Changes)>,
    ) -> Option<Box<Display>> {
        let Some(mut display) = Display::from_pad(tree, began, keys, view, how) else {
            let reason = match tree.elements.iter().find(|e| display_traits(e)) {
                None => SkipReason::Display,
                Some(e)
                    if !e.unique_focus(tree)
                        || e.handle.as_ref().is_some_and(|h| h.len() > 4096) =>
                {
                    SkipReason::Handle
                }
                _ => SkipReason::Keypad,
            };
            self.skip(CalculatorSkip::Display(reason));
            return None;
        };
        display.clear = self.clear_evidence(tree, picture);
        if display.clear.is_none() {
            self.skip(CalculatorSkip::Ac(SkipReason::Keypad));
        }
        Some(Box::new(display))
    }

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

    // Share one settling budget between the display and the result map.
    // A motion-only stream has no decoded picture, but can still report a
    // late highlight. Pin both the listener and the stream across the wait.
    pub(super) async fn settle_display(&mut self, end: &mut SequenceEnd) -> Result<(), Unread> {
        let display = matches!(end.display, Ok(Some(_)));
        let decoded = self.reader.managed
            && !matches!(
                self.device.as_ref().map(Device::tap_frame),
                None | Some(crate::control::TapFrame::Unsupported)
            );
        if !display && !decoded {
            return Ok(());
        }
        let Some(stream) = self.device.as_mut().and_then(Device::changes) else {
            if decoded && display {
                self.skip(CalculatorSkip::Display(SkipReason::Moving));
                end.display = Ok(None);
            }
            return Ok(());
        };
        // A decoder draining queued pictures can trail the motion detector
        // by more than the highlight interval. Wait for the actual picture,
        // never extend the lifetime of a pre-lift frame or dated span.
        let budget = if decoded && display {
            // Allow the decoder to catch up after the last key redraw
            // and still require a full interval of equal app pixels.
            PICTURE_CALM + 2 * seen::PAD_QUIET
        } else {
            Duration::from_millis(650)
        };
        let until = self.deadline.min(Instant::now() + budget);
        let mut first = None;
        loop {
            if stream.has_changed().is_err()
                || self
                    .device
                    .as_mut()
                    .and_then(Device::changes)
                    .is_none_or(|live| !stream.same_channel(&live))
            {
                return Err(Unread::Refused(Reason::ScreenMoved));
            }
            let scene = *stream.borrow();
            // On a pulsing stream each complete picture can be younger
            // than 150 ms forever. Require identical app pixels over that
            // interval, or a single retained, fully decoded final picture.
            let flicker = self.is_flickering();
            // A quiet motion detector can miss small app changes. Keep a
            // full post-lift reference even when it reports no flicker.
            let sample = (flicker || decoded && display)
                .then(|| self.result_sample())
                .flatten();
            let stable = if let Some((mark, came, complete)) = sample {
                let current = (scene, mark);
                let (old, since) = first.get_or_insert((current, came));
                if *old != current || came < *since {
                    (*old, *since) = (current, came);
                }
                (complete || !flicker) && since.elapsed() >= seen::PAD_QUIET
            } else {
                first = None;
                !flicker && (!decoded || !display && self.result_frame().is_some())
            };
            if scene.is_still
                && stable
                && end
                    .display
                    .as_ref()
                    .ok()
                    .and_then(|candidate| candidate.as_ref()?.clear.as_ref())
                    .is_none_or(|clear| {
                        sample.is_some_and(|(mark, _, _)| self.same_keypad(clear, mark))
                    })
            {
                if let Ok(Some(display)) = &mut end.display {
                    display.settled = sample.map(|(mark, _, _)| (mark, flicker));
                }
                return Ok(());
            }
            if Instant::now() >= until {
                if display {
                    self.skip(CalculatorSkip::Display(SkipReason::Moving));
                    end.display = Ok(None);
                }
                return Ok(());
            }
            self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                .await
                .map_err(Unread::Refused)?;
            self.check_sequence_end(end, true)?;
        }
    }

    fn same_display(&mut self, settled: Option<(seen::FrameMark, bool)>) -> bool {
        match settled {
            Some((before, required_complete)) => {
                let flicker = required_complete || self.is_flickering();
                self.result_sample()
                    .is_some_and(|(mark, _, complete)| mark == before && (!flicker || complete))
            }
            None => !self.is_flickering(),
        }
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
        {
            self.skip(CalculatorSkip::Display(SkipReason::Monitor));
            return Ok(None);
        }
        // The detector remembers earlier status-bar pulses. Only an
        // unchanged, fully decoded stationary app can supersede that history.
        if !self.same_display(display.settled) {
            self.skip(CalculatorSkip::Display(SkipReason::Moving));
            return Ok(None);
        }
        let video = self.watched_still();
        if video.is_none() && self.scene().is_some() {
            self.skip(CalculatorSkip::Display(SkipReason::Moving));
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
            self.skip(CalculatorSkip::Display(SkipReason::Identifier));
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
        if !still
            || !self.same_display(display.settled)
            || display.began.elapsed() > self.limits.seen
        {
            self.skip(CalculatorSkip::Display(SkipReason::Moving));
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
        let result = Tree::new(raw, false, Some(&front));
        if let Some(clear) = display.clear {
            self.offer_clear(clear, &result, how, display.view, began);
        }
        Ok(Some((result, Some(front))))
    }
}
