//! Learn only complete Calculator pads. A private record can nominate keys
//! after reconnecting, but the live launch and contact checks always run.
use super::*;
use crate::{
    cli::times::LayoutFile,
    control::{Batch, FrontRevision, PermitWhy, Step},
    elements::{self, CALCULATOR},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(super) enum FrameWait<'a> {
    Launch {
        deadline: Instant,
    },
    Clear {
        toolbar: Option<&'a snapshot::Toolbar>,
        successor_until: Option<Instant>,
    },
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Layout {
    bundle_id: String,
    orientation: Orientation,
    width: f64,
    height: f64,
    keypad_y: f64,
    keys: BTreeMap<String, [f64; 2]>,
    korean: bool,
    reported: bool,
    check: String,
}

// A timeout cannot establish the logical size of a native stream.
// Keep only a veto for the next AX reading, never the old tap points.
#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Saved {
    Pad(Layout),
    Bounds {
        width: f64,
        height: f64,
        orientation: Orientation,
    },
}

/// Spent by the first actual down. No screen text or coordinates are kept here.
pub(super) struct Contact {
    pub(super) screen: tree::Size,
    pub(super) frame: seen::FrameMark,
    pub(super) after: Instant,
    pub(super) until: Instant,
    pub(super) live: bool,
    pub(super) clear: bool,
    pub(super) stationary_since: Option<Instant>,
    pub(super) confirmed: Option<Confirmed>,
    pub(super) timed_out: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Confirmed {
    pub(super) came: Instant,
    pub(super) checked: Instant,
}

impl Layout {
    fn screen(&self) -> tree::Size {
        tree::Size {
            width: Some(self.width),
            height: Some(self.height),
            orientation: Some(self.orientation),
        }
    }

    fn read(tree: &Tree) -> Option<Self> {
        if !tree.is_known_screen()
            || tree.screen.direction().ok()? != Orientation::Portrait
            || !matches!(tree.app.name.as_deref(), Some("Calculator" | "계산기"))
            || tree.front != Some(Front::App(CALCULATOR.into()))
            || tree.repeats_withheld
            || tree.elements.iter().any(|e| {
                e.kind.is_field()
                    || !e.withheld.is_empty()
                    || e.value_status == tree::ValueStatus::Withheld
            })
        {
            return None;
        }
        let mut keys = BTreeMap::new();
        let mut keypad_y = tree.screen.height?;
        for (name, key) in elements::fixed_keys(tree)? {
            let point = tree.point_of(key).ok()?;
            let tap = key.tap?;
            let frame = key.frame?;
            keypad_y = keypad_y.min(frame.y);
            if point.y() < crate::control::TOP_EDGE
                || !frame.covers(tap.x, tap.y)
                || keys.insert(name.to_owned(), [tap.x, tap.y]).is_some()
            {
                return None;
            }
        }
        Some(Self {
            bundle_id: CALCULATOR.into(),
            orientation: Orientation::Portrait,
            width: tree.screen.width?,
            height: tree.screen.height?,
            keypad_y,
            keys,
            korean: tree.app.name.as_deref() == Some("계산기"),
            reported: false,
            check: String::new(),
        })
    }

    // Only a combined digest leaves memory. Never include the display
    // above the fixed keys, an AX handle or any raw image data in the file.
    fn checksum(&self, version: &str, frame: seen::FrameMark, keypad: [u8; 32]) -> String {
        use sha2::{Digest, Sha256};
        let data = serde_json::to_vec(&(
            &self.bundle_id,
            self.orientation,
            self.width,
            self.height,
            self.keypad_y,
            &self.keys,
            self.korean,
            self.reported,
            version,
            frame.geometry,
            keypad,
        ))
        .expect("finite AX coordinates");
        format!("{:x}", Sha256::digest(data))
    }

    fn agrees(&self, tree: &Tree) -> bool {
        Self::read(tree).is_some_and(|layout| {
            layout.keys == self.keys
                && layout.keypad_y == self.keypad_y
                && layout.screen() == self.screen()
                && layout.korean == self.korean
        })
    }

    fn select(&self, steps: &[Step]) -> Option<Vec<Point>> {
        steps
            .iter()
            .map(|step| {
                let Step::TapRead {
                    pick,
                    press: Press::Once,
                } = step
                else {
                    return None;
                };
                // No arbitrary selectors, zones, ordinal matches or Clear in rows.
                let name = pick.tap_name.as_deref()?;
                if !pick.plain_cli_name
                    || !elements::fixed_name(name)
                    || crate::risk::asks(name) != crate::risk::Asks::Never
                {
                    return None;
                }
                let [x, y] = self.keys.get(name)?;
                let point = Point::new(x / self.width, y / self.height).ok()?;
                (point.y() >= crate::control::TOP_EDGE).then_some(point)
            })
            .collect()
    }
}

struct Verified {
    layout: Layout,
    version: String,
    app_mark: u64,
    frame: seen::FrameMark,
    history: batch::TapEvents,
    surface: bool,
}

enum Recheck {
    Stop,
    FreshPad,
    Compare(tree::Size),
}

#[derive(Default)]
pub(super) struct Cache {
    file: Option<LayoutFile>,
    scope: Option<u64>,
    known: Option<Box<Verified>>,
    // A newly learned layout is provisional through its first actual down.
    pub(super) learning: Option<seen::Opening>,
    version: Option<String>,
    listing: Option<Instant>,
    sequence: bool,
    hit: bool,
    recheck: Option<Recheck>,
    pub(super) changed_result: bool,
    tried_disk: bool,
    restore: bool,
}

fn calculator_version(apps: &[App]) -> Option<&str> {
    let mut names = apps.iter().filter(|a| a.bundle_id == CALCULATOR);
    let version = names.next()?.version.as_deref()?;
    (!version.is_empty() && names.next().is_none()).then_some(version)
}

impl Cache {
    pub(super) fn enabled(&self) -> bool {
        self.sequence && self.file.is_some()
    }

