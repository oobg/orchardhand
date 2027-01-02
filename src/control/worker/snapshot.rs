//! The listener generation, rather than elapsed time, limits a public
//! screen and the separate candidate for a repeated button.

use super::*;
use crate::control::{PermitWhy, RepeatWhy};

// The isolated reply is never a reusable screen. Only a previously
// identified All Clear with unchanged keypad pixels can be offered once.
pub(super) struct Clear {
    pad: Tree,
    keypad: Band,
    isolated_keypad: bool,
    toolbar: Option<Toolbar>,
    stream: Changes,
    reported: bool,
    /// What the bands were marked on. It also tells whether the sum is drawn yet,
    /// so that a reading can begin early, and `--timing` measures with it.
    picture: crate::control::TapFrame,
}

struct Band {
    region: seen::Region,
    pixels: seen::FrameMark,
}

impl Band {
    fn matches(&self, frame: &crate::control::TapFrame) -> bool {
        seen::mark_region(frame.clone(), self.region) == Some(self.pixels)
    }
}

pub(super) struct Toolbar {
    bands: Vec<Band>,
    combined: bool,
}

impl Toolbar {
    pub(super) fn matches(&self, frame: &crate::control::TapFrame) -> bool {
        self.bands.iter().all(|band| band.matches(frame))
    }
}

impl Clear {
    pub(super) fn look(&self) -> pads::PadLook {
        let toolbar = self.toolbar.iter().flat_map(|toolbar| &toolbar.bands);
        pads::PadLook {
            kind: crate::control::PadKind::Settle,
            reference: pads::picture_of(&self.picture),
            first: None,
            last: None,
            regions: toolbar
                .chain([&self.keypad])
                .map(|band| band.region)
                .collect(),
            keys: pads::centers(&self.pad),
            trace: Default::default(),
        }
    }

    fn matches(&self, frame: &crate::control::TapFrame) -> bool {
        self.keypad.matches(frame) && self.toolbar.as_ref().is_none_or(|band| band.matches(frame))
    }

    // Only a keypad redraw can outlast the normal settling window. A
    // toolbar change, an unsplit toolbar or a different decoder cannot
    // buy time even if the last output would restore the original pixels.
    pub(super) fn pending_keypad(&self, frame: crate::control::TapFrame) -> bool {
        self.isolated_keypad
            && self.keypad.region.top >= crate::control::TOP_EDGE
            && self
                .toolbar
                .as_ref()
                .is_none_or(|guard| guard.matches(&frame))
            && seen::mark_region(frame, self.keypad.region).is_some_and(|mark| {
                mark.same_source(self.keypad.pixels) && mark != self.keypad.pixels
            })
    }

    /// Whether something else is clearly drawn above or beside the number, such
    /// as the sum that led to it. That stays, so these controls cannot be the
    /// same again however long anybody waits.
    pub(super) fn is_drawn_over(&self, frame: &crate::control::TapFrame) -> bool {
        let bands = self.toolbar.iter().flat_map(|toolbar| &toolbar.bands);
        { bands }.any(|band| seen::region_same(&self.picture, frame, band.region) == Some(false))
    }

    // Compare every control against the original scan, including buttons
    // above AC. A new button can appear below the original controls,
    // so the post-lift mark must extend to the bottom of the picture.
    pub(super) fn display_mark(
        &self,
        frame: crate::control::TapFrame,
        stream: &Changes,
    ) -> Result<seen::FrameMark, crate::control::DisplayWhy> {
        use crate::control::DisplayWhy;
        if !stream.same_channel(&self.stream) {
            return Err(DisplayWhy::ChannelChanged);
        }
        if !self.matches(&frame) {
            return Err(DisplayWhy::KeypadChanged);
        }
        seen::mark(frame).ok_or(DisplayWhy::NoSample)
    }
}

pub(super) struct Button {
    pub screen: Snapshot,
    pub(super) clear_only: bool,
    pub(super) renewed: bool,
    pub(super) stationary: bool,
    /// None before the first tap on a screen delivered to this reader.
    pub id: Option<String>,
    /// A frame from before selection cannot authorize the first contact
    /// on a delivered Calculator map. Consumed by the first actual down.
    pub selected_at: Option<Instant>,
}

#[derive(Clone, PartialEq)]
pub(super) struct View {
    pub source: u64,
    pub app_changes: u64,
    pub layout: u64,
    pub front: Front,
}

// A missing report is safe only when the delivered result never relied on it.
#[derive(Clone, Copy, PartialEq)]
enum ResultBounds {
    Monitored,
    Reported,
}

pub(super) struct Snapshot {
    /// A scheduled refresh has no caller or screen ID to acknowledge. It
    /// must be delivered and acknowledged before it can authorize a tap.
    pub refreshed: bool,
    // A direction received during this very request. Never transferable
    // to a subsequent read, an input or another reader.
    pub(super) joined: Option<std::sync::Weak<Turn>>,
    result_bounds: Option<ResultBounds>,
    // The standard app mark omits the sharing indicator. A toolbar
    // extending into that strip must still match through dispatch.
    toolbar: Option<Toolbar>,
    view: View,
    reader: String,
    keep_out: Vec<String>,
    began: Instant,
    video: Option<(Scene, Changes)>,
    frame: Option<seen::FrameMark>,
    /// Only as a mark. A quick reading has none.
    pub(super) number: Option<u64>,
    pub(super) tree: Tree,
}

pub(super) fn eligible(how: &Read) -> bool {
    how.quick && !how.is_part && !how.is_result && how.gone.is_empty()
}

/// A redacted field still disqualifies the whole reading. Check before
/// projecting a Calculator pad, since projection would erase the marker.
fn public(tree: &Tree) -> Option<()> {
    if tree.repeats_withheld {
        return None;
    }
    for e in &tree.elements {
        if e.kind.is_field()
            || e.kind == tree::Kind::Key
                && !crate::elements::calculator_key(tree, e)
                && !crate::elements::calculator_extra(tree, e)
            || e.value_status == tree::ValueStatus::Withheld
            || !e.withheld.is_empty()
        {
            return None;
        }
    }
    Some(())
}

fn public_copy(tree: &mut Tree) -> Option<Tree> {
    public(tree)?;
    Some(copy_without_handles(tree, false))
}

// Home widgets can have unknown traits. Preserve only their already
// redacted presentation for repeated reads of a monitored Home screen.
// A redacted presentation is never a candidate for input.
fn screen_copy(tree: &mut Tree) -> Option<Tree> {
    if tree.front != Some(Front::Home) {
        return public_copy(tree);
    }
    if !tree.is_known_screen()
        || tree.repeats_withheld
        || tree.elements.iter().any(|e| {
            e.kind.is_field()
                || e.kind == tree::Kind::Key
                || e.value_status == tree::ValueStatus::Withheld && e.value.is_some()
                || e.withheld.iter().any(|what| match *what {
                    "name" => e.name.is_some(),
                    "identifier" => e.identifier.is_some(),
                    _ => true,
                })
        })
    {
        return None;
    }
    Some(copy_without_handles(tree, false))
}

