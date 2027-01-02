//! A one-use Calculator display from the monitored scan that supplied the keys.
//! Never put a handle in a reusable screen or replay any pre-tap text.

use super::*;
use crate::control::{DisplayWhy, TapFrame};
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
    frame: tree::Frame,
    clear: Option<snapshot::Clear>,
    settled: Option<(seen::FrameMark, bool)>,
    read_before: Option<Instant>,
    view: snapshot::View,
    how: Read,
    began: Instant,
    way: Orientation,
    size: (f64, f64),
    name: &'static str,
}

/// What the number looked like before a reading, such as when the wait for a still
/// screen was given up. The reading is only relied on if that stays so.
pub(super) struct Early {
    picture: TapFrame,
    number: seen::Region,
}

impl Early {
    /// The part that shows the number, or all of it above the keys if that is not
    /// known. Nothing else is told from other parts of Calculator.
    pub(super) fn of(picture: TapFrame, tree: &Tree, seen: &Observation) -> Option<Self> {
        if !matches!(&seen.front, Some(Front::App(app)) if app == CALCULATOR) {
            return None;
        }
        let size = tree.screen.width.zip(tree.screen.height);
        let frame = number(tree).and_then(|number| number.frame);
        let number = (frame.zip(size))
            .filter(|(frame, _)| frame.width > 0. && frame.height > 0.)
            .map(|(frame, size)| region(frame, size))
            .or_else(|| pads::number_area(tree))?;
        Some(Self { picture, number })
    }
}

fn region(frame: tree::Frame, (width, height): (f64, f64)) -> seen::Region {
    let part = |at: f64, all: f64| (at / all).clamp(0., 1.);
    seen::Region {
        left: part(frame.x, width),
        top: part(frame.y, height),
        right: part(frame.x + frame.width, width),
        bottom: part(frame.y + frame.height, height),
    }
}

/// When there is no point in waiting for the controls to look as before.
const DRAWN_OVER: Duration = Duration::from_millis(650);

// Exact combinations observed on Calculator, including the iOS 27 display.
fn display_traits(e: &tree::Element) -> bool {
    matches!(e.raw.bits.as_slice(), [33] | [33, 42])
}

/// The display, if nothing else can be it. Some first dumps already include
/// the identifier or a localized numeric value.
fn displays(tree: &Tree) -> impl Iterator<Item = &tree::Element> {
    tree.elements.iter().filter(|e| {
        display_traits(e)
            && [&e.name, &e.value]
                .into_iter()
                .all(|field| field.as_deref().is_none_or(|s| s.is_empty() || numeric(s)))
            && e.identifier
                .as_deref()
                .is_none_or(|s| s.is_empty() || numeric_identifier(s))
    })
}