    pub(super) fn hit(&self) -> bool {
        self.hit
    }

    pub(super) fn matches_pad(&self, tree: &Tree) -> bool {
        self.known
            .as_ref()
            .is_some_and(|old| old.layout.agrees(tree))
    }

    pub(super) fn accepts_reading(&self, tree: &Tree) -> bool {
        match &self.recheck {
            None => true,
            Some(Recheck::Stop) => false,
            Some(Recheck::FreshPad) => Layout::read(tree).is_some(),
            Some(Recheck::Compare(screen)) => tree.screen == *screen,
        }
    }

    pub(super) fn check_pad(&mut self, tree: &Tree) -> bool {
        if self.known.is_some() && !self.matches_pad(tree) {
            self.invalidate();
            return false;
        }
        true
    }

    pub(super) fn check_version(&mut self, apps: &[App]) {
        if let Some(old) = &self.known
            && calculator_version(apps) != Some(old.version.as_str())
        {
            self.invalidate();
        }
    }

    // A verified result can have different display pixels, but every key
    // must still agree with the original reading.
    pub(super) fn result(&mut self, tree: &Tree, frame: seen::FrameMark) {
        if let Some(old) = &mut self.known {
            if old.layout.agrees(tree) && frame.geometry == old.frame.geometry {
                old.frame = frame;
            } else {
                self.invalidate();
            }
        }
    }

    pub(super) fn begin(
        &mut self,
        scope: Option<u64>,
        file: Option<LayoutFile>,
        blocked: &[String],
        sequence: Option<&Batch>,
    ) {
        self.sequence = sequence.is_some();
        if self.sequence || self.scope != scope {
            self.changed_result = false;
        }
        if self.scope != scope || scope.is_none() || file.is_none() {
            self.known = None;
        }
        self.scope = scope;
        self.file = file.filter(|_| scope.is_some());
        self.version = None;
        self.listing = None;
        self.hit = false;
        self.recheck = None;
        if blocked.iter().any(|id| id.eq_ignore_ascii_case(CALCULATOR)) {
            self.invalidate();
            self.file = None;
        } else if let Some(batch) = sequence {
            // Only Calculator sequences can validate or discard its saved pad.
            let calculator = match batch.steps.first() {
                Some(Step::Open(app)) => app.app == CALCULATOR,
                _ => matches!(&batch.expect, Some(Expect::App(id)) if id == CALCULATOR),
            };
            if !calculator {
                self.known = None;
                self.file = None;
            }
        }
    }

    pub(super) fn invalidate(&mut self) {
        if let Some(file) = &self.file {
            file.discard();
        }
        self.forget();
    }

    fn forget(&mut self) {
        self.known = None;
        self.hit = false;
    }

    pub(super) fn before_launch(&mut self, rev: Option<&FrontRevision>, origin: &Front) {
        self.restore = self.sequence
            && self.file.is_some()
            && !self.tried_disk
            && origin == &Front::Home
            && rev.is_some_and(|r| {
                r.screen.is_some()
                    && !r.unclear
                    && !r.provisional
                    && r.last.as_deref() == Some(origin)
            });
        self.tried_disk = true;
        // Only the expected journey from Calculator to Home can
        // separate uses. No file I/O between permission and dispatch.
        if let Some(old) = &mut self.known
            && (origin != &Front::Home || old.history.opening(rev, &Expect::Home) != Ok(false))
        {
            self.known = None;
        }
    }

    pub(super) fn checking_version(&self) -> bool {
        self.listing.is_some()
    }

    pub(super) fn collecting(&self) -> bool {
        self.version.is_some() || self.checking_version()
    }

    // A native stream can keep the same pixels after a resize. Only an
    // untried launch from Home can keep a reported pad, whose bounds are
    // independently checked. A failed AC permit always costs a new scan.
    pub(super) fn timeout(&mut self, stopped_at_home: bool) {
        self.forget();
        if let Some(file) = &self.file
            && !file.update(|saved| match saved {
                Saved::Pad(layout) if !stopped_at_home || !layout.reported => Some(Saved::Bounds {
                    width: layout.width,
                    height: layout.height,
                    orientation: layout.orientation,
                }),
                _ => None,
            })
        {
            // A busy or unreadable record must not retain usable points.
            file.discard();
        }
    }

    pub(super) fn finish(
        &mut self,
        ok: bool,
        launched: bool,
        stopped_at_home: bool,
    ) -> Result<(), SkipReason> {
        if stopped_at_home && !self.hit && self.learning.is_none() && self.file.is_some() {
            self.timeout(stopped_at_home);
            return Ok(());
        }
        self.learning = None;
        let hit = std::mem::take(&mut self.hit);
        if !ok {
            self.invalidate();
        } else if !hit && let Some(file) = &self.file {
            if let Some(new) = &self.known {
                if !file.save(&new.layout) {
                    return Err(SkipReason::Storage);
                }
            } else if launched {
                // A completed row does not imply a verified pad. In
                // particular a replacement AX reading has no opening proof.
                // Preserve a more specific reason already recorded upstream.
                return Err(SkipReason::Recheck);
            }
        }
        Ok(())
    }
}

impl<C: Connect> Worker<C> {
    // A direct Home answer can beat the first reconciled heartbeat.
    // Establish the origin before launch, never retroactively from an app
    // notification. A change while waiting spends this attempt.
    pub(super) async fn await_layout_origin(&mut self) -> Result<(), Reason> {
        let cache = &self.reader.state.layouts;
        if !cache.enabled() || !self.reader.managed {
            return Ok(());
        }
        let Some(start) = self.device.as_ref().and_then(Device::front_revision) else {
            return Ok(());
        };
        if start.screen.is_some() && !start.provisional && start.last.is_some()
            || start.unclear
            || start.last.as_deref().is_some_and(|f| f != &Front::Home)
        {
            return Ok(());
        }
        // A cold scan needs the launch history just as much as a disk hit.
        // A direct Home reply may precede a full heartbeat interval and
        // its lock reply. Overlap this launch's version lookup with that
        // wait. Neither an old listing nor a previous launch can supply it.
        self.start_layout_version();
        let until = self
            .deadline
            .min(Instant::now() + APP_KNOWN.min(self.limits.settle));
        while Instant::now() < until {
            self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                .await?;
            let rev = self
                .device
                .as_ref()
                .and_then(Device::front_revision)
                .ok_or(Reason::Interrupted)?;
            if rev.source != start.source
                || rev.changes != start.changes
                || rev.unclear
                || rev.last.as_deref().is_some_and(|f| f != &Front::Home)
            {
                return Err(Reason::Interrupted);
            }
            if !rev.provisional && rev.screen.is_some() && rev.last.as_deref() == Some(&Front::Home)
            {
                break;
            }
        }
        Ok(())
    }