// Only the caller owns the handles. Clone the metadata separately so no
// handle buffer or (for a quick projection) identifier is copied and freed.
pub(super) fn copy_without_handles(tree: &mut Tree, quick: bool) -> Tree {
    let elements = std::mem::take(&mut tree.elements);
    let mut copy = if quick {
        tree.redeliver()
    } else {
        tree.clone()
    };
    tree.elements = elements;
    copy.elements = tree
        .elements
        .iter_mut()
        .map(|e| {
            let handle = e.handle.take();
            let identifier = if quick { e.identifier.take() } else { None };
            let mut clean = e.clone();
            e.handle = handle;
            if quick {
                e.identifier = identifier;
            }
            clean.percent = None;
            clean
        })
        .collect();
    copy
}

impl Button {
    pub(super) fn lost_result_view(&self, how: &Read, view: Option<&View>) -> bool {
        self.id.is_none()
            && self.screen.result_bounds.is_some()
            && self.screen.delivered()
            && self.screen.matches(how)
            && view != Some(&self.screen.view)
    }

    /// Why [`Worker::map_ready`] did not find it ready.
    pub(super) fn why_unused(&self) -> MapUnused {
        let is_over = |at: Instant| at.elapsed() >= Duration::from_millis(60);
        if self.screen.frame.is_none() {
            MapUnused::NoPicture
        } else if self.selected_at.is_some_and(is_over) {
            MapUnused::Late
        } else {
            MapUnused::NotCurrent
        }
    }

    pub(super) fn is_result(&self) -> bool {
        self.screen.result_bounds.is_some()
    }

    /// Only a delivered result can attest to AC after the last digit.
    /// Both the moving and stationary paths check the same picture,
    /// stream and listener through dispatch.
    pub(super) fn result_clear(&self) -> Option<layout::Contact> {
        self.screen.result_bounds?;
        self.map_clear(self.selected_at?)
    }

    // A public map can also supply AC. Only a delivered result can
    // promote that contact to stationary or renew it after a change.
    pub(super) fn map_clear(&self, selected: Instant) -> Option<layout::Contact> {
        let tree = &self.screen.tree;
        if tree.screen.direction() != Ok(Orientation::Portrait)
            || !tree
                .elements
                .iter()
                .any(|e| self.id.as_ref() == Some(&e.id) && crate::elements::all_clear(tree, e))
        {
            return None;
        }
        Some(layout::Contact {
            screen: tree.screen.clone(),
            frame: self.screen.frame?,
            after: selected,
            until: selected + Duration::from_millis(if self.stationary { 450 } else { 60 }),
            live: self.screen.result_bounds == Some(ResultBounds::Reported),
            clear: true,
            stationary_since: self.stationary.then_some(self.screen.began),
            confirmed: None,
            timed_out: false,
        })
    }
}

impl Snapshot {
    fn matches(&self, how: &Read) -> bool {
        eligible(how) && self.reader == how.reader && self.keep_out == how.keep_out
    }

    pub(super) fn agrees(&self, tree: &Tree) -> bool {
        tree.is_known_screen()
            && self.tree.front == tree.front
            && self.tree.screen == tree.screen
            && self.tree.elements == tree.elements
    }

    /// The same, except that the elements may be somewhere else.
    fn agrees_but_for_places(&self, tree: &Tree) -> bool {
        let (old, new) = (&self.tree.elements, &tree.elements);
        tree.is_known_screen()
            && self.tree.front == tree.front
            && self.tree.screen == tree.screen
            && old.len() == new.len()
            && old.iter().zip(new).all(|(old, new)| {
                let mut old = old.clone();
                (old.frame, old.tap) = (new.frame, new.tap);
                old == *new
            })
    }

    /// In what, once they do not agree. Never tells what was read.
    fn differs(&self, tree: &Tree) -> MapDiffers {
        let (old, new) = (&self.tree.elements, &tree.elements);
        let mut all = MapDiffers {
            screen: self.tree.screen != tree.screen,
            count: old.len() != new.len(),
            ..MapDiffers::default()
        };
        if !all.count {
            for (a, b) in old.iter().zip(new).filter(|(a, b)| a != b) {
                let kind = a.kind != b.kind;
                let place = a.frame != b.frame || a.tap != b.tap;
                let name = a.name != b.name;
                let value = a.value != b.value || a.value_status != b.value_status;
                let state = a.on != b.on || a.enabled != b.enabled || a.focused != b.focused;
                let identifier = a.identifier != b.identifier;
                if place {
                    let moved = if crate::elements::calculator_key(tree, b) {
                        &mut all.moved_keys
                    } else if crate::elements::calculator_clear(tree, b) {
                        &mut all.moved_clear
                    } else {
                        &mut all.moved_others
                    };
                    let moved = moved.get_or_insert_default();
                    moved.count = moved.count.saturating_add(1);
                    moved.tenths = moved.tenths.max(tenths(a, b));
                }
                all.kind |= kind;
                all.place |= place;
                all.name |= name;
                all.value |= value;
                all.state |= state;
                all.identifier |= identifier;
                if !(kind || name || value || state) {
                    // These explain more that differs. A place does not.
                    let mut old = a.clone();
                    (old.frame, old.tap) = (b.frame, b.tap);
                    old.identifier.clone_from(&b.identifier);
                    all.other |= old != *b;
                }
            }
        }
        all.other |= all == MapDiffers::default();
        all
    }

    pub(super) fn delivered(&self) -> bool {
        !self.refreshed && self.tree.told.is_set()
    }
}

/// How far apart the same element is in two readings, in tenths of a point.
fn tenths(a: &tree::Element, b: &tree::Element) -> u32 {
    let edges = |f: tree::Frame| [f.x, f.y, f.x + f.width, f.y + f.height];
    let frames = a.frame.zip(b.frame).map(|(a, b)| (edges(a), edges(b)));
    let taps = a.tap.zip(b.tap);
    let frames = frames.into_iter().flat_map(|(a, b)| a.into_iter().zip(b));
    let taps = taps.into_iter().flat_map(|(a, b)| [(a.x, b.x), (a.y, b.y)]);
    let most = frames.chain(taps).map(|(a, b)| (a - b).abs());
    (most.fold(0., f64::max) * 10.).ceil() as u32
}

pub(super) fn reusable(tree: &Tree, picked: &tree::Element) -> bool {
    (picked.kind == tree::Kind::Button || crate::elements::calculator_key(tree, picked))
        && picked.name.is_some()
        && !crate::elements::calculator_clear(tree, picked)
        && !is_read_twice(tree, picked, true)
        && !tree
            .elements
            .iter()
            .any(|e| !e.withheld.is_empty() || e.value_status == tree::ValueStatus::Withheld)
}

// Project the new reading exactly as we did for an isolated result.
// This keeps the comparison of the app, bounds and every keypad key
// without retaining display text or a device handle.
fn clear_pad(tree: &mut Tree) -> Option<Tree> {
    let key = tree
        .elements
        .iter()
        .find(|e| crate::elements::all_clear(tree, e))?;
    tree.point_of(key).ok()?;
    if !(crate::control::TOP_EDGE..1.).contains(&(key.frame?.y / tree.screen.height?)) {
        return None;
    }
    let key_id = key.id.clone();
    let mut pad = public_copy(tree)?;
    pad.elements
        .retain(|e| crate::elements::calculator_key(tree, e) || key_id == e.id);
    for element in &mut pad.elements {
        element.identifier = None;
    }
    Some(pad)
}