pub(super) fn number(tree: &Tree) -> Option<&tree::Element> {
    let mut all = displays(tree);
    all.next().filter(|_| all.next().is_none())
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
        // Never use a value of the first dump as the result.
        let mut candidates = displays(tree);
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
            frame,
            clear: None,
            settled: None,
            read_before: None,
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
pub(super) fn numeric_identifier(id: &str) -> bool {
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
            return Err(
                self.result_moved(if end.view.as_ref() != Some(&reading.view) {
                    ResultIssue::Monitor
                } else {
                    ResultIssue::Layout
                }),
            );
        }
        let mut pad = Tree::new(raw, true, Some(&reading.view.front));
        if !self.reader.state.layouts.matches_pad(&pad) {
            self.skip(CalculatorSkip::Display(SkipReason::Keypad));
            self.reader.state.layouts.invalidate(PadGone::Keys);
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
        display.clear = self.clear_evidence(tree, picture, Some(display.frame));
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
            return Err(self.result_moved(if matches!(front, Front::App(_)) {
                ResultIssue::App
            } else {
                ResultIssue::Monitor
            }));
        }
        if orientation.is_none() || way.ok().flatten() != orientation {
            return Err(self.result_moved(ResultIssue::Layout));
        }
        Ok(front)
    }

    fn display_sample(
        &mut self,
        clear: Option<&snapshot::Clear>,
    ) -> Result<(seen::FrameMark, Instant, bool), DisplayWhy> {
        let (scene, stream) = self.watched_still().ok_or(DisplayWhy::NotStill)?;
        let frame = self.result_picture().ok_or(DisplayWhy::NoSample)?;
        let TapFrame::Current { came, .. } = frame else {
            return Err(DisplayWhy::NoSample);
        };
        let mark = match clear {
            Some(clear) => clear.display_mark(frame, &stream)?,
            None => seen::mark(frame).ok_or(DisplayWhy::NoSample)?,
        };
        if *stream.borrow() != scene {
            return Err(DisplayWhy::SceneChanged);
        }
        Ok((mark, came, self.stationary_picture(came)))
    }

    // Share one settling budget between the display and the result map.
    // A motion-only stream has no decoded picture, but can still report a
    // late highlight. Pin both the listener and the stream across the wait.
    pub(super) async fn settle_display(&mut self, end: &mut SequenceEnd) -> Result<(), Unread> {
        let display = end.display.as_ref().ok().and_then(Option::as_ref);
        let look = display
            .filter(|_| self.is_timed())
            .and_then(|d| d.clear.as_ref())
            .map(snapshot::Clear::look);
        let began = Instant::now();
        let mut changed = None;
        let settled = self.until_settled(end, &mut changed).await;
        if let Some(mut look) = look {
            look.first = changed;
            look.last = self.current_picture();
            look.trace.waited_ms = pads::ms_since(began);
            self.looked(look);
        }
        settled
    }

    async fn until_settled(
        &mut self,
        end: &mut SequenceEnd,
        changed: &mut Option<Arc<rusty_h265::Picture>>,
    ) -> Result<(), Unread> {
        let display = matches!(end.display, Ok(Some(_)));
        let decoded = self.reader.managed
            && !matches!(
                self.device.as_ref().map(Device::tap_frame),
                None | Some(crate::control::TapFrame::Unsupported)
            );
        if !display && !decoded {
            return Ok(());
        }
        let began = Instant::now();
        let Some(stream) = self.device.as_mut().and_then(Device::changes) else {
            if decoded && display {
                self.skip(CalculatorSkip::Moving(DisplayWhy::NoChanges));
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
            DRAWN_OVER
        };
        let mut until = self.deadline.min(began + budget);
        // A late wake consumes the remaining decode allowance. Never
        // restart it from the time the worker next happens to run.
        let finish_by = self.deadline.min(until + seen::PAD_QUIET);
        if decoded && let Ok(Some(display)) = &mut end.display {
            display.read_before = Some(finish_by);
        }
        let mut finishing = None;
        let mut first = None;
        loop {
            if stream.has_changed().is_err()
                || self
                    .device
                    .as_mut()
                    .and_then(Device::changes)
                    .is_none_or(|live| !stream.same_channel(&live))
            {
                return Err(self.result_moved(ResultIssue::Channel));
            }
            let scene = *stream.borrow();
            // On a pulsing stream each complete picture can be younger
            // than 150 ms forever. Require identical app pixels over that
            // interval, or a single retained, fully decoded final picture.
            let flicker = self.is_flickering();
            // A quiet motion detector can miss small app changes. Keep a
            // full post-lift reference even when it reports no flicker.
            let clear = end
                .display
                .as_ref()
                .ok()
                .and_then(|d| d.as_ref()?.clear.as_ref());
            let pending = self.device.as_ref().and_then(Device::launch_frame_start);
            let sample = if flicker || decoded && display {
                self.display_sample(clear)
            } else {
                Err(DisplayWhy::NoSample)
            };
            if let Some((marker, pinned)) = finishing
                && (scene != pinned
                    || pending != Some(marker)
                    || !self.stationary_picture(marker)
                    || Instant::now() >= until
                    || sample.is_err() && !self.pending_keypad_output(clear, marker))
            {
                self.skip(CalculatorSkip::Moving(DisplayWhy::IncompleteFrame));
                end.display = Ok(None);
                return Ok(());
            }
            let why = match sample {
                Ok((mark, came, complete)) => {
                    let current = (scene, mark);
                    let (old, since) = first.get_or_insert((current, came));
                    if *old != current || came < *since {
                        (*old, *since) = (current, came);
                    }
                    if !scene.is_still {
                        DisplayWhy::NotStill
                    } else if finishing.is_some_and(|(marker, _)| marker != came)
                        || !complete && (flicker || pending.is_some())
                    {
                        DisplayWhy::IncompleteFrame
                    } else if since.elapsed() < seen::PAD_QUIET {
                        DisplayWhy::MarkUnstable
                    } else {
                        if let Ok(Some(display)) = &mut end.display {
                            display.settled = Some((mark, flicker));
                        }
                        return Ok(());
                    }
                }
                Err(why) => {
                    first = None;
                    if why == DisplayWhy::KeypadChanged && changed.is_none() {
                        *changed = self.current_picture();
                    }
                    if scene.is_still
                        && !flicker
                        && (!decoded || !display && self.result_frame().is_some())
                        && clear.is_none()
                    {
                        return Ok(());
                    }
                    why
                }
            };
            // Something else above the number never goes away by waiting. The
            // whole screen can be read while the last key still fades.
            if decoded
                && finishing.is_none()
                && began.elapsed() >= DRAWN_OVER
                && let Some(early) = self.drawn_over(end)
            {
                self.skip(CalculatorSkip::Moving(DisplayWhy::KeypadChanged));
                if changed.is_none() {
                    *changed = self.current_picture();
                }
                end.display = Ok(None);
                end.early = Some(early);
                return Ok(());
            }
            if Instant::now() >= until {
                // A changed key on an intermediate output is not the
                // sender's final picture. Finish only that already covered
                // marker, once. The final output still has to pass every
                // original control comparison and the full quiet period.
                if finishing.is_none()
                    && why == DisplayWhy::KeypadChanged
                    && let Some(marker) = pending
                    && marker.elapsed() >= seen::PAD_QUIET
                    && self.stationary_picture(marker)
                    && self.pending_keypad_output(clear, marker)
                    && Instant::now() < finish_by
                {
                    finishing = Some((marker, scene));
                    until = finish_by;
                    continue;
                }
                if display {
                    self.skip(CalculatorSkip::Moving(why));
                    end.display = Ok(None);
                }
                return Ok(());
            }
            // A short marker-to-decode interval can fit between two
            // ordinary polls. Keep the original result deadline.
            let poll = if pending.is_some()
                && matches!(why, DisplayWhy::IncompleteFrame | DisplayWhy::NoSample)
            {
                NOTICE / 4
            } else {
                NOTICE
            };
            self.hold(poll.min(until.saturating_duration_since(Instant::now())))
                .await
                .map_err(Unread::Refused)?;
            self.check_sequence_end(end, true)?;
        }
    }

    fn drawn_over(&self, end: &SequenceEnd) -> Option<Early> {
        let display = end.display.as_ref().ok()?.as_ref()?;
        let picture = self.device.as_ref()?.tap_frame();
        let TapFrame::Current { came, .. } = &picture else {
            return None;
        };
        let number = region(display.frame, display.size);
        let is_over = Some(*came) > self.last_up
            && self.is_live(*came)
            && display.clear.as_ref()?.is_drawn_over(&picture)
            // It has to be there to be compared later.
            && seen::region_same(&picture, &picture, number).is_some();
        is_over.then_some(Early { picture, number })
    }

    /// A picture that is new, or that is known to be the last one.
    pub(super) fn is_live(&self, came: Instant) -> bool {
        came.elapsed() < seen::PAD_QUIET || self.stationary_picture(came)
    }

    /// What the screen shows now: a picture that is new, or that the decoder knows
    /// to be the last one. News about the app is judged on its own, and often
    /// repeats after the picture, which does not make that any older.
    pub(super) fn newest_picture(&self) -> Option<TapFrame> {
        let device = self.device.as_ref()?;
        let picture = device.tap_frame();
        let TapFrame::Current { came, .. } = &picture else {
            return None;
        };
        let is_newest = Some(*came) > self.last_input
            && (came.elapsed() < seen::PAD_QUIET || device.stationary_frame(*came));
        is_newest.then_some(picture)
    }

    /// Two pictures differ where the number is. It takes no newest one to see that.
    pub(super) fn is_drawn_anew(&self, early: &Early) -> bool {
        let now = self.device.as_ref().map(Device::tap_frame);
        now.is_some_and(|now| seen::region_same(&early.picture, &now, early.number) == Some(false))
    }

    /// Whether the number still looks as it did right before the reading. A picture
    /// from after it has to show that, and without one it does not count.
    pub(super) async fn number_held(
        &mut self,
        early: &Early,
        ended: Instant,
    ) -> Result<bool, Unread> {
        let until = self.deadline.min(Instant::now() + PICTURE_AFTER);
        loop {
            let now = self.device.as_ref().map(Device::tap_frame);
            if let Some(now @ TapFrame::Current { came, .. }) = &now
                && (*came >= ended || self.newest_picture().is_some())
            {
                let same = seen::region_same(&early.picture, now, early.number);
                return Ok(same == Some(true));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            self.hold(NOTICE.min(left)).await.map_err(Unread::Refused)?;
        }
    }

    /// The same for the reading of a result that just ended. `None` if there was no
    /// video to go by.
    pub(super) async fn last_number_held(&mut self) -> Result<Option<bool>, Unread> {
        let Some((before, ended)) = self.number_before.take() else {
            return Ok(None);
        };
        let Some(before) = before else {
            return Ok(Some(false));
        };
        self.number_held(&before, ended).await.map(Some)
    }

    fn pending_keypad_output(&mut self, clear: Option<&snapshot::Clear>, marker: Instant) -> bool {
        let Some(frame @ TapFrame::Current { came, .. }) = self.result_picture() else {
            return false;
        };
        came < marker && clear.is_some_and(|guard| guard.pending_keypad(frame))
    }

    // The next marker may overtake the decoder while AX or the closing
    // process query is in flight. Only finish that one sender-confirmed
    // picture. It must match the original scene, channel and settled mark.
    async fn same_display(&mut self, display: &Display) -> Result<(), DisplayWhy> {
        let Some((before, required_complete)) = display.settled else {
            return (!self.is_flickering())
                .then_some(())
                .ok_or(DisplayWhy::NotStill);
        };
        let (scene, stream) = self.watched_still().ok_or(DisplayWhy::NotStill)?;
        let pending = self.device.as_ref().and_then(Device::launch_frame_start);
        let mut waited = false;
        loop {
            let sample = self.display_sample(display.clear.as_ref());
            if waited
                && (self.device.as_ref().and_then(Device::launch_frame_start) != pending
                    || pending.is_none_or(|start| start.elapsed() >= seen::PAD_QUIET))
            {
                return Err(DisplayWhy::IncompleteFrame);
            }
            if !self.same_video(None, &Some((scene, stream.clone()))) {
                return Err(DisplayWhy::SceneChanged);
            }
            match sample {
                Ok((mark, _, _)) if mark != before => return Err(DisplayWhy::MarkUnstable),
                Ok((_, came, complete))
                    if pending.is_none_or(|start| start == came)
                        && (complete
                            || pending.is_none()
                                && !required_complete
                                && !self.is_flickering()) =>
                {
                    return Ok(());
                }
                Err(why) if why != DisplayWhy::NoSample => return Err(why),
                _ => {}
            }
            let why = sample.err().unwrap_or(DisplayWhy::IncompleteFrame);
            let start = pending.ok_or(why)?;
            let until = self.deadline.min(start + seen::PAD_QUIET);
            if start > Instant::now()
                || Instant::now() >= until
                || self.device.as_ref().and_then(Device::launch_frame_start) != pending
            {
                return Err(why);
            }
            waited = true;
            self.hold((NOTICE / 4).min(until.saturating_duration_since(Instant::now())))
                .await
                .map_err(|_| DisplayWhy::Expired)?;
        }
    }

    pub(super) async fn ask_number(&mut self, handle: &[u8]) -> Result<Option<String>, Reason> {
        let Some(device) = self.device.as_mut() else {
            return Ok(None);
        };
        let limit = Duration::from_millis(500);
        let began = Instant::now();
        let answer = tokio::select! {
            biased;
            () = over(self.turn.clone(), self.closing.clone()) => return Err(Reason::Interrupted),
            answer = timeout(limit, device.element_identifier(handle)) => answer.ok().flatten(),
        };
        self.last_call = Instant::now();
        Ok(answer.filter(|_| began.elapsed() < limit))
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
        if let Err(why) = self.same_display(&display).await {
            self.skip(CalculatorSkip::Moving(why));
            return Ok(None);
        }
        self.check_sequence_end(end, true)?;
        self.still_wanted().map_err(Unread::Refused)?;
        let video = self.watched_still();
        if video.is_none() && self.scene().is_some() {
            self.skip(CalculatorSkip::Moving(DisplayWhy::NotStill));
            return Ok(None);
        }
        let began = Instant::now();
        // The last video check can itself wait for a decoder output.
        if display.read_before.is_some_and(|until| began >= until) {
            self.skip(CalculatorSkip::Moving(DisplayWhy::Expired));
            return Ok(None);
        }
        let answer = self.ask_number(&display.handle).await;
        let answer = answer.map_err(Unread::Refused)?;
        let took = began.elapsed();
        self.check_sequence_end(end, true)?;
        let Some(id) = answer.filter(|id| numeric_identifier(id)) else {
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
        let checked = if !still {
            Err(DisplayWhy::SceneChanged)
        } else if display.began.elapsed() > self.limits.seen {
            Err(DisplayWhy::Expired)
        } else {
            self.same_display(&display).await
        };
        if let Err(why) = checked {
            self.skip(CalculatorSkip::Moving(why));
            return Ok(None);
        }
        self.check_sequence_end(end, true)?;
        self.still_wanted().map_err(Unread::Refused)?;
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
        // Do not rebase AC on a picture that arrived after the closing check.
        if let (Some(clear), Some((frame, _))) = (display.clear, display.settled) {
            self.offer_clear(clear, &result, how, display.view, began, frame);
        }
        Ok(Some((result, Some(front))))
    }
}