    // Ask for the current build during the animation. A slow listing stays
    // with the usual list owner and disables reuse for this launch.
    pub(super) fn start_layout_version(&mut self) {
        if self.reader.state.layouts.enabled()
            && self.reader.managed
            && self
                .listing
                .as_ref()
                .is_none_or(|old| old.for_places && old.task.is_finished())
            && !self.apps_pace.is_resting()
            && let Some(device) = self.device.as_mut()
            && device.front_revision().is_some()
            && !matches!(device.tap_frame(), crate::control::TapFrame::Unsupported)
        {
            let mut listing = ListingApps::begin(device.apps(), self.apps_silent.clone());
            listing.for_places = true;
            self.reader.state.layouts.listing = Some(listing.began);
            self.listing = Some(listing);
        }
    }

    async fn layout_version(&mut self) -> Option<String> {
        let start = self.reader.state.layouts.listing?;
        let mut listing = self
            .listing
            .take_if(|l| l.began == start && l.task.is_finished())?;
        self.reader.state.layouts.listing = None;
        let apps = (&mut listing.task).await.ok()?.ok()?;
        self.apps_pace.answered(start.elapsed());
        self.remember_apps(&apps);
        calculator_version(&apps).map(str::to_owned)
    }

    pub(super) async fn learn_layout(
        &mut self,
        tree: &Tree,
        mut opening: seen::Opening,
    ) -> Result<(), Reason> {
        let frame = opening.frame;
        let video = Some((opening.scene, opening.stream.clone()));
        // A cold app list may finish during AX. Never wait for it or use a
        // previous launch's answer to authorize this one.
        let version = match self.reader.state.layouts.version.take() {
            Some(v) => Some(v),
            None => self.layout_version().await,
        };
        if !self.same_video(None, &video) {
            self.skip(CalculatorSkip::Row(RowWhy::LayoutVideo));
            return Err(Reason::ScreenMoved);
        }
        let Some(view) = self
            .monitored()
            .filter(|v| Some(v) == self.prepared_view.as_ref())
        else {
            self.skip(CalculatorSkip::Layout(SkipReason::Monitor));
            return Ok(());
        };
        if tree.front.as_ref() != Some(&view.front) {
            self.skip(CalculatorSkip::Frame(VideoSkip::Mismatch));
            self.skip(CalculatorSkip::Row(RowWhy::LayoutFront));
            return Err(Reason::ScreenMoved);
        }
        // A fully settled picture can precede a slow AX scan just as it
        // can precede the end of the launch window. Only the exact picture
        // already confirmed before AX may cross that boundary.
        if Instant::now() >= opening.settle_by
            && let Some(came) = opening.confirmed
        {
            opening.retained = Some(came);
            self.verify_launch = true;
        }
        self.await_launch_picture(&opening)
            .await
            .map_err(|(why, reason)| {
                self.skip(CalculatorSkip::Row(why));
                reason
            })?;
        let Some(version) = version else {
            self.skip(CalculatorSkip::Layout(SkipReason::Version));
            return Ok(());
        };
        let Some(mut layout) = Layout::read(tree) else {
            self.skip(CalculatorSkip::Layout(SkipReason::Keypad));
            return Ok(());
        };
        layout.reported = self
            .device
            .as_ref()
            .and_then(Device::input_surface)
            .is_some();
        let Some(pixels) = self.keypad_digest(layout.keypad_y / layout.height, frame) else {
            self.skip(CalculatorSkip::Layout(SkipReason::Pixels));
            self.skip(CalculatorSkip::Row(RowWhy::LayoutFrame));
            return Err(Reason::ScreenMoved);
        };
        layout.check = layout.checksum(&version, frame, pixels);
        let rev = self.device.as_ref().and_then(Device::front_revision);
        let history = batch::TapEvents::before_launch(rev.as_ref(), Some(view.front));
        self.verify_launch |= !layout.reported;
        self.reader.state.layouts.learning = Some(opening);
        self.reader.state.layouts.known = Some(Box::new(Verified {
            surface: layout.reported,
            layout,
            version,
            frame,
            app_mark: tree.app_mark(),
            history,
        }));
        Ok(())
    }