impl<C: Connect> Worker<C> {
    // A direct list can confirm a delivered result, but cannot establish
    // a new listener epoch for it. Selection still rechecks the pixels.
    pub(super) async fn retain_result(&mut self, front: Option<&Front>) {
        // A direct answer may beat the next heartbeat. Wait only for an
        // overdue publication on the original, still reconciled channel.
        // Never bridge a gap, a moving view, or a new layout/app epoch.
        let result = self
            .button
            .as_ref()
            .map(|b| &b.screen)
            .or(self.reader.state.ax.as_ref());
        if let Some(screen) = result
            && screen.delivered()
            && screen.result_bounds.is_some()
            && front == Some(&screen.view.front)
            && let Some(device) = &mut self.device
            && let Some(rev) = device.front_revision()
            && rev.source == screen.view.source
            && rev.app_changes == screen.view.app_changes
            && rev.screen == Some(screen.view.layout)
            && rev.last.as_deref() == front
            && !rev.unclear
            && !rev.provisional
            && let Some(mut beats) = device.fronts()
            && beats.borrow_and_update().as_ref().is_some_and(|h| {
                Some(&h.front) == front
                    && h.moving_since.is_none()
                    && h.asked.elapsed() > self.limits.unseen
            })
        {
            let _ = timeout(Duration::from_millis(80), beats.changed()).await;
        }
        let view = self.monitored().filter(|v| {
            Some(&v.front) == front
                && matches!(&v.front, Front::App(id) if id == crate::elements::CALCULATOR)
        });
        let valid = |screen: &Snapshot| {
            screen.result_bounds.is_some()
                && screen.delivered()
                && Some(&screen.view) == view.as_ref()
        };
        self.button = self
            .button
            .take()
            .filter(|b| b.id.is_none() && valid(&b.screen));
        self.reader.state.ax = self.reader.state.ax.take().filter(valid);
    }

    pub(super) fn clear_evidence(
        &mut self,
        tree: &mut Tree,
        picture: Option<(crate::control::TapFrame, Changes)>,
        mut display: Option<tree::Frame>,
    ) -> Option<Clear> {
        if !self.reader.managed || tree.screen.direction() != Ok(Orientation::Portrait) {
            return None;
        }
        let pad = clear_pad(tree)?;
        // AC need not be the first row. Bound every control in the
        // original reading, before projection drops auxiliary buttons.
        // Only an empty strip below them can redraw the Home indicator.
        let height = tree.screen.height?;
        let mut top = 1_f64;
        let mut bottom = crate::control::BOTTOM_EDGE;
        for key in tree
            .elements
            .iter()
            .filter(|key| matches!(key.kind, tree::Kind::Key | tree::Kind::Button))
        {
            let Some(frame) = key.frame else {
                display = None;
                (top, bottom) = (0., 1.);
                break;
            };
            // Only the unique numeric display from this same scan may
            // separate two bands. Even a partial overlap vetoes the cut.
            display =
                display.filter(|d| frame.y + frame.height <= d.y || frame.y >= d.y + d.height);
            top = top.min(frame.y / height).max(0.);
            bottom = bottom.max((frame.y + frame.height) / height).min(1.);
        }
        let (picture, stream) = picture.or_else(|| self.pad_picture())?;
        let band = |region| {
            Some(Band {
                region,
                pixels: seen::mark_region(picture.clone(), region)?,
            })
        };
        // Keep the toolbar even above TOP_EDGE. Only pixels inside the
        // display rectangle can change, never the rest of the same rows.
        // Invalid bounds veto the cut, never the evidence. Dropping
        // Clear would let the identifier bypass the original controls.
        let width = tree.screen.width?;
        let toolbar = if let Some(d) = display.filter(|d| {
            d.x >= 0.
                && d.width > 0.
                && d.x + d.width <= width
                && top < d.y / height
                && (d.y + d.height) / height < bottom
        }) {
            let left = d.x / width;
            let right = (d.x + d.width) / width;
            let first = d.y / height;
            let last = (d.y + d.height) / height;
            let mut guards = vec![band(seen::Region::rows(top, first))?];
            for (left, right) in [(0., left), (right, 1.)] {
                if left < right {
                    guards.push(band(seen::Region {
                        left,
                        top: first,
                        right,
                        bottom: last,
                    })?);
                }
            }
            top = last;
            Some(Toolbar {
                bands: guards,
                combined: false,
            })
        } else {
            None
        };
        let keypad = band(seen::Region::rows(top, bottom))?;
        let reported = match self.device.as_ref()?.input_surface() {
            Some((front, size)) if Some(&front) == tree.front.as_ref() && size == tree.screen => {
                true
            }
            Some(_) => return None,
            None => false,
        };
        Some(Clear {
            pad,
            keypad,
            // With or without a toolbar, the keypad band must start
            // below the display. A failed cut keeps all controls in one
            // band for exact comparisons, never for a late redraw.
            isolated_keypad: display.is_some_and(|d| top >= (d.y + d.height) / height),
            toolbar,
            stream,
            reported,
            picture,
        })
    }

    // Bind the post-lift comparison and the original pad comparison to
    // one decoded picture, including its generation and receipt time.
    pub(super) fn same_keypad(&mut self, clear: &Clear, expected: seen::FrameMark) -> bool {
        self.watched_still()
            .is_some_and(|(_, live)| live.same_channel(&clear.stream))
            && self.result_picture().is_some_and(|picture| {
                seen::mark(picture.clone()) == Some(expected) && clear.matches(&picture)
            })
    }

    pub(super) fn offer_clear(
        &mut self,
        mut clear: Clear,
        result: &Tree,
        how: &Read,
        view: View,
        began: Instant,
        frame: seen::FrameMark,
    ) {
        let key = Read {
            quick: true,
            is_result: false,
            ..how.clone()
        };
        if !self.same_keypad(&clear, frame) {
            self.skip(CalculatorSkip::Ac(SkipReason::Pixels));
            return;
        }
        let Some(mut screen) =
            self.remember_map(&key, &mut clear.pad, Some(view), began, Some(frame))
        else {
            self.skip(CalculatorSkip::Ac(SkipReason::Monitor));
            return;
        };
        screen.result_bounds = Some(match self.device.as_ref().and_then(Device::input_surface) {
            Some((front, size)) if front == screen.view.front && size == clear.pad.screen => {
                ResultBounds::Reported
            }
            None if !clear.reported => ResultBounds::Monitored,
            _ => {
                self.skip(CalculatorSkip::Ac(SkipReason::Bounds));
                return;
            }
        });
        // Without a safe display cut, the keypad comparison also covers
        // any controls above the app mark. Keep it through AC dispatch.
        screen.toolbar = clear.toolbar.or_else(|| {
            (clear.keypad.region.top < crate::control::TOP_EDGE).then(|| Toolbar {
                bands: vec![clear.keypad],
                combined: true,
            })
        });
        screen.tree.told = result.told.clone();
        self.button = Some(Button {
            screen,
            clear_only: true,
            renewed: false,
            stationary: false,
            id: None,
            selected_at: None,
        });
    }

    // Only an explicit All Clear can earn one further selection. A new
    // post-lift picture must independently match the entire key region.
    // Never renew C, a sent-only tap, or a previous renewal.
    pub(super) fn renew_clear(&mut self, mut clear: Clear, how: &Read) {
        let Some(old) = self.button.take() else {
            return;
        };
        if old.renewed
            || !old.screen.delivered()
            || self.monitored().as_ref() != Some(&old.screen.view)
            || self.last_up.is_none()
            || self
                .watched_still()
                .is_none_or(|(scene, _)| scene.changed < self.last_up)
            || old.screen.result_bounds == Some(ResultBounds::Reported) && !clear.reported
        {
            return;
        }
        let Some(frame) = self.stationary_mark() else {
            return;
        };
        clear.toolbar = old.screen.toolbar.or(clear.toolbar);
        self.offer_clear(
            clear,
            &old.screen.tree,
            how,
            old.screen.view,
            Instant::now(),
            frame,
        );
        if let Some(button) = &mut self.button {
            button.renewed = true;
        }
    }

    pub(super) fn remember_result(
        &mut self,
        how: &Read,
        read: &mut Glance,
        began: Instant,
        frame: Option<seen::FrameMark>,
    ) {
        let Some(quick) = &mut read.quick else { return };
        if !read.tree.is_known_screen()
            || public(&read.tree).is_none()
            || read.tree.app != quick.app
            || read.tree.elements.len() != quick.elements.len()
            || read
                .tree
                .elements
                .iter()
                .zip(&quick.elements)
                .any(|(full, short)| {
                    full.kind != short.kind
                        || full.name != short.name
                        || short.value.is_some() && full.value != short.value
                })
        {
            return;
        }
        let key = Read {
            quick: true,
            is_result: false,
            ..how.clone()
        };
        let view = self.reading_view.clone();
        if let Some(mut snapshot) = self.remember_map(&key, quick, view, began, frame) {
            // Never authorize a tap with a result the caller did not receive.
            snapshot.tree.told = read.tree.told.clone();
            snapshot.number = display::number(&read.tree)
                .and_then(|e| e.identifier.as_deref())
                .filter(|id| display::numeric_identifier(id))
                .map(tree::hidden_mark);
            if how.is_result
                && let Some(frame) = snapshot.frame
            {
                snapshot.result_bounds =
                    Some(match self.device.as_ref().and_then(Device::input_surface) {
                        Some((front, size))
                            if front == snapshot.view.front && size == quick.screen =>
                        {
                            ResultBounds::Reported
                        }
                        Some(_) => {
                            self.reader.state.layouts.invalidate(PadGone::Bounds);
                            return;
                        }
                        None => ResultBounds::Monitored,
                    });
                self.reader.state.layouts.result(quick, frame);
            }
            self.reader.state.ax = Some(snapshot);
        }
    }

    /// The listener can finish its first process list while AX is reading.
    /// Require a heartbeat before the dump and an uninterrupted generation
    /// from submission through reconciliation, with the same foreground.
    pub(super) fn reconciled_during_read(
        &mut self,
        start: &crate::control::FrontRevision,
        before: &Front,
    ) -> Option<View> {
        // Only a first publication can qualify. A previous baseline lost
        // to a touch, switch or gap needs fresh evidence after that event.
        if !matches!(before, Front::App(_) | Front::Home)
            || start.screen.is_some()
            || start.last.is_some()
            || start.gaps != 0
            || start.unclear
            || start.provisional
        {
            return None;
        }
        let now = self.device.as_ref()?.front_revision()?;
        if now.first_beat?.0 > self.earliest_dump? {
            return None;
        }
        self.monitored_screen().filter(|view| {
            view.front == *before
                && view.source == start.source
                && view.layout == start.changes
                && view.app_changes == start.app_changes
        })
    }

    pub(super) async fn first_view_after_read(
        &mut self,
        start: &crate::control::FrontRevision,
        before: &Front,
    ) -> Option<View> {
        let now = self.device.as_ref()?.front_revision()?;
        if now.first_beat?.0 > self.earliest_dump?
            || now.source != start.source
            || now.changes != start.changes
            || now.gaps != 0
            || start.last.is_some()
        {
            return None;
        }
        if now.last.is_none()
            && let Some(mut fronts) = self.device.as_mut()?.fronts()
        {
            let _ = timeout(PICTURE_AFTER, fronts.wait_for(Option::is_some)).await;
        }
        self.reconciled_during_read(start, before)
    }

    /// The first text read starts the listener itself. Its first heartbeat
    /// must predate the data, and nothing may have changed since. This only
    /// nominates a candidate. Delivery requires the reconciled live view.
    fn initial_home(&self) -> Option<View> {
        let revision = self.device.as_ref()?.front_revision()?;
        let (on, layout) = revision.first_beat?;
        if on > self.earliest_dump?
            || revision.changes != layout
            || revision.app_changes != 0
            || revision.unclear
            || revision.provisional
            || revision
                .last
                .as_deref()
                .is_some_and(|front| *front != Front::Home)
        {
            return None;
        }
        Some(View {
            source: revision.source,
            app_changes: 0,
            layout,
            front: Front::Home,
        })
    }

    pub(super) fn remember_view(
        &mut self,
        how: &Read,
        tree: &mut Tree,
        view: Option<View>,
        began: Instant,
    ) -> Option<Snapshot> {
        self.remember_map(how, tree, view, began, None)
    }

    fn remember_map(
        &mut self,
        how: &Read,
        tree: &mut Tree,
        view: Option<View>,
        began: Instant,
        frame: Option<seen::FrameMark>,
    ) -> Option<Snapshot> {
        let view = match view {
            Some(view) if self.monitored_screen().as_ref() == Some(&view) => view,
            None if tree.front == Some(Front::Home) => self.initial_home()?,
            _ => return None,
        };
        if !eligible(how) || tree.front.as_ref() != Some(&view.front) || !tree.is_known_screen() {
            return None;
        }
        let frame = frame.filter(|_| tree.screen.orientation == Some(Orientation::Portrait));
        if frame.is_some() && self.calculator_frame() != frame && self.result_frame() != frame
            || frame.is_none() && self.is_flickering()
        {
            return None;
        }
        let video = match self.device.as_mut()?.changes() {
            None => None,
            Some(_) => {
                let (scene, changes) = self.watched_still()?;
                if scene.last_moved().is_some_and(|at| at >= began) {
                    return None;
                }
                Some((scene, changes))
            }
        };
        Some(Snapshot {
            refreshed: false,
            joined: None,
            result_bounds: None,
            toolbar: None,
            view,
            reader: how.reader.clone(),
            keep_out: how.keep_out.clone(),
            began,
            video,
            frame,
            number: None,
            tree: screen_copy(tree)?,
        })
    }

    fn view_is_current(&mut self, cached: &Snapshot) -> bool {
        self.current_since(cached, None)
    }

    fn same_toolbar(&self, screen: &Snapshot) -> bool {
        screen.toolbar.as_ref().is_none_or(|band| {
            self.device
                .as_ref()
                .is_some_and(|device| band.matches(&device.tap_frame()))
        })
    }