    // An iPhone app notification invalidates the process baseline. Start
    // its replacement during the animation, then let the listener reconcile
    // the answer on a subsequent lock heartbeat. Never clear motion here.
    pub(super) async fn reconcile_keypad(&mut self, expect: &Expect) -> Result<(), Reason> {
        self.prime_keypad();
        if let Some(rev) = self.device.as_ref().and_then(Device::front_revision)
            && self.opened.as_ref().is_some_and(|events| {
                events.waiting_at_home(&rev, expect)
                    || rev.screen.is_none() && events.saw_arrival(&rev, expect)
            })
        {
            let until = self
                .opened
                .as_ref()
                .and_then(|e| e.timing)
                .ok_or(Reason::Interrupted)?
                .settle_by;
            // The process call has its own, potentially longer timeout.
            // Expiry cannot replace an observed Home with a service fault.
            let mut result = Err(Reason::Interrupted);
            while Instant::now() < until {
                let query = Box::pin(self.ask_for_until(expect, until));
                let Ok(answer) = tokio::time::timeout_at(until, query).await else {
                    break;
                };
                result = answer;
                // The launch notification can beat a direct list. Retry
                // only while the original listener still covers the launch.
                if !matches!(
                    result,
                    Err(Reason::WrongApp {
                        actual: Front::Home,
                        ..
                    })
                ) || !self
                    .device
                    .as_ref()
                    .and_then(Device::front_revision)
                    .zip(self.opened.as_mut())
                    .is_some_and(|(rev, events)| events.retry_home(&rev, expect))
                {
                    break;
                }
                self.hold(POLL.min(until.saturating_duration_since(Instant::now())))
                    .await?;
            }
            result?;
            let until = until.min(Instant::now() + PICTURE_AFTER);
            while Instant::now() < until && self.monitored().is_none() {
                self.keypad_beat(until).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn try_layout(
        &mut self,
        steps: &[Step],
        expect: &Expect,
    ) -> Result<Option<(batch::Ground, Vec<Point>)>, Reason> {
        let cache = &mut self.reader.state.layouts;
        let candidate = match cache.file.as_ref().and_then(LayoutFile::load::<Saved>) {
            Some(Saved::Pad(layout)) => Some(layout),
            Some(Saved::Bounds {
                width,
                height,
                orientation,
            }) => {
                cache.known = None;
                cache.recheck = Some(Recheck::Compare(tree::Size {
                    width: Some(width),
                    height: Some(height),
                    orientation: Some(orientation),
                }));
                None
            }
            None => None,
        };
        // On a fast launch the version list can still be in flight. Give
        // a disk candidate with live video a bounded head start over another AX
        // dump. Sample the pixels and validate the launch after the wait.
        if candidate.is_some()
            && cache.restore
            && cache.checking_version()
            && self.layout_frame(None).is_ok()
        {
            let until = Instant::now() + PICTURE_AFTER;
            while Instant::now() < until
                && self.listing.as_ref().is_some_and(|l| !l.task.is_finished())
            {
                self.hold(NOTICE).await?;
            }
        }
        let version = self.layout_version().await;
        let sampled = self.layout_frame(None);
        let frame = sampled.ok();
        // A learned pad has already bound this launch to a live listener.
        // Losing the disk copy or version cannot turn a missing view into
        // permission to dispatch the replacement AX reading.
        if self.reader.state.layouts.known.is_some() && self.monitored().is_none() {
            self.skip(CalculatorSkip::Layout(SkipReason::Bounds));
            let cache = &mut self.reader.state.layouts;
            cache.invalidate();
            cache.recheck = Some(Recheck::Stop);
            return Ok(None);
        }
        if candidate.is_some()
            && self.reader.state.layouts.restore
            && let Err(reason) = sampled
            && self.lost_keypad_video(true)
        {
            self.skip(CalculatorSkip::Frame(reason));
            // No cached point has been selected. Require a new keypad
            // scan and independent foreground checks through first down.
            self.discard_screen();
            self.reader.state.layouts.recheck = Some(Recheck::FreshPad);
            self.verify_launch = true;
            self.ask_for(expect).await?;
            return Ok(None);
        }
        let cache = &self.reader.state.layouts;
        if cache.restore
            && cache.known.is_none()
            && let (Some(layout), Some(version), Some(frame)) = (&candidate, &version, frame)
            && layout.bundle_id == CALCULATOR
            && layout.orientation == Orientation::Portrait
            && layout.width > 0.
            && layout.height > layout.width
            && let Some(pixels) = self.keypad_digest(layout.keypad_y / layout.height, frame)
            && layout.check == layout.checksum(version, frame, pixels)
        {
            let name = if layout.korean {
                "계산기"
            } else {
                "Calculator"
            };
            let root = RawTree {
                app_name: Some(name.into()),
                ..Default::default()
            };
            self.reader.state.layouts.known = Some(Box::new(Verified {
                layout: layout.clone(),
                version: version.clone(),
                app_mark: root.app_mark(),
                frame,
                history: batch::TapEvents::new(None, true),
                surface: layout.reported,
            }));
        }
        let cache = &mut self.reader.state.layouts;
        cache.version = version;
        let Some(mut old) = cache.known.take() else {
            if candidate.is_some() {
                let why = if !cache.restore {
                    SkipReason::Monitor
                } else if cache.version.is_none() {
                    SkipReason::Version
                } else if let Err(reason) = sampled {
                    self.skip(CalculatorSkip::Frame(reason));
                    return Ok(None);
                } else {
                    SkipReason::Pixels
                };
                self.skip(CalculatorSkip::Layout(why));
            }
            return Ok(None);
        };
        // Losing the disk record or version can force an AX scan. On a
        // native stream that scan is also our only live bounds check.
        if self
            .device
            .as_ref()
            .and_then(Device::input_surface)
            .is_none()
        {
            cache.recheck = Some(Recheck::Compare(old.layout.screen()));
        }
        if cache.version.as_ref() != Some(&old.version)
            || candidate.as_ref() != Some(&old.layout)
            || !matches!(expect, Expect::App(id) if id == CALCULATOR)
            || self.reader.verify_front
            || self.switcher.is_some()
        {
            cache.invalidate();
            return Ok(None);
        }
        let Some(points) = candidate.and_then(|layout| layout.select(steps)) else {
            cache.invalidate();
            return Ok(None);
        };
        if !self.reader.managed
            || self.reached.is_some()
            || self.protected_seen
            || self.screen_blocked()
        {
            return Ok(None);
        }
        self.is_settled()?;
        self.may_show()?;
        self.allowed(&expected_front(expect))?;
        self.go_on()?;
        let mut events = self.opened.clone().ok_or(Reason::Interrupted)?;
        let rev = self.device.as_ref().and_then(Device::front_revision);
        let Some(rev) = rev.filter(|rev| events.saw_arrival(rev, expect)) else {
            self.reader.state.layouts.invalidate();
            return Ok(None);
        };
        let view = self.monitored();
        let current = self.device.as_ref().and_then(Device::input_surface);
        if let Some((front, _)) = &current {
            self.judge(front.clone(), expect)?;
        }
        // Native iPhones have no separate AX bounds feed. Bind the learned
        // points to the same portrait stream, crop and app pixels. If a
        // device did supply live bounds, never silently lose that check.
        let contradiction = view.is_none()
            || current
                .as_ref()
                .is_some_and(|(_, screen)| *screen != old.layout.screen());
        if contradiction || (old.surface && current.is_none()) || frame != Some(old.frame) {
            self.skip(CalculatorSkip::Layout(
                if contradiction || old.surface && current.is_none() {
                    SkipReason::Bounds
                } else {
                    SkipReason::Pixels
                },
            ));
            let cache = &mut self.reader.state.layouts;
            cache.invalidate();
            if view.is_none() || (contradiction && frame == Some(old.frame)) {
                cache.recheck = Some(Recheck::Stop);
            } else if current.is_none() {
                cache.recheck = Some(Recheck::Compare(old.layout.screen()));
            }
            return Ok(None);
        }
        old.surface = current.is_some();
        if events.opening(Some(&rev), expect)?
            || self.armed_at.is_none()
            || self
                .news()
                .is_none_or(|h| !is_expected(&h.front, expect) || h.asked <= h.since)
        {
            self.reader.state.layouts.invalidate();
            return Ok(None);
        }
        if self.prepared_view.is_none() {
            self.prepare(Input::Touch).await?;
            self.prepared_view = view;
        } else if self.prepared_view != view {
            return Err(Reason::Interrupted);
        }
        self.check_prepared_view()?;
        let read = Instant::now();
        // Without a local direction report, sample once after permission.
        // Pin the learned direction now so a silent half turn vetoes input.
        let way = if old.surface {
            self.orientation_now().await
        } else {
            Some(old.layout.orientation)
        };
        if self.pin_direction(way)? != old.layout.orientation {
            return Err(Reason::Landscape);
        }
        self.prepared_direction = way;
        self.stay_in(expect);
        let selected = Instant::now();
        let until = selected + Duration::from_millis(60);
        let stationary = self.stationary_mark() == Some(old.frame);
        while !stationary
            && Instant::now() < until
            && self.still_frame_after(Some(selected)).is_none()
        {
            self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                .await?;
        }
        let latest = if Instant::now() >= until {
            Err(self
                .layout_frame(Some(selected))
                .err()
                .unwrap_or(VideoSkip::StaleAge))
        } else if stationary {
            Ok(old.frame)
        } else {
            self.layout_frame(Some(selected))
        };
        if latest != Ok(old.frame) {
            self.skip(CalculatorSkip::Frame(
                latest.err().unwrap_or(VideoSkip::Mismatch),
            ));
            self.reader.state.layouts.invalidate();
            return Ok(None);
        }
        let rev = self.device.as_ref().and_then(Device::front_revision);
        events.update(rev.as_ref())?;
        old.history = batch::TapEvents::before_launch(rev.as_ref(), Some(expected_front(expect)));
        let app_mark = old.app_mark;
        self.check_prepared_view()?;
        self.pending_tap = Some(events);
        self.keypad_contact = Some(Contact {
            screen: old.layout.screen(),
            frame: old.frame,
            after: selected,
            until,
            live: old.surface,
            clear: false,
            stationary_since: stationary.then_some(selected),
            confirmed: None,
            timed_out: false,
        });
        let cache = &mut self.reader.state.layouts;
        cache.known = Some(old);
        cache.hit = true;
        self.check_layout()?;
        self.opened = None;
        Ok(Some((
            batch::Ground {
                read,
                known: Instant::now(),
                app_mark,
            },
            points,
        )))
    }

    pub(super) async fn verify_launch_permit(&mut self, expect: &Expect) -> Result<(), Reason> {
        let cache = &self.reader.state.layouts;
        let opening = cache.learning.clone();
        if opening.is_some() && cache.known.is_none() {
            return Err(Reason::Interrupted);
        }
        // A stale output may acquire a marker during the first query.
        // Budget both from launch. Ordinary AX, including a fully retained
        // fallback with no decoder wait, keeps its own foreground timeout.
        if let Some(opening) = &opening
            && opening.retained.is_none()
            && (self
                .device
                .as_ref()
                .and_then(Device::launch_frame_start)
                .is_some()
                || self.layout_frame(None) != Ok(opening.frame))
        {
            self.confirm_launch(expect, opening.settle_by).await?;
        } else {
            // A late listener or missing video cannot rule out a silent
            // half-turn during permission. Keep the AX direction pinned.
            if self.reader.managed
                || matches!(self.reader.state.layouts.recheck, Some(Recheck::FreshPad))
            {
                let way = self.orientation_now().await;
                self.pin_direction(way)?;
            }
            self.ask_for(expect).await?;
        }
        if let Some(opening) = opening
            && self
                .await_launch_picture(&opening)
                .await
                .map_err(|(_, reason)| reason)?
        {
            self.confirm_launch(expect, opening.settle_by).await?;
        }
        Ok(())
    }

    async fn confirm_launch(&mut self, expect: &Expect, settle_by: Instant) -> Result<(), Reason> {
        let deadline = self.deadline.min(settle_by);
        if Instant::now() >= deadline {
            return Err(Reason::ScreenMoved);
        }
        tokio::time::timeout_at(deadline, async {
            let way = self.orientation_now().await;
            self.pin_direction(way)?;
            self.ask_for_until(expect, deadline).await
        })
        .await
        .map_err(|_| Reason::ScreenMoved)??;
        if Instant::now() >= deadline {
            return Err(Reason::ScreenMoved);
        }
        Ok(())
    }

    // Reconciliation can outlast the freshness of the last decoded picture.
    // A fragmented unit can also hide the decoder until its last packet.
    // Only finish a specific, already arriving picture on the same chain.
    async fn await_launch_picture(
        &mut self,
        opening: &seen::Opening,
    ) -> Result<bool, (RowWhy, Reason)> {
        use crate::control::TapFrame;
        let frame = opening.frame;
        let video = &Some((opening.scene, opening.stream.clone()));
        if let Some(came) = opening.retained {
            // The ordinary AX path already checks direction and foreground
            // after permission. The retained picture can only veto it.
            // No decoder wait or newer picture is allowed on this path.
            self.check_prepared_view()
                .map_err(|e| (RowWhy::LayoutWatch, e))?;
            self.check_retained(frame, came)
                .map_err(|e| (RowWhy::RetainedFrame, e))?;
            if !self.same_video(None, video) {
                return Err((RowWhy::LayoutVideo, Reason::ScreenMoved));
            }
            return Ok(false);
        }
        let deadline = self.deadline.min(opening.settle_by);
        let mut until = deadline.min(Instant::now() + seen::PAD_QUIET);
        let mut draining = None;
        let mut waited = false;
        loop {
            self.check_prepared_view()
                .map_err(|e| (RowWhy::LayoutWatch, e))?;
            if !self.same_video(None, video) {
                return Err((RowWhy::LayoutVideo, Reason::ScreenMoved));
            }
            if waited && Instant::now() >= deadline {
                return Err((RowWhy::LayoutDeadline, Reason::ScreenMoved));
            }
            if let Some((start, _)) = draining {
                let device = self
                    .device
                    .as_ref()
                    .ok_or((RowWhy::LayoutMarker, Reason::ScreenMoved))?;
                if device.launch_frame_start() != Some(start)
                    || !device.stationary_frame(start)
                    || Instant::now() >= until
                {
                    return Err((RowWhy::LayoutMarker, Reason::ScreenMoved));
                }
            }
            let reason = match self.calculator_layout_frame(None) {
                Ok(now) if now == frame => {
                    if let Some((start, _)) = draining
                        && self.completed_result() != Some((frame, start))
                    {
                        return Err((RowWhy::LayoutMarker, Reason::ScreenMoved));
                    }
                    if Instant::now() >= deadline
                        && (waited
                            || self
                                .device
                                .as_ref()
                                .and_then(Device::launch_frame_start)
                                .is_some())
                    {
                        return Err((RowWhy::LayoutDeadline, Reason::ScreenMoved));
                    }
                    return Ok(waited);
                }
                Ok(_) => VideoSkip::Mismatch,
                Err(reason) => reason,
            };
            let device = self
                .device
                .as_ref()
                .ok_or((RowWhy::LayoutFrame, Reason::ScreenMoved))?;
            if reason == VideoSkip::StaleAge
                && Instant::now() < until
                && let picture @ TapFrame::Current { came, .. } = device.tap_frame()
            {
                if seen::mark(picture) != Some(frame) {
                    return Err((RowWhy::LayoutFrame, Reason::ScreenMoved));
                }
                // Only advancing output behind one already SR-covered
                // marker buys more time. Neither a new packet, an open
                // fragment nor a heartbeat can renew this deadline.
                if let Some(start) = device.launch_frame_start()
                    && came < start
                    && start.elapsed() >= seen::PAD_QUIET
                    && device.stationary_frame(start)
                {
                    if let Some((_, previous)) = draining {
                        if came < previous {
                            return Err((RowWhy::LayoutFrame, Reason::ScreenMoved));
                        }
                        if came > previous {
                            until = deadline.min(Instant::now() + seen::PAD_QUIET);
                        }
                    }
                    draining = Some((start, came));
                }
                waited = true;
                self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                    .await
                    .map_err(|e| (RowWhy::LaunchWait, e))?;
                continue;
            }
            if draining.is_none()
                && matches!(
                    reason,
                    VideoSkip::StaleAge | VideoSkip::NoKeyframe | VideoSkip::Decoding
                )
                && let Some(start) = device.launch_frame_start()
                && start < until
                && start <= Instant::now()
                && self
                    .finish_marked_frame(frame, video, start, FrameWait::Launch { deadline })
                    .await
                    .map_err(|e| (RowWhy::LayoutMarker, e))?
                    .is_some()
            {
                return Ok(true);
            }
            self.skip(CalculatorSkip::Frame(reason));
            return Err((RowWhy::LayoutFrame, Reason::ScreenMoved));
        }
    }

    // The decoder may first resume with its previous output. Check that
    // output too, but only the pinned marker can finish the comparison.
    // Never renew the original packet's assembly and decode deadline.
    pub(super) async fn finish_marked_frame(
        &mut self,
        frame: seen::FrameMark,
        video: &Option<(Scene, Changes)>,
        mut start: Instant,
        wait: FrameWait<'_>,
    ) -> Result<Option<Instant>, Reason> {
        use crate::control::TapFrame;
        let (deadline, toolbar, mut clear_until) = match wait {
            FrameWait::Launch { deadline } => (deadline, None, None),
            FrameWait::Clear {
                toolbar,
                successor_until,
            } => (self.deadline, toolbar, successor_until),
        };
        let until = deadline.min(start + seen::PAD_QUIET);
        while Instant::now() < until {
            self.check_prepared_view()?;
            if !self.same_video(None, video) {
                return Ok(None);
            }
            let device = self.device.as_ref().ok_or(Reason::ScreenMoved)?;
            let Some(marker) = device.launch_frame_start() else {
                return Ok(None);
            };
            if marker != start {
                // An AC fragment can finish with one more picture already
                // queued inside the same selection. Only accept a complete
                // successor before that window closes, never chase a stream.
                if marker <= start
                    || clear_until.take().is_none_or(|end| marker >= end)
                    || marker > Instant::now()
                    || !device.stationary_frame(marker)
                {
                    return Ok(None);
                }
                start = marker;
            }
            match device.tap_frame() {
                picture @ TapFrame::Current { came, .. } => {
                    if came > start || seen::guarded_mark(picture, toolbar)? != frame {
                        return Ok(None);
                    }
                    if came == start {
                        return Ok((self.completed_result_with(toolbar)? == (frame, start)
                            && Instant::now() < until)
                            .then_some(start));
                    }
                }
                TapFrame::Missing => (),
                TapFrame::Unsupported => return Ok(None),
            }
            self.hold((NOTICE / 4).min(until.saturating_duration_since(Instant::now())))
                .await?;
        }
        Ok(None)
    }

    pub(super) async fn prepare_clear(
        &mut self,
        expect: &Expect,
        press: Press,
        way: Orientation,
        mut contact: Contact,
    ) -> Result<(), Reason> {
        self.get_ready(expect, press, None, None).await?;
        let surface = self.device.as_ref().and_then(Device::input_surface);
        if contact.live && surface.is_none() {
            return Err(Reason::Interrupted);
        }
        if let Some((front, screen)) = surface {
            self.judge(front, expect)?;
            if screen != contact.screen {
                self.reader.state.layouts.invalidate();
                self.recheck_direction(expect).await?;
                return Err(Reason::ScreenMoved);
            }
            contact.live = true;
        }
        if contact.stationary_since.is_some()
            && let Some((frame, came)) = self.completed_result()
            && frame == contact.frame
            && came.elapsed() >= seen::PAD_QUIET
        {
            contact.confirmed = Some(layout::Confirmed {
                came,
                checked: Instant::now(),
            });
        }
        self.keypad_contact = Some(contact);
        // Ask for direction and app together after permission.
        self.prepared_direction = Some(way);

        Ok(())
    }

    // Both the direction and the process reply can outlast a transient
    // redraw. Keep the original checks active while either is outstanding.
    pub(super) async fn watch_clear<T>(
        &mut self,
        reply: impl Future<Output = T>,
    ) -> Result<T, Reason> {
        if self.touched || !self.keypad_contact.as_ref().is_some_and(|c| c.clear) {
            return Ok(reply.await);
        }
        tokio::pin!(reply);
        loop {
            tokio::select! {
                biased;
                result = &mut reply => return Ok(result),
                () = sleep(NOTICE) => {
                    self.go_on()?;
                    self.check_prepared_view()?;
                    self.check_layout_surface()?;
                }
            }
        }
    }

    // The permission callback can block while both streams lag behind the
    // foreground. A frame already in flight when it returned is not proof.
    // A delayed first poll renews permission and must pass this gate again.
    pub(super) async fn verify_keypad_permit(
        &mut self,
        expect: &Expect,
        before: &BeforeDown,
    ) -> Result<(), Reason> {
        let mut why = PermitWhy::Dispatch;
        self.keypad_permit(expect, before, &mut why)
            .await
            .inspect_err(|_| self.skip(CalculatorSkip::Permit(why)))
    }

    async fn keypad_permit(
        &mut self,
        expect: &Expect,
        before: &BeforeDown,
        why: &mut PermitWhy,
    ) -> Result<(), Reason> {
        let after = Instant::now();
        // A cached heartbeat can still name Calculator after FrontLog has
        // advanced. Compare the live epoch now and again in check_down.
        let latest = self.device.as_ref().and_then(Device::front_revision);
        self.check_dispatch(before, latest.as_ref())?;
        *why = PermitWhy::NoContact;
        let contact = self.keypad_contact.as_ref().ok_or(Reason::Interrupted)?;
        let (frame, live, expected) = (contact.frame, contact.live, contact.screen.clone());
        let mut stationary = contact.stationary_since;
        let clear = contact.clear;
        let mut until = contact.until;
        if live {
            *why = PermitWhy::Surface;
            let (front, screen) = self
                .device
                .as_ref()
                .and_then(Device::input_surface)
                .ok_or(Reason::Interrupted)?;
            self.judge(front, expect)?;
            if screen != expected {
                if screen.orientation != Some(Orientation::Portrait) {
                    // Observe a silent turn without retrying this input.
                    self.recheck_direction(expect).await?;
                }
                return Err(Reason::ScreenMoved);
            }
        }
        let mut repeat = PermitWhy::RepeatEntry;
        loop {
            *why = PermitWhy::Cancelled;
            self.go_on()?;
            let assembling = matches!(
                self.device.as_ref().map(Device::tap_frame),
                Some(crate::control::TapFrame::Missing)
            );
            if stationary.is_none()
                && self.tracks.batch.is_none()
                && after < until
                && (Instant::now() >= until || assembling)
            {
                *why = PermitWhy::IncompleteFrame;
                if let Some(mut contact) = self.settle_selected_clear(until, why).await? {
                    contact.live |= live;
                    stationary = contact.stationary_since;
                    until = contact.until;
                    self.keypad_contact = Some(contact);
                }
            }
            *why = repeat;
            self.check_prepared_view()?;
            if Instant::now() >= until {
                *why = if stationary.is_some() {
                    PermitWhy::DeadlineStatic
                } else {
                    PermitWhy::DeadlineDynamic
                };
                // Only a missed picture deadline can retain a bounds veto.
                // Recheck the original selection, surface and epoch.
                if clear
                    && self.button.is_some()
                    && self.check_layout_surface().is_ok()
                    && self.calculator_frame() == Some(frame)
                    && let Some(contact) = &mut self.keypad_contact
                {
                    contact.timed_out = true;
                }
                return Err(Reason::Interrupted);
            }
            if let Some(since) = stationary {
                if self.stationary_contact(since, after, frame) {
                    break;
                }
            } else if let Some(mark) = self.calculator_frame_after(Some(after)) {
                if mark != frame || Instant::now() >= until {
                    *why = if mark != frame {
                        PermitWhy::FrameChanged
                    } else {
                        PermitWhy::DeadlineDynamic
                    };
                    return Err(Reason::ScreenMoved);
                }
                break;
            }
            // A 20 ms poll can sleep over the last complete access unit
            // in a 60 ms selection. Sample that final interval more often
            // without borrowing time or pixels from before permission.
            let left = until.saturating_duration_since(Instant::now());
            let poll = if stationary.is_none() && left <= NOTICE {
                NOTICE / 4
            } else {
                NOTICE
            };
            *why = PermitWhy::Cancelled;
            self.hold(poll.min(left)).await?;
            repeat = PermitWhy::RepeatPoll;
        }
        if clear || !live || stationary.is_some() {
            // Identical pixels and a lock heartbeat can outlast a silent
            // switch. Every AC needs a post-permission process answer,
            // including complete AX maps and locally reported bounds.
            *why = PermitWhy::Foreground;
            let question = (clear || !live && stationary.is_some())
                .then(|| self.question())
                .transpose()?;
            // The native direction request overlaps the listener's next
            // lock heartbeat. Both must follow permission. If notifications
            // and video both lag, even a new beat can still name the old app.
            *why = PermitWhy::Direction;
            self.recheck_direction(expect).await?;
            let beat_by = after + Duration::from_millis(400);
            loop {
                *why = PermitWhy::RepeatPoll;
                self.check_prepared_view()?;
                if clear {
                    self.check_layout_surface()?;
                }
                if self
                    .news()
                    .is_some_and(|h| h.asked > after && is_expected(&h.front, expect))
                {
                    break;
                }
                *why = PermitWhy::Heartbeat;
                if Instant::now() >= beat_by {
                    return Err(Reason::Interrupted);
                }
                self.hold(NOTICE).await?;
            }
            if let Some(question) = question {
                *why = PermitWhy::Foreground;
                // Retries share the original permission's freshness deadline.
                let (front, _) = Box::pin(
                    self.foreground(ForegroundCheck::Permit(question), after + self.limits.fresh),
                )
                .await?;
                self.judge(front, expect)?;
                self.saw(expected_front(expect), after);
                *why = PermitWhy::RepeatPoll;
                self.check_prepared_view()?;
            }
        }
        // A new packet may have arrived during the lock or list reply.
        // Wait only for an identical, already confirmed AC. A changed
        // picture or a lost stream spends the contact immediately.
        if let Some(since) = stationary {
            while !self.stationary_contact(since, after, frame) {
                *why = PermitWhy::RepeatPoll;
                self.check_prepared_view()?;
                *why = PermitWhy::DeadlineStatic;
                if Instant::now() >= until {
                    return Err(Reason::Interrupted);
                }
                *why = PermitWhy::IncompleteFrame;
                if self.result_frame() != Some(frame) && !self.pending_clear_frame(frame) {
                    return Err(Reason::Interrupted);
                }
                self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                    .await?;
            }
        }
        *why = PermitWhy::Layout;
        self.keypad_contact
            .as_mut()
            .ok_or(Reason::Interrupted)?
            .after = after;
        self.check_layout()
    }

    fn stationary_contact(
        &mut self,
        began: Instant,
        after: Instant,
        frame: seen::FrameMark,
    ) -> bool {
        self.contact_mark() == Some(frame)
            || self.dated_result(began, after) && self.result_frame() == Some(frame)
    }

    fn dated_result(&self, began: Instant, after: Instant) -> bool {
        self.device
            .as_ref()
            .and_then(Device::video_span)
            .is_some_and(|(from, through)| {
                from <= began && through > after && through.elapsed() <= PICTURE_AFTER
            })
    }

    pub(super) fn check_retained(
        &mut self,
        frame: seen::FrameMark,
        came: Instant,
    ) -> Result<(), Reason> {
        if self.completed_result() != Some((frame, came))
            || self.device.as_ref().and_then(Device::launch_frame_start) != Some(came)
        {
            return Err(Reason::ScreenMoved);
        }
        Ok(())
    }

    fn check_layout_surface(&mut self) -> Result<(), Reason> {
        let cache = &self.reader.state.layouts;
        if let Some(opening) = &cache.learning {
            let frame = cache.known.as_ref().ok_or(Reason::Interrupted)?.frame;
            let video = Some((opening.scene, opening.stream.clone()));
            if let Some(came) = opening.retained {
                self.check_retained(frame, came)?;
            }
            if !self.same_video(None, &video) || self.calculator_frame() != Some(frame) {
                return Err(Reason::ScreenMoved);
            }
        }
        let cache = &self.reader.state.layouts;
        let expected = if cache.hit || cache.learning.is_some() {
            let old = cache.known.as_ref().ok_or(Reason::Interrupted)?;
            Some((old.layout.screen(), old.surface))
        } else {
            self.keypad_contact
                .as_ref()
                .map(|c| (c.screen.clone(), c.live))
        };
        if let Some((expected, required)) = expected {
            match self.device.as_ref().and_then(Device::input_surface) {
                Some((front, screen)) => {
                    self.judge(front, &Expect::App(CALCULATOR.into()))?;
                    if screen != expected {
                        return Err(Reason::Interrupted);
                    }
                }
                None if required => return Err(Reason::Interrupted),
                None => {}
            }
            if self.prepared_view.is_none() || self.monitored() != self.prepared_view {
                return Err(Reason::Interrupted);
            }
        }
        Ok(())
    }

    pub(super) fn check_layout(&mut self) -> Result<(), Reason> {
        self.check_layout_surface()?;
        if let Some(contact) = &self.keypad_contact {
            let (after, frame, result) = (contact.after, contact.frame, contact.stationary_since);
            let current = match result {
                Some(began) => self.stationary_contact(began, after, frame),
                None => self.calculator_frame_after(Some(after)) == Some(frame),
            };
            if !current {
                return Err(Reason::Interrupted);
            }
        }
        Ok(())
    }
}