    fn current_since(&mut self, cached: &Snapshot, selected_at: Option<Instant>) -> bool {
        if self.look_after.is_some() || self.monitored_screen().as_ref() != Some(&cached.view) {
            return false;
        }
        if !self.same_toolbar(cached) {
            return false;
        }
        // At selection this sends the delivered map to recheck_map for
        // an AX comparison. Once permission is underway a loss vetoes it.
        if cached.result_bounds == Some(ResultBounds::Reported)
            && self
                .device
                .as_ref()
                .and_then(Device::input_surface)
                .is_none()
        {
            return false;
        }
        // Before the first contact an uninterrupted decoder and identical
        // app pixels can cover a pulsing status bar or a pending sender
        // report. Across inputs always require the original dated span.
        if cached.frame.is_some() && self.last_input.is_none_or(|at| at < cached.began) {
            return cached.began.elapsed() <= self.limits.seen
                && (self.calculator_frame_after(selected_at) == cached.frame
                    || cached.result_bounds.is_some()
                        && selected_at.is_none()
                        && (self.result_frame() == cached.frame
                            || cached
                                .frame
                                .is_some_and(|frame| self.pending_clear_frame(frame))))
                && self.same_video(None, &cached.video)
                && self.monitored_screen().as_ref() == Some(&cached.view);
        }
        selected_at.is_none()
            && !self.is_flickering()
            && self.same_video(Some(cached.began), &cached.video)
    }

    /// A fresh selection needs an unchanged scene through permission.
    /// Reusing one across inputs also requires continuous, dated coverage.
    pub(super) fn same_video(
        &mut self,
        reuse_since: Option<Instant>,
        video: &Option<(Scene, Changes)>,
    ) -> bool {
        match (video, self.device.as_mut().and_then(Device::changes)) {
            (None, None) => true,
            (Some((scene, old)), Some(rx)) => {
                // Video cannot distinguish a display redraw from a moved key.
                old.same_channel(&rx)
                    && rx.has_changed().is_ok()
                    && *rx.borrow() == *scene
                    && reuse_since.is_none_or(|began| {
                        self.device
                            .as_ref()
                            .and_then(Device::video_span)
                            .is_some_and(|(from, through)| {
                                from <= began
                                    && through >= began
                                    && through.elapsed() <= PICTURE_AFTER
                            })
                    })
            }
            _ => false,
        }
    }

    /// Which part of a comparison failed, in the order in which it is made.
    pub(super) fn why_not_repeated(&mut self, cached: &Snapshot) -> RepeatWhy {
        use crate::control::TapFrame;
        if self.look_after.is_some() {
            return RepeatWhy::Unsure;
        }
        if self.monitored_screen().as_ref() != Some(&cached.view) {
            return RepeatWhy::View;
        }
        if cached.began.elapsed() > self.limits.seen {
            return RepeatWhy::Age;
        }
        if let Some((scene, old)) = &cached.video {
            let live = self.device.as_mut().and_then(Device::changes);
            let Some(live) =
                live.filter(|live| old.same_channel(live) && live.has_changed().is_ok())
            else {
                return RepeatWhy::Channel;
            };
            if *live.borrow() != *scene {
                return RepeatWhy::Scene;
            }
        }
        let Some(device) = &self.device else {
            return RepeatWhy::NoPicture;
        };
        if cached.result_bounds == Some(ResultBounds::Reported) && device.input_surface().is_none()
        {
            return RepeatWhy::Bounds;
        }
        let frame = device.tap_frame();
        if !matches!(frame, TapFrame::Current { .. }) {
            return RepeatWhy::NoPicture;
        }
        if !self.same_toolbar(cached) {
            return RepeatWhy::Bounds;
        }
        match seen::mark(frame) == cached.frame {
            true => RepeatWhy::Unproven,
            false => RepeatWhy::Picture,
        }
    }

    pub(super) fn can_repeat(&mut self, button: &Button) -> bool {
        if button.stationary {
            return button.result_clear().is_some()
                && self.current_since(&button.screen, None)
                && (self.keypad_contact.as_ref().is_some_and(|contact| {
                    // During permission only, a packet may overtake the
                    // decoder. current_since still checks every pixel, the
                    // scene and both channels. check_layout requires a
                    // complete picture again before the actual down.
                    contact.confirmed.is_some() && Some(contact.frame) == button.screen.frame
                }) || self
                    .contact_mark()
                    .is_some_and(|mark| Some(mark) == button.screen.frame)
                    || self.same_video(Some(button.screen.began), &button.screen.video));
        }
        self.current_since(&button.screen, button.selected_at)
    }

    pub(super) fn delivered_button(&mut self) -> Option<Button> {
        self.reader
            .state
            .ax
            .take()
            .filter(Snapshot::delivered)
            .filter(|screen| screen.view.front != Front::Home || public(&screen.tree).is_some())
            .map(|screen| Button {
                screen,
                clear_only: false,
                renewed: false,
                stationary: false,
                id: None,
                selected_at: None,
            })
    }

    pub(super) fn calculator_map(&self, button: &Button, how: &Read) -> bool {
        button.id.is_none()
            && button.screen.matches(how)
            && self.prepared_view.as_ref() == Some(&button.screen.view)
            && matches!(&button.screen.view.front, Front::App(app) if app == crate::elements::CALCULATOR)
    }

    /// A recent pre-switch frame can match exactly while an app notification
    /// is in flight. Wait briefly for the existing decoder, never request a
    /// key frame or relax the lower bound during permission and dispatch.
    pub(super) async fn map_ready(&mut self, button: &mut Button) -> Result<bool, Reason> {
        if button.screen.frame.is_none() {
            return Ok(false);
        }
        let after = Instant::now();
        button.selected_at = Some(after);
        // One deadline from selection. A later window could accept a frame
        // that began before a switch whose notification is still in flight.
        let until = after + Duration::from_millis(60);
        while Instant::now() < until
            && let Some(frame @ crate::control::TapFrame::Current { came, .. }) =
                self.device.as_ref().map(Device::tap_frame)
        {
            if button
                .screen
                .toolbar
                .as_ref()
                .is_some_and(|guard| !guard.matches(&frame))
            {
                return Ok(false);
            }
            if came > after {
                break;
            }
            self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                .await?;
            self.check_prepared_view()?;
        }
        // Static reuse requires either a caught-up decoder or continuous
        // dated coverage. A frozen decoder alone never qualifies.
        let assembling = matches!(
            self.device.as_ref().map(Device::tap_frame),
            Some(crate::control::TapFrame::Missing)
        ) && self
            .device
            .as_ref()
            .and_then(Device::launch_frame_start)
            .is_some();
        if Instant::now() >= until || assembling {
            if self.tracks.batch.is_some() || button.result_clear().is_none() {
                return Ok(false);
            }
            if matches!(self.device.as_ref().map(Device::tap_frame), Some(crate::control::TapFrame::Current { came, .. }) if came <= after)
            {
                button.stationary = true;
                if self.can_repeat(button) {
                    return Ok(true);
                }
            }
            // The last frame may still be younger than the quiet interval
            // when AC immediately follows delivery of the display.
            // This check precedes permission and emits no permit diagnostics.
            let mut why = PermitWhy::IncompleteFrame;
            if self
                .settle_clear_frame(button, until, None, &mut why)
                .await?
                .is_none()
            {
                return Ok(false);
            }
        }
        Ok(self.can_repeat(button))
    }

    /// Whether these keys could only not be gone by because no picture came after
    /// the choice. What the iPhone told, the video and every pixel are as they
    /// were during the reading, and the picture is known to be the last one, which
    /// the next try needs. The keys of a result have a proof of their own.
    pub(super) fn is_only_late(&mut self, button: &Button) -> bool {
        let is_late = !button.is_result()
            && button.why_unused() == MapUnused::Late
            && self.why_not_repeated(&button.screen) == RepeatWhy::Unproven
            && self.stationary_mark() == button.screen.frame;
        if is_late {
            self.repeat_why = Some(RepeatWhy::Unproven);
            self.skip(CalculatorSkip::Repeat(RepeatWhy::Unproven));
        }
        is_late
    }

    // Only a plain absence of new pixels can restart selection. Never
    // retry an interrupted decoder, a changed toolbar or a rejected
    // marked picture. This check confers no permission to touch.
    pub(super) fn missed_clear_frame(&mut self, button: &Button) -> bool {
        let Some(selected) = button.selected_at else {
            return false;
        };
        let Some(device) = self.device.as_ref() else {
            return false;
        };
        // Without current logical bounds, fall back to a new AX comparison
        // before permission. After permission the timeout is final.
        selected.elapsed() >= Duration::from_millis(60)
            && device.input_surface().is_some()
            && device.launch_frame_start().is_none()
            && matches!(device.tap_frame(), crate::control::TapFrame::Current { came, .. }
                if came.elapsed() < seen::PAD_QUIET && !device.stationary_frame(came))
            && self.current_since(&button.screen, None)
    }

    // A final picture already received inside the dynamic window
    // can finish decoding and prove stillness after the window closes.
    // Never renew a moving selection or extend a batch or launch permit.
    pub(super) async fn settle_selected_clear(
        &mut self,
        until: Instant,
        why: &mut PermitWhy,
    ) -> Result<Option<layout::Contact>, Reason> {
        let Some(mut button) = self.button.take() else {
            return Ok(None);
        };
        // Keep the button out of check_prepared_view while the decoder
        // catches up. The original scene and stream stay pinned below.
        let selected = button.selected_at;
        let result = self
            .settle_clear_frame(&mut button, until, selected, why)
            .await;
        if matches!(result, Err(Reason::ScreenMoved))
            && button
                .screen
                .toolbar
                .as_ref()
                .is_some_and(|guard| guard.combined)
            && !self.touched
            && self.reached.is_none()
        {
            // AX cannot separate the changed control from this display.
            // Observe the full screen once, never reselect even if the
            // original pixels have returned while the scan was in flight.
            *why = PermitWhy::FrameChanged;
            self.skip(CalculatorSkip::Repeat(RepeatWhy::Bounds));
            let how = Read {
                keep_out: self.keep_out.clone(),
                ..Read::default()
            };
            let expect = Expect::App(crate::elements::CALCULATOR.into());
            self.go_on()?;
            self.ask_for(&expect).await?;
            self.check_prepared_view()?;
            let _ = Box::pin(self.read_to_tap(&how, &mut Some(expect))).await;
            return Err(Reason::Interrupted);
        }
        self.button = Some(button);
        result
    }

    /// The picture that a comparison waited for was not finished or not the
    /// last one. Only that alone may be tried again. Other pixels, motion and
    /// anything that the iPhone told are final here.
    pub(super) fn not_finished(&mut self, button: &Button) -> Reason {
        let why = self.why_not_repeated(&button.screen);
        if matches!(why, RepeatWhy::NoPicture | RepeatWhy::Unproven) {
            self.repeat_why.get_or_insert(why);
        }
        self.skip(CalculatorSkip::Repeat(why));
        Reason::Interrupted
    }

    async fn settle_clear_frame(
        &mut self,
        button: &mut Button,
        until: Instant,
        after: Option<Instant>,
        why: &mut PermitWhy,
    ) -> Result<Option<layout::Contact>, Reason> {
        let Some(contact) = button.result_clear() else {
            return Ok(None);
        };
        let toolbar = button.screen.toolbar.as_ref();
        let marker = self.device.as_ref().and_then(Device::launch_frame_start);
        let start = match marker {
            Some(start) => start,
            None => match self.completed_result_with(toolbar) {
                Ok((_, came)) => came,
                Err(Reason::Interrupted) => return Ok(None),
                Err(reason) => return Err(reason),
            },
        };
        if Some(start) <= after
            || start >= until
            || start > Instant::now()
            || start.elapsed() >= seen::PAD_QUIET
        {
            return Ok(None);
        }
        let video = &button.screen.video;
        let start = if marker.is_some() {
            self.finish_marked_frame(
                contact.frame,
                video,
                start,
                layout::FrameWait {
                    toolbar,
                    successor_until: after.map(|_| until),
                },
            )
            .await?
            .ok_or_else(|| self.not_finished(button))?
        } else {
            start
        };
        let quiet = start + seen::PAD_QUIET;
        loop {
            *why = PermitWhy::Cancelled;
            self.go_on()?;
            *why = PermitWhy::RepeatPoll;
            self.check_prepared_view()?;
            if !self.same_video(None, video) {
                // Motion is final here, and only told.
                let why = self.why_not_repeated(&button.screen);
                self.skip(CalculatorSkip::Repeat(why));
                return Err(Reason::Interrupted);
            }
            *why = PermitWhy::IncompleteFrame;
            if marker.is_some()
                && self.device.as_ref().and_then(Device::launch_frame_start) != Some(start)
            {
                return Err(self.not_finished(button));
            }
            let (mark, came) = self
                .completed_result_with(toolbar)
                .inspect_err(|_| drop(self.not_finished(button)))?;
            if mark != contact.frame || came != start {
                *why = PermitWhy::FrameChanged;
                return Err(self.not_finished(button));
            }
            if Instant::now() >= quiet {
                button.stationary = true;
                let mut contact = button.result_clear().ok_or(Reason::Interrupted)?;
                contact.confirmed = Some(layout::Confirmed {
                    came: start,
                    checked: Instant::now(),
                });
                return Ok(Some(contact));
            }
            *why = PermitWhy::Cancelled;
            self.hold(NOTICE.min(quiet.saturating_duration_since(Instant::now())))
                .await?;
        }
    }

    /// The listener can still say Calculator at both ends of an AX scan
    /// after a silent switch. Check independently before reading. A failed
    /// comparison must stop the batch. A retry would lose the delivered map.
    /// After [`Self::look_again`] the app was asked for already, and the picture
    /// was the same, so only the places may be others. The new ones count.
    pub(super) async fn recheck_map(
        &mut self,
        button: &Button,
        how: &Read,
        expect: &mut Option<Expect>,
        is_again: bool,
    ) -> Result<Shown, Reason> {
        // A full AX map can be compared again during a decoder gap on a
        // live stream. An isolated result has no complete tree to compare.
        if button.screen.result_bounds.is_some()
            && button.screen.video.is_some()
            && self.lost_keypad_video(button.clear_only)
        {
            self.skip(CalculatorSkip::Ac(SkipReason::Frame));
            self.map_stopped(MapStop::Video);
            return Err(Reason::Interrupted);
        }
        // The projected pad has no auxiliary controls. Its AX comparison
        // cannot undo a pixel veto, even if the old picture returns.
        let matches_result = |worker: &Self| {
            worker.device.as_ref().is_some_and(|device| {
                let picture = device.tap_frame();
                seen::guarded_mark(picture, button.screen.toolbar.as_ref())
                    .is_ok_and(|mark| Some(mark) == button.screen.frame)
            })
        };
        let unchanged = !button.clear_only || matches_result(self);
        if !is_again {
            self.ask_for(&Expect::App(crate::elements::CALCULATOR.into()))
                .await?;
        }
        self.check_prepared_view()?;
        let mut shown = match self.read_to_tap(how, expect).await {
            Err(
                why @ (Reason::Moved
                | Reason::ScreenMoved
                | Reason::Incomplete
                | Reason::CoveredBySystem),
            ) => {
                self.map_stopped(match why {
                    Reason::Moved => MapStop::Moved,
                    Reason::ScreenMoved => MapStop::ScreenMoved,
                    Reason::Incomplete => MapStop::Incomplete,
                    _ => MapStop::Covered,
                });
                return Err(Reason::Interrupted);
            }
            shown => shown?,
        };
        self.check_prepared_view()?;
        let comparison = if button.clear_only {
            if !unchanged || !matches_result(self) {
                self.map_stopped(MapStop::Picture);
                return Err(Reason::Interrupted);
            }
            clear_pad(&mut shown.tree)
        } else {
            public_copy(&mut shown.tree)
        };
        let agrees = |tree| button.screen.agrees(tree);
        if comparison.as_ref().is_some_and(agrees) {
            return Ok(shown);
        }
        let may_go = is_again
            && (comparison.as_ref()).is_some_and(|tree| button.screen.agrees_but_for_places(tree));
        self.skip(CalculatorSkip::Map(MapTrace {
            stop: match comparison {
                _ if may_go => None,
                Some(_) => Some(MapStop::Differs),
                None => Some(MapStop::Withheld),
            },
            differs: comparison.map(|tree| button.screen.differs(&tree)),
            ..MapTrace::default()
        }));
        may_go.then_some(shown).ok_or(Reason::Interrupted)
    }

    fn map_stopped(&self, why: MapStop) {
        self.skip(CalculatorSkip::Map(MapTrace {
            stop: Some(why),
            ..MapTrace::default()
        }));
    }

    /// Whether the keys can stay with the result that is about to go out.
    pub(super) fn tell_map(&self) {
        let screen = self.button.as_ref().map(|button| &button.screen);
        let kept = match screen.or(self.reader.state.ax.as_ref()) {
            None => MapKept::No,
            Some(screen) if screen.frame.is_none() => MapKept::WithoutPicture,
            Some(_) => MapKept::WithPicture,
        };
        self.skip(CalculatorSkip::Map(MapTrace {
            kept: Some(kept),
            ..MapTrace::default()
        }));
    }

    pub(super) fn keypad_reading(
        &mut self,
        cached: &Snapshot,
        how: &Read,
        expect: &mut Option<Expect>,
    ) -> Option<Shown> {
        if self.prepared_view.is_none()
            || !cached.matches(how)
            || cached.began.elapsed() > self.limits.seen
            || !self.view_is_current(cached)
            || cached
                .tree
                .elements
                .iter()
                .any(|e| !e.withheld.is_empty() || e.value_status == tree::ValueStatus::Withheld)
        {
            return None;
        }
        let mut shown = self
            .fit_to_tap(
                (cached.tree.clone(), Some(cached.view.front.clone()), None),
                (
                    cached.began,
                    cached.video.as_ref().map(|(_, changes)| changes.clone()),
                ),
                expect,
            )
            .ok()?;
        shown.monitored = true;
        Some(shown)
    }

    pub(super) fn repeat_point(
        &mut self,
        button: &mut Button,
        how: &Read,
        pick: &mut Pick,
    ) -> Option<(Point, tree::Place)> {
        if !button.screen.matches(how) || !self.can_repeat(button) {
            return None;
        }
        // Always re-run the selector, risk and geometry checks. Only a
        // complete Calculator pad can change keys between consecutive taps.
        let tree = &button.screen.tree;
        let picked = choose(pick, tree, None).ok()?;
        // Clear may silently become All Clear after a contact. It can
        // consume a delivered map once, never a previous tap's candidate.
        let clear = button.id.is_none()
            && button.screen.delivered()
            && button.screen.began.elapsed() <= self.limits.seen
            && crate::elements::can_clear_once(tree, &picked)
            && !tree
                .elements
                .iter()
                .any(|e| !e.withheld.is_empty() || e.value_status == tree::ValueStatus::Withheld);
        if button.clear_only && (!clear || !crate::elements::all_clear(tree, &picked)) {
            return None;
        }
        if !clear && !reusable(tree, &picked) {
            return None;
        }
        if let Some(previous) = &button.id
            && previous != &picked.id
            && !(crate::elements::calculator_key(tree, &picked)
                && tree
                    .elements
                    .iter()
                    .any(|e| &e.id == previous && crate::elements::calculator_key(tree, e)))
        {
            return None;
        }
        button.id = Some(picked.id.clone());
        Some((tree.point_of(&picked).ok()?, picked.tap?))
    }

    pub(super) async fn read_view(
        &mut self,
        fresh: Read,
        inspect: bool,
    ) -> Result<(Tree, Option<Front>), Unread> {
        let previous = self.reader.state.ax.take();
        self.keep_out = fresh.keep_out.clone();
        let mut key = fresh.clone();
        if inspect && self.monitored_screen().is_some() {
            // Match and remember a full public map. Keep the original partial
            // request for all foreground checks on a miss.
            key.is_part = false;
            self.trust_events = eligible(&key);
        }
        self.may_show().map_err(Unread::Refused)?;
        if let Some(mut cached) = previous
            && cached.matches(&key)
            && (cached.refreshed || cached.delivered())
        {
            // A first Home dump can finish just before the listener adopts
            // the closing process list. Wait at most one beat for publication.
            if self.awaits_first_news()
                && self.initial_home().as_ref() == Some(&cached.view)
                && let Some(mut fronts) = self.device.as_mut().and_then(Device::fronts)
            {
                let _ = timeout(PICTURE_AFTER, fronts.wait_for(Option::is_some)).await;
            }
            let concurrent = cached.refreshed
                && cached.began.elapsed() <= STILL_GOOD
                && cached
                    .joined
                    .take()
                    .and_then(|turn| turn.upgrade())
                    .is_some_and(|turn| {
                        self.turn.as_ref().is_some_and(|current| {
                            Arc::ptr_eq(current, &turn) && !current.is_over()
                        })
                    });
            if self.view_is_current(&cached)
                && (concurrent || self.orientation_now().await == cached.tree.screen.orientation)
                && self.view_is_current(&cached)
            {
                let tree = cached.tree.redeliver();
                cached.refreshed = false;
                cached.tree.told = tree.told.clone();
                let front = cached.view.front.clone();
                self.reader.state.ax = Some(cached);
                return Ok((tree, Some(front)));
            }
        }
        let began = Instant::now();
        let view = self.monitored_screen();
        let frame = self.calculator_frame();
        let (mut tree, front) = self.read_shown(fresh, None, None).await?;
        let view = view.or_else(|| self.reading_view.take());
        self.reader.state.ax = self.remember_map(&key, &mut tree, view, began, frame);
        Ok((tree, front))
    }
}

#[test]
fn a_withheld_pin_cannot_be_cached_under_another_label() {
    for label in [Some("PIN"), None] {
        let raw = RawTree {
            app_name: Some("Example".into()),
            has_ended: true,
            elements: vec![
                tree::RawElement {
                    name: label.map(str::to_owned),
                    value: Some("4702".into()),
                    ..Default::default()
                },
                tree::RawElement {
                    traits: Some(1),
                    name: Some("Done".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let app = Front::App("org.example.app".into());
        let mut clean = Tree::new(raw.clone(), true, Some(&app));
        assert_eq!(clean.elements[0].value_status, tree::ValueStatus::Withheld);
        assert!(public_copy(&mut clean).is_none());
        for field in ["app", "bundle", "name", "identifier", "value"] {
            let mut raw = raw.clone();
            let mut front = app.clone();
            match field {
                "app" => raw.app_name = Some("Example 4-7-0-2".into()),
                "bundle" => front = Front::App("org.example.pin4702".into()),
                "name" => raw.elements[1].name = Some("Code 4702".into()),
                "identifier" => raw.elements[1].identifier = Some("label-4702".into()),
                _ => raw.elements[1].value = Some("Result 4702".into()),
            }
            let mut tree = Tree::new(raw, true, Some(&front));
            assert!(public_copy(&mut tree).is_none(), "{field}");
        }
    }
}

#[test]
fn a_marker_cannot_hide_private_text_or_a_device_handle_in_the_cache() {
    let raw = RawTree {
        elements: vec![
            tree::RawElement {
                name: Some("sample-4702".into()),
                identifier: Some("sample-4702".into()),
                value: Some("sample-4702".into()),
                handle: Some(vec![1, 2, 3]),
                ..Default::default()
            },
            tree::RawElement {
                traits: Some(1 << 12),
                value: Some("34%".into()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut tree = Tree::new(raw, true, Some(&Front::Home));
    assert_eq!(tree.elements[0].withheld, ["name", "identifier"]);
    assert_eq!(tree.elements[1].percent, Some(34.0));
    assert!(public_copy(&mut tree).is_none());
    let copy = copy_without_handles(&mut tree, false);
    assert_eq!(tree.elements[0].handle.as_deref(), Some(&[1, 2, 3][..]));
    assert!(
        copy.elements
            .iter()
            .all(|e| e.handle.is_none() && e.percent.is_none())
    );
    for field in ["name", "identifier", "value"] {
        let mut unsafe_tree = tree.clone();
        let e = &mut unsafe_tree.elements[0];
        let text = match field {
            "name" => &mut e.name,
            "identifier" => &mut e.identifier,
            _ => &mut e.value,
        };
        *text = Some("unexpected".into());
        assert!(public_copy(&mut unsafe_tree).is_none(), "{field}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_first_home_read_can_outpace_the_monitors_initial_list() {
    use crate::control::iphone::synthetic::Phone;

    let mut phone = Phone::new(None);
    let mut device = phone.connect(&|_| {}).await.unwrap();
    let mut worker = Worker::new(
        phone.clone(),
        Limits::default(),
        watch::Sender::new(Link::Connecting),
        watch::channel(false).1,
        Arc::new(Mutex::new(true)),
        Arc::new(Hub::new()),
    );
    let began = Instant::now();
    assert_eq!(device.ask_front().await, Ok(Front::Home));
    sleep(Duration::from_millis(1)).await;
    // The synthetic iPhone has the real monitor and process services but
    // no AX tree service. Supply just the dump here.
    assert!(matches!(
        device.read_tree(true).await,
        Err(Unread::ServiceMissing)
    ));
    sleep(Duration::from_millis(500)).await;
    let revision = device.front_revision().unwrap();
    let (on, _) = revision.first_beat.unwrap();
    assert!(revision.last.is_none() && revision.screen.is_none());
    let ended = Instant::now();
    assert_eq!(device.ask_front().await, Ok(Front::Home));
    worker.device = Some(device);
    let how = Read {
        quick: true,
        ..Read::default()
    };
    let raw = RawTree {
        app_name: Some(" ".into()),
        has_ended: true,
        elements: vec![tree::RawElement {
            traits: Some(1),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut tree = Tree::new(raw, true, Some(&Front::Home));
    tree.told.set();
    worker.earliest_dump = Some(on - Duration::from_millis(1));
    assert!(worker.remember_view(&how, &mut tree, None, began).is_none());
    worker.earliest_dump = Some(ended);
    let candidate = worker.remember_view(&how, &mut tree, None, began).unwrap();
    assert!(!worker.view_is_current(&candidate));
    worker.reader.state.ax = Some(candidate);
    // The closing list becomes the baseline on the next beat.
    sleep(Duration::from_millis(500)).await;
    let (next, front) = worker.read_view(how, false).await.unwrap();
    assert_eq!(front, Some(Front::Home));
    assert_ne!(tree.screen_id, next.screen_id);
    assert_eq!(tree.captured_at, next.captured_at);
    assert_eq!(phone.counts().lists, 2);
    worker.device.as_mut().unwrap().release().await;
}

#[tokio::test(start_paused = true)]
async fn an_initial_app_list_can_finish_during_the_first_dump() {
    use crate::control::iphone::synthetic::{CALC, Phone};

    let mut phone = Phone::new(Some(CALC));
    let mut device = phone.connect(&|_| {}).await.unwrap();
    let mut worker = Worker::new(
        phone.clone(),
        Limits::default(),
        watch::Sender::new(Link::Connecting),
        watch::channel(false).1,
        Arc::new(Mutex::new(true)),
        Arc::new(Hub::new()),
    );
    let app = Front::App(CALC.into());
    assert_eq!(device.ask_front().await, Ok(app.clone()));
    sleep(Duration::from_millis(1)).await;
    assert!(matches!(
        device.read_tree(true).await,
        Err(Unread::ServiceMissing)
    ));
    sleep(Duration::from_millis(500)).await;
    assert_eq!(device.ask_front().await, Ok(app.clone()));
    let start = device.front_revision().unwrap();
    let (on, _) = start.first_beat.unwrap();
    assert!(start.last.is_none());
    worker.device = Some(device);
    sleep(Duration::from_millis(500)).await;
    worker.earliest_dump = Some(on - Duration::from_millis(1));
    assert!(worker.reconciled_during_read(&start, &app).is_none());
    worker.earliest_dump = Some(Instant::now());
    assert!(worker.reconciled_during_read(&start, &app).is_some());
    let mut changed = start.clone();
    changed.changes += 1;
    assert!(worker.reconciled_during_read(&changed, &app).is_none());
    let mut lost = start.clone();
    lost.last = Some(Arc::new(app.clone()));
    assert!(worker.reconciled_during_read(&lost, &app).is_none());
    assert!(
        worker
            .reconciled_during_read(&start, &Front::Home)
            .is_none()
    );
    worker.device.as_mut().unwrap().release().await;
}
