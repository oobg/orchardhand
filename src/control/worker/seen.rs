//! A video spike can be just a key lighting up. Compare the app pixels
//! on either side of the spike. A sent tap leaves only an exact, local
//! fingerprint for its feedback task. No picture enters the screen cache.

use super::*;
use crate::control::TapFrame;
use rusty_h265::Picture;
use std::{
    hash::{BuildHasher, Hash, Hasher, RandomState},
    sync::LazyLock,
};

pub(super) struct Baseline {
    pixels: Pixels,
    stream: Changes,
    app: Front,
    listener: Option<(u64, u64)>,
    waiting_for_key: bool,
}

enum Pixels {
    Png(u64),
    // Dispatch verifies this exact mark again before down. Compare only
    // a new decoded frame on the same stream for stationary AC feedback.
    Verified(FrameMark),
    Video(TapFrame),
}

impl Baseline {
    pub(super) fn before_rescan(&mut self) {
        // A key request can settle during orientation, after the brief
        // wait. The next scan must still cover every subsequent change.
        // A PNG was already sampled, so its interval can never move.
        if matches!(self.pixels, Pixels::Video(_)) && self.stream.borrow().is_still {
            self.stream.mark_unchanged();
        }
    }

    pub(super) fn covers(&self, watch: &Watched) -> bool {
        (watch.is_clear || self.waiting_for_key)
            && watch
                .changes
                .as_ref()
                .is_some_and(|now| self.stream.same_channel(now))
    }

    pub(super) fn at_down(
        mut self,
        device: &mut impl Device,
        watch: &mut Watched,
        confirmed: Option<FrameMark>,
    ) -> Option<Self> {
        let now = device.changes()?;
        if !self.stream.same_channel(&now) {
            return None;
        }
        if !watch.is_clear {
            // Keep uncertainty out of the permission and pixel checks. Only
            // follow motion if this is still the same unanswered request.
            watch.waiting_for_key = self.waiting_for_key
                && matches!(device.tap_frame(), TapFrame::Missing)
                && !self.stream.has_changed().ok()?;
            return None;
        }
        // A dynamic selection can prove stationary during permission,
        // after baseline() ran. Preserve its verified mark for feedback.
        if let Some(mark) = confirmed {
            self.pixels = Pixels::Verified(mark);
        } else if let Pixels::Video(frame) = &mut self.pixels {
            let scene = *now.borrow();
            *frame = current(device, scene)?;
        }
        (!self.stream.has_changed().ok()?).then_some(self)
    }
}

fn current(device: &impl Device, scene: Scene) -> Option<TapFrame> {
    fresh(device.tap_frame(), scene)
}

fn fresh(frame: TapFrame, scene: Scene) -> Option<TapFrame> {
    let TapFrame::Current { came, .. } = frame else {
        return None;
    };
    let age = Instant::now().checked_duration_since(came)?;
    (age < PAD_QUIET && Some(came) >= scene.last_moved()).then_some(frame)
}

/// A process-local comparison for one delivered Calculator map. Never
/// keep the video frame, or use the lossy feedback comparison for input.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct FrameMark {
    generation: u64,
    pixels: u64,
    pub(super) geometry: [usize; 6],
}

impl FrameMark {
    pub(super) fn same_source(self, other: Self) -> bool {
        self.generation == other.generation && self.geometry == other.geometry
    }
}

#[derive(Clone)]
pub(super) struct Opening {
    pub settle_by: Instant,
    // Only for the ordinary AX fallback. This exact picture must already
    // have been quiet at the sender before the opening window closed.
    pub retained: Option<Instant>,
    // A full quiet interval fit before AX. Keep the sender's proof in
    // reserve in case the scan itself outlasts the launch window.
    pub confirmed: Option<Instant>,
    pub frame: FrameMark,
    pub scene: Scene,
    pub stream: Changes,
}

// A scan may overlap confirmation of a final picture. It may never
// authorize contact on a later frame, or supply a persistent map.
pub(super) struct LaunchVeto {
    frame: FrameMark,
    came: Instant,
    scene: Scene,
    stream: Changes,
}

pub(super) const PAD_QUIET: Duration = crate::control::PAD_QUIET;

impl<C: Connect> Worker<C> {
    pub(super) fn check_launch_veto(&mut self) -> Result<(), Reason> {
        let Some(veto) = &self.launch_veto else {
            return Ok(());
        };
        let video = Some((veto.scene, veto.stream.clone()));
        let expected = (veto.frame, veto.came);
        if expected.1.elapsed() < PAD_QUIET
            || !self.same_video(None, &video)
            || self.completed_result() != Some(expected)
        {
            return Err(Reason::ScreenMoved);
        }
        Ok(())
    }

    fn confirmed_launch_picture(&mut self, frame: FrameMark, until: Instant) -> Option<Instant> {
        let (mark, came) = self.completed_result()?;
        (frame == mark
            && came.elapsed() >= PAD_QUIET
            && self.device.as_ref().and_then(Device::launch_frame_start) == Some(came)
            && Instant::now() < until)
            .then_some(came)
    }

    // The detector can report still during the last part of a launch.
    // Observe the same decoded app pixels throughout a short quiet period
    // before AX. Never substitute the closing picture for the opening one.
    pub(super) async fn opening_frame(
        &mut self,
        settle_by: Instant,
    ) -> Result<Option<Opening>, Reason> {
        let stream = self.device.as_mut().and_then(Device::changes);
        let began = Instant::now();
        let (mut frame, mut quiet) = match self.layout_frame(None) {
            Ok(frame) => (frame, Some(began)),
            Err(VideoSkip::NotStill | VideoSkip::StaleAge) if stream.is_some() => {
                // Pin the decoder and crop even when the initial sample
                // cannot start the quiet interval.
                let frame = self
                    .device
                    .as_ref()
                    .and_then(|device| mark(device.tap_frame()))
                    .ok_or(Reason::ScreenMoved)?;
                (frame, None)
            }
            Err(reason) => {
                self.skip(CalculatorSkip::Frame(reason));
                return Ok(None);
            }
        };
        let stream = stream.ok_or(Reason::ScreenMoved)?;
        let mut scene = *stream.borrow();
        // Keep the existing detector safety wait. Within one still scene
        // allow one decoder catch-up window and one quiet interval total.
        // Decoder output alone cannot keep renewing a cache attempt.
        let deadline = settle_by.min(self.deadline);
        let mut until = deadline.min(began + PICTURE_CALM + PAD_QUIET);
        let mut retained = None;
        let mut redrawn = false;
        while quiet.is_none_or(|first| first.elapsed() < PAD_QUIET) {
            // A queued picture can reach us with less than 150 ms left.
            // Record a fully decoded, sender-confirmed final picture while
            // the window is open. A duplicate poll alone proves nothing.
            if quiet.is_some_and(|since| since + PAD_QUIET > until) && retained.is_none() {
                retained = self.confirmed_launch_picture(frame, until);
            }
            if Instant::now() >= until {
                if let Some(came) = retained {
                    self.check_retained(frame, came)?;
                    break;
                }
                self.skip(CalculatorSkip::Frame(VideoSkip::NotStill));
                if redrawn {
                    // Start ordinary AX, but require proof at its end and
                    // again through dispatch that this exact frame was
                    // already the final one before the scan.
                    let picture = self.device.as_ref().ok_or(Reason::ScreenMoved)?.tap_frame();
                    let TapFrame::Current { came, .. } = picture else {
                        return Err(Reason::ScreenMoved);
                    };
                    if !scene.is_still || came > Instant::now() || mark(picture) != Some(frame) {
                        return Err(Reason::ScreenMoved);
                    }
                    self.launch_veto = Some(Box::new(LaunchVeto {
                        frame,
                        came,
                        scene,
                        stream,
                    }));
                }
                return Ok(None);
            }
            self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                .await?;
            self.check_prepared_view()?;
            let live = self
                .device
                .as_mut()
                .and_then(Device::changes)
                .filter(|live| stream.same_channel(live) && live.has_changed().is_ok())
                .ok_or(Reason::ScreenMoved)?;
            let now = *live.borrow();
            if let Some(came) = retained {
                self.check_retained(frame, came)?;
                if scene != now {
                    return Err(Reason::ScreenMoved);
                }
                continue;
            }
            let next = match self.layout_frame(None) {
                Ok(next) => next,
                Err(
                    reason @ (VideoSkip::NotStill
                    | VideoSkip::StaleAge
                    | VideoSkip::Decoding
                    | VideoSkip::NoKeyframe),
                ) => {
                    // Give only animation the extra time. A stalled decoder
                    // must still take the ordinary AX path promptly.
                    if matches!(reason, VideoSkip::Decoding | VideoSkip::NoKeyframe)
                        && began.elapsed() >= APP_KNOWN
                    {
                        self.skip(CalculatorSkip::Frame(reason));
                        return Ok(None);
                    }
                    quiet = None;
                    continue;
                }
                Err(_) => return Err(Reason::ScreenMoved),
            };
            if !next.same_source(frame) {
                return Err(Reason::ScreenMoved);
            }
            if scene != now {
                until = deadline.min(Instant::now() + PICTURE_CALM + PAD_QUIET);
                redrawn = false;
            } else if frame != next {
                redrawn = true;
            }
            if quiet.is_none() || scene != now || frame != next {
                scene = now;
                frame = next;
                quiet = Some(Instant::now());
            }
        }
        Ok(Some(Opening {
            settle_by: deadline,
            retained,
            confirmed: if retained.is_none() {
                self.confirmed_launch_picture(frame, until)
            } else {
                None
            },
            frame,
            scene,
            stream,
        }))
    }

    pub(super) fn calculator_frame(&mut self) -> Option<FrameMark> {
        self.calculator_frame_after(None)
    }

    pub(super) fn calculator_frame_after(&mut self, after: Option<Instant>) -> Option<FrameMark> {
        self.calculator_layout_frame(after).ok()
    }

    pub(super) fn calculator_layout_frame(
        &mut self,
        after: Option<Instant>,
    ) -> Result<FrameMark, VideoSkip> {
        if !matches!(self.monitored().map(|v| v.front), Some(Front::App(app)) if app == crate::elements::CALCULATOR)
        {
            return Err(VideoSkip::MissingKnown);
        }
        self.layout_frame(after)
    }

    pub(super) fn lost_keypad_video(&mut self, require_picture: bool) -> bool {
        let Some(device) = self.device.as_mut() else {
            return true;
        };
        require_picture && !matches!(device.tap_frame(), TapFrame::Current { .. })
            || device
                .changes()
                .is_none_or(|changes| changes.has_changed().is_err())
    }

    // A retained picture needs positive evidence that the live decoder
    // has caught up and that no input or listener event superseded it.
    pub(super) fn stationary_picture(&self, came: Instant) -> bool {
        let Some(device) = self.device.as_ref() else {
            return false;
        };
        came <= Instant::now() && Some(came) > self.last_input
            && !self.protected_seen && self.reached.is_none()
            && device.stationary_frame(came)
            && device.front_revision().is_some_and(|rev| {
                rev.screen.is_some() && !rev.unclear && !rev.provisional
                    && Some(came) > rev.changed_at
                    && matches!(rev.last.as_deref(), Some(Front::App(id)) if id == crate::elements::CALCULATOR)
            })
    }

    // A fully received, decoded picture can also be the newest of a
    // continuous series. Keep its original receipt time for comparison.
    pub(super) fn completed_result(&mut self) -> Option<(FrameMark, Instant)> {
        self.completed_result_with(None).ok()
    }

    pub(super) fn completed_result_with(
        &mut self,
        toolbar: Option<&snapshot::Toolbar>,
    ) -> Result<(FrameMark, Instant), Reason> {
        let frame = self.result_picture().ok_or(Reason::Interrupted)?;
        let TapFrame::Current { came, .. } = frame else {
            return Err(Reason::Interrupted);
        };
        if !self.stationary_picture(came) {
            return Err(Reason::Interrupted);
        }
        Ok((guarded_mark(frame, toolbar)?, came))
    }

    pub(super) fn stationary_mark(&mut self) -> Option<FrameMark> {
        let (frame, came) = self.completed_result()?;
        (came.elapsed() >= PAD_QUIET).then_some(frame)
    }

    // A newer marked picture can replace a stationary one while the
    // direction or lock reply is in flight. Only a delivered AC that
    // already proved the quiet interval can carry it forward. Callers
    // compare the entire mark and keep the original scene and listener.
    pub(super) fn contact_mark(&mut self) -> Option<FrameMark> {
        let (frame, came) = self.completed_result()?;
        let confirmed = self.keypad_contact.as_ref().and_then(|c| c.confirmed);
        (came.elapsed() >= PAD_QUIET || confirmed.is_some_and(|proof| came > proof.checked))
            .then_some(frame)
    }

    // A new packet can revoke the stationary proof of the retained
    // picture before its replacement is decoded. Only keep waiting for
    // an already confirmed AC. This never supplies evidence at dispatch.
    pub(super) fn pending_clear_frame(&self, expected: FrameMark) -> bool {
        let Some(contact) = &self.keypad_contact else {
            return false;
        };
        let Some(confirmed) = contact.confirmed else {
            return false;
        };
        let Some(frame @ TapFrame::Current { came, .. }) =
            self.device.as_ref().map(Device::tap_frame)
        else {
            return false;
        };
        Instant::now() < contact.until
            && contact.frame == expected
            && Some(came) > self.last_up
            && came == confirmed.came
            && mark(frame) == Some(expected)
    }

    pub(super) fn result_frame(&mut self) -> Option<FrameMark> {
        mark(self.result_picture()?)
    }

    // The overlapping AX scan can finish during a key highlight. Hold
    // one reference to the verified launch picture only until the scan
    // supplies the cut for the keypad fingerprint.
    pub(super) fn launch_picture(&mut self) -> Option<(TapFrame, Changes)> {
        let expected = self.keypad_contact.as_ref()?.frame;
        let (_, stream) = self.watched_still()?;
        let frame = self.result_picture()?;
        (mark(frame.clone())? == expected).then_some((frame, stream))
    }

    pub(super) fn result_picture(&mut self) -> Option<TapFrame> {
        if !matches!(self.monitored()?.front, Front::App(app) if app == crate::elements::CALCULATOR)
        {
            return None;
        }
        let (scene, _) = self.watched_still()?;
        let device = self.device.as_ref()?;
        let frame = device.tap_frame();
        let TapFrame::Current { came, .. } = &frame else {
            return None;
        };
        if Some(*came) < scene.last_moved() || Some(*came) <= self.last_up || *came > Instant::now()
        {
            return None;
        }
        if came.elapsed() >= PAD_QUIET && !self.stationary_picture(*came) {
            let (from, through) = device.video_span()?;
            if from > *came || through < *came || through.elapsed() > PICTURE_AFTER {
                return None;
            }
        }
        Some(frame)
    }

    pub(super) fn pad_picture(&mut self) -> Option<(TapFrame, Changes)> {
        // Include even the top strip if a control extends into it.
        // These pixels can veto a comparison, never select a target.
        let (scene, stream) = self.watched_still()?;
        let frame = current(self.device.as_ref()?, scene).or_else(|| self.result_picture())?;
        Some((frame, stream))
    }

    // Unlike the per-process FrameMark, this evidence has to survive
    // reconnection. Bind it to the exact frame used to authorize the map.
    pub(super) fn keypad_digest(&mut self, from: f64, expected: FrameMark) -> Option<[u8; 32]> {
        if !(crate::control::TOP_EDGE..1.).contains(&from) {
            return None;
        }
        let frame = self.result_picture()?;
        if mark(frame.clone())? != expected {
            return None;
        }
        fingerprint(frame, from)
    }

    pub(super) fn still_frame_after(&mut self, after: Option<Instant>) -> Option<FrameMark> {
        self.layout_frame(after).ok()
    }

    pub(super) fn layout_frame(&mut self, after: Option<Instant>) -> Result<FrameMark, VideoSkip> {
        let scene = self.watched_still().map(|(scene, _)| scene);
        let device = self.device.as_ref().ok_or(VideoSkip::NoPackets)?;
        let frame = device.tap_frame();
        let TapFrame::Current { came, .. } = &frame else {
            return Err(device.video_skip());
        };
        let scene = scene.ok_or(VideoSkip::NotStill)?;
        if after.is_some_and(|at| *came <= at) {
            return Err(VideoSkip::StaleAge);
        }
        if let Some(frame) = fresh(frame, scene) {
            return mark(frame).ok_or(VideoSkip::Mismatch);
        }
        // A pre-selection picture cannot satisfy a post-selection check.
        after
            .is_none()
            .then(|| self.stationary_mark())
            .flatten()
            .ok_or(VideoSkip::StaleAge)
    }
}

// Bind only pure pixel computations to the immutable allocation. A Weak
// prevents address reuse without retaining the decoded planes. Keep the
// common full-frame and keypad cuts across worker thread migrations.
#[derive(Default)]
struct Evidence {
    mark: std::sync::OnceLock<Option<FrameMark>>,
    sha: std::sync::OnceLock<Option<[u8; 32]>>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Region {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Region {
    pub(super) fn rows(top: f64, bottom: f64) -> Self {
        Self {
            left: 0.,
            top,
            right: 1.,
            bottom,
        }
    }
}

struct Entry {
    picture: std::sync::Weak<Picture>,
    generation: u64,
    region: Region,
    evidence: std::sync::Arc<Evidence>,
}

fn evidence(
    picture: &std::sync::Arc<Picture>,
    generation: u64,
    region: Region,
) -> std::sync::Arc<Evidence> {
    use std::sync::{Arc, Mutex};
    static CACHE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
    let mut entries = CACHE.lock().unwrap_or_else(|err| err.into_inner());
    // Allocation identity also fixes crop, plane layout and both depths.
    if let Some(hit) = entries.iter().find(|e| {
        e.generation == generation
            && e.region == region
            && e.picture.as_ptr() == Arc::as_ptr(picture)
    }) {
        return hit.evidence.clone();
    }
    entries.retain(|e| e.picture.strong_count() != 0);
    if entries.len() >= 16 {
        entries.remove(0);
    }
    let evidence = Arc::new(Evidence::default());
    entries.push(Entry {
        picture: Arc::downgrade(picture),
        generation,
        region,
        evidence: evidence.clone(),
    });
    evidence
}

fn fingerprint(frame: TapFrame, from: f64) -> Option<[u8; 32]> {
    let TapFrame::Current {
        picture,
        generation,
        ..
    } = frame
    else {
        return None;
    };
    *evidence(&picture, generation, Region::rows(from, 1.))
        .sha
        .get_or_init(|| hash_rows(&picture, from))
}

fn hash_rows(picture: &Picture, from: f64) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update([
        picture.chroma_format_idc,
        picture.bit_depth_luma,
        picture.bit_depth_chroma,
    ]);
    let mut bytes = Vec::new();
    visit_rows(picture, Region::rows(from, 1.), |row| {
        bytes.clear();
        bytes.extend(row.iter().flat_map(|sample| sample.to_le_bytes()));
        digest.update(&bytes);
    })?;
    Some(digest.finalize().into())
}

pub(super) fn mark(frame: TapFrame) -> Option<FrameMark> {
    mark_region(frame, Region::rows(crate::control::TOP_EDGE, 1.))
}

// The normal app mark omits the sharing indicator. During AC selection
// check every pinned control on this same output, even above TOP_EDGE.
pub(super) fn guarded_mark(
    frame: TapFrame,
    toolbar: Option<&snapshot::Toolbar>,
) -> Result<FrameMark, Reason> {
    if toolbar.is_some_and(|guard| !guard.matches(&frame)) {
        return Err(Reason::ScreenMoved);
    }
    mark(frame).ok_or(Reason::Interrupted)
}

pub(super) fn mark_region(frame: TapFrame, region: Region) -> Option<FrameMark> {
    let TapFrame::Current {
        generation,
        picture,
        ..
    } = frame
    else {
        return None;
    };
    *evidence(&picture, generation, region)
        .mark
        .get_or_init(|| hash_mark(&picture, generation, region))
}

fn hash_mark(picture: &Picture, generation: u64, region: Region) -> Option<FrameMark> {
    let (x, y, width, height) = picture.crop;
    static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    let mut digest = KEY.build_hasher();
    (
        picture.width(),
        picture.height(),
        picture.crop,
        picture.chroma_format_idc,
        picture.bit_depth_luma,
        picture.bit_depth_chroma,
    )
        .hash(&mut digest);
    visit_rows(picture, region, |row| row.hash(&mut digest))?;
    Some(FrameMark {
        generation,
        pixels: digest.finish(),
        geometry: [picture.width(), picture.height(), x, y, width, height],
    })
}

fn visit_rows(picture: &Picture, region: Region, mut visit: impl FnMut(&[u16])) -> Option<()> {
    let (x, y, width, height) = picture.crop;
    if width == 0
        || height <= width
        || width > picture.width().saturating_sub(x)
        || height > picture.height().saturating_sub(y)
    {
        return None;
    }
    let Region {
        left,
        top,
        right,
        bottom,
    } = region;
    if !(0.0..right).contains(&left) || right > 1. || !(0.0..bottom).contains(&top) || bottom > 1. {
        return None;
    }
    // Round each protected rectangle out on both axes, including
    // subsampled chroma shared with the display at any of its edges.
    let left = x + (width as f64 * left).floor() as usize;
    let right = x + (width as f64 * right).ceil() as usize;
    let top = y + (height as f64 * top).floor() as usize;
    let bottom = y + (height as f64 * bottom).ceil() as usize;
    for (i, plane) in picture.planes.iter().enumerate() {
        let (dx, dy) = match (i, picture.chroma_format_idc) {
            (0, _) | (_, 3) => (1, 1),
            (_, 0) => continue,
            (_, 1) => (2, 2),
            (_, 2) => (2, 1),
            _ => return None,
        };
        let rows = top / dy..bottom.div_ceil(dy);
        let columns = left / dx..right.div_ceil(dx);
        if rows.end > plane.height || columns.end > plane.width {
            return None;
        }
        for row in rows {
            visit(&plane.row(row)[columns.clone()]);
        }
    }
    Some(())
}

impl<C: Connect> Worker<C> {
    // A sent tap returns at lift. Compare in the existing feedback window
    // without taking the worker, requesting a frame or holding any pixels.
    pub(super) fn follow_flash(
        &mut self,
        before: Baseline,
        request: oneshot::Receiver<(Instant, oneshot::Sender<bool>)>,
        mut answer: Answered,
        down: Instant,
    ) -> Option<()> {
        let Pixels::Video(frame) = before.pixels else {
            return None;
        };
        let old = mark(frame)?;
        let listener = before.listener?;
        let device = self.device.as_mut()?;
        let sample = device.tap_observer()?;
        let fronts = device.fronts()?;
        let last = self.last_down.subscribe();
        let unseen = self.limits.unseen;
        let limit = self.limits.change + DRAWN;
        let mut stream = before.stream;
        tokio::spawn(async move {
            let Ok((changed, reply)) = request.await else {
                return;
            };
            let check = async move {
                let front = answer.wait_for(Option::is_some).await.ok()?.clone()?;
                if front.ok()? != before.app {
                    return None;
                }
                loop {
                    if *last.borrow() != Some(down) {
                        return None;
                    }
                    let scene = *stream.borrow_and_update();
                    if scene.is_still && scene.changed >= Some(changed) {
                        let since = scene
                            .settled
                            .filter(|at| Some(*at) >= scene.changed)
                            .unwrap_or_else(Instant::now);
                        tokio::select! {
                            result = stream.changed() => { result.ok()?; continue; }
                            () = sleep_until(since + DRAWN) => {}
                        }
                        let (frame, rev) = sample()?;
                        let same = mark(fresh(frame, scene)?)? == old;
                        fronts.has_changed().ok()?;
                        let heard = fronts.borrow();
                        let heard = heard.as_ref()?;
                        return Some(
                            same && !stream.has_changed().ok()?
                                && *last.borrow() == Some(down)
                                && heard.asked.elapsed() <= unseen
                                && heard.moving_since.is_none()
                                && heard.front == before.app
                                && rev.last.as_deref() == Some(&before.app)
                                && !rev.unclear
                                && !rev.provisional
                                && rev.screen.is_some()
                                && listener == (rev.source, rev.app_changes),
                        );
                    }
                    stream.changed().await.ok()?;
                }
            };
            let _ = reply.send(timeout(limit, check).await.ok().flatten() == Some(true));
        });
        Some(())
    }
}

// HEVC is lossy. Compare small local runs in every plane so a changed
// digit cannot disappear in an average over a mostly stationary screen.
fn similar(a: &Picture, b: &Picture, way: Orientation) -> bool {
    let (x, y, width, height) = a.crop;
    if a.crop != b.crop
        || a.chroma_format_idc != b.chroma_format_idc
        || a.bit_depth_luma != b.bit_depth_luma
        || a.bit_depth_chroma != b.bit_depth_chroma
        || width == 0
        || height == 0
        || width > a.width().saturating_sub(x)
        || height > a.height().saturating_sub(y)
    {
        return false;
    }
    let whole = way.is_landscape() && width < height;
    for (i, (left, right)) in a.planes.iter().zip(&b.planes).enumerate() {
        // The conformance window is in luma samples. The coded planes
        // include padding, and chroma may be subsampled in either axis.
        let (dx, dy) = match (i, a.chroma_format_idc) {
            (0, _) | (_, 3) => (1, 1),
            (_, 0) => continue,
            (_, 1) => (2, 2),
            (_, 2) => (2, 1),
            _ => return false,
        };
        let columns = x / dx..(x + width).div_ceil(dx);
        let mut rows = y / dy..(y + height).div_ceil(dy);
        if columns.end > left.width.min(right.width) || rows.end > left.height.min(right.height) {
            return false;
        }
        if !whole {
            rows.start += (rows.len() as f64 * crate::control::TOP_EDGE).ceil() as usize;
        }
        if rows.is_empty() {
            return false;
        }
        let depth = if i == 0 {
            a.bit_depth_luma
        } else {
            a.bit_depth_chroma
        };
        if !(8..=12).contains(&depth) {
            return false;
        }
        let shift = depth - 8;
        for y in rows {
            let left = &left.row(y)[columns.clone()];
            let right = &right.row(y)[columns.clone()];
            if left == right {
                continue;
            }
            for (a, b) in left.chunks(8).zip(right.chunks(8)) {
                let mut sum = 0;
                for (x, y) in a.iter().zip(b) {
                    let delta = x.abs_diff(*y) >> shift;
                    if delta > 48 {
                        return false;
                    }
                    sum += delta;
                }
                if usize::from(sum) > 8 * a.len() {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
#[test]
fn a_video_comparison_uses_only_the_display_crop_on_every_plane() {
    let way = Orientation::Portrait;
    let mut plain = Picture::new(32, 64, 1, 8, 8);
    plain.crop = (0, 0, 32, 62);
    let mut drawn = plain.clone();
    drawn.planes[0].row_mut(62).fill(255);
    drawn.planes[0].row_mut(63).fill(255);
    assert!(similar(&plain, &drawn, way));
    drawn.planes[0].row_mut(61)[31] = 255;
    assert!(!similar(&plain, &drawn, way));
    assert!(similar(&plain, &Picture::new(32, 62, 1, 8, 8), way));
    for crop in [(0, 0, 0, 62), (1, 0, 32, 62), (0, usize::MAX, 32, 62)] {
        drawn.crop = crop;
        assert!(!similar(&drawn, &drawn, way));
    }

    for (format, sx, sy) in [(1, 2, 2), (2, 2, 1), (3, 1, 1)] {
        let mut plain = Picture::new(40, 72, format, 8, 8);
        plain.crop = (4, 6, 32, 60);
        for (i, dx, dy) in [(0, 1, 1), (1, sx, sy), (2, sx, sy)] {
            let mut drawn = plain.clone();
            let plane = &mut drawn.planes[i];
            plane.row_mut(40 / dy)[4 / dx - 1] = 255;
            plane.row_mut(40 / dy)[36 / dx] = 255;
            plane.row_mut(66 / dy).fill(255);
            plane.row_mut(6 / dy).fill(255); // The clock starts inside the crop.
            assert!(similar(&plain, &drawn, way), "{format} plane {i}");
            assert!(!similar(&plain, &drawn, Orientation::LandscapeRight));
            drawn.planes[i].row_mut(66 / dy - 1)[36 / dx - 1] = 255;
            assert!(!similar(&plain, &drawn, way), "{format} plane {i}");
        }
    }
}

#[cfg(test)]
#[test]
fn a_video_comparison_ignores_the_clock_and_compression_noise_but_sees_local_changes() {
    let plain = Picture::new(32, 64, 1, 8, 8);
    let mut drawn = plain.clone();
    drawn.planes[0].row_mut(0).fill(255);
    drawn.planes[0].row_mut(40).fill(3);
    assert!(similar(&plain, &drawn, Orientation::Portrait));
    assert!(!similar(&plain, &drawn, Orientation::LandscapeRight));
    drawn.planes[1].row_mut(10)[..8].fill(16);
    assert!(!similar(&plain, &drawn, Orientation::Portrait));
    drawn.planes[1].row_mut(10).fill(0);
    drawn.planes[0].row_mut(40)[3] = 255;
    assert!(!similar(&plain, &drawn, Orientation::Portrait));
}

fn pixels(png: Vec<u8>, way: Orientation) -> Option<u64> {
    static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    let image = crate::control::picture::decode(&png)?;
    // The clock and the screen-sharing indicator can change on every frame.
    // A landscape interface can arrive in a portrait buffer. Keep the
    // whole frame when the status bar is not at the top of the buffer.
    let top = if way.is_landscape() && image.width < image.height {
        0
    } else {
        (image.height as f64 * crate::control::TOP_EDGE).ceil() as usize
    };
    let app = image.data.get(top * image.line..)?;
    (!app.is_empty()).then(|| KEY.hash_one((image.width, image.height, image.pixel, app)))
}

impl<C: Connect> Worker<C> {
    // A layout change can be the result itself. A local touch, interruption,
    // lock or app switch breaks the comparison even if the same app returns.
    fn same_app(&mut self, app: &Front, listener: Option<(u64, u64)>) -> bool {
        if self.protected_seen
            || self.reached.is_some()
            || self.may_show().is_err()
            || self.may_read(app, false).is_err()
            || self.go_on().is_err()
        {
            return false;
        }
        if let Some((source, generation)) = listener {
            return self.monitored().is_some_and(|view| {
                view.front == *app && view.source == source && view.app_changes == generation
            });
        }
        self.keep_out.is_empty()
            && self.front_source().is_none()
            && self.device.as_mut().and_then(Device::fronts).is_none()
    }

    async fn captured_pixels(&mut self, app: &Front, listener: Option<(u64, u64)>) -> Option<u64> {
        self.same_app(app, listener).then_some(())?;
        let (scene, stream) = self.watched_still()?;
        // A missed sample alone isn't evidence of a missed input.
        let way = self.direction?;
        let stopped = over(self.turn.clone(), self.closing.clone());
        let limit = self.limits.change;
        let sample = async {
            let result = self.device.as_mut()?.capture().await;
            self.note(&result);
            let image = result.ok().filter(|image| is_whole_png(image))?;
            tokio::task::spawn_blocking(move || pixels(image, way))
                .await
                .ok()?
        };
        let value = tokio::select! {
            biased;
            () = stopped => return None,
            value = timeout(limit, sample) => value.ok()??,
        };
        let (now, live) = self.watched_still()?;
        (stream.same_channel(&live) && scene == now && self.same_app(app, listener))
            .then_some(value)
    }

    /// Prime only a cold decoder, never replace the evidence for a cache
    /// hit. A row can overlap warmup with its mandatory keypad scan.
    pub(super) fn prime_keypad(&mut self) -> bool {
        let Some(device) = self.device.as_mut().filter(|d| d.needs_tap_frame()) else {
            return false;
        };
        device.request_tap_frame(Instant::now() + PICTURE_AFTER);
        true
    }

    /// A requested key frame breaks motion coverage. Let the detector
    /// settle before taking the first sample used for a named tap. If it
    /// stays uncertain, ordinary comparison rules still apply.
    pub(super) async fn prime_clear(&mut self) -> Result<bool, Reason> {
        if !self.prime_keypad() {
            return Ok(false);
        }
        let until = Instant::now() + PICTURE_AFTER;
        loop {
            self.check_prepared_view()?;
            let Some(scene) = self.scene() else { break };
            if scene.is_still && current(self.device.as_ref().unwrap(), scene).is_some() {
                break;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // A lost key request expires after one second. Never count
                // that expiry as proof of stillness on an earlier scan.
                if !scene.is_still && scene.changed.is_some() {
                    let stop = until + Duration::from_secs(1);
                    while Instant::now() < stop && self.scene().is_some_and(|s| !s.is_still) {
                        self.hold(NOTICE).await?;
                        self.check_prepared_view()?;
                    }
                }
                break;
            }
            self.hold(left.min(NOTICE)).await?;
        }
        Ok(true)
    }

    // Return true only if the request left a previously still scene uncertain.
    async fn prepare_tap_video(
        &mut self,
        stream: &mut Changes,
        app: &Front,
        listener: Option<(u64, u64)>,
        scan_began: Instant,
    ) -> Option<bool> {
        // Asking for a key can force a rescan, and expiry during that
        // check can force another. Only the first scan is already done.
        // The iPhone reads direction alongside AX, so allow a full scan
        // interval for each direction check, including the first.
        let now = Instant::now();
        let until = now + PICTURE_AFTER;
        let scan = now.duration_since(scan_began).max(PICTURE_AFTER);
        let trip = self.soonest();
        let direction = scan.max(trip);
        let checks = scan * (TAP_READINGS - 1) + direction * TAP_READINGS;
        let reserve = checks + self.limits.tap_hold + trip;
        if self.deadline.saturating_duration_since(until) <= reserve {
            return Some(false);
        }
        self.device.as_mut()?.request_tap_frame(until);
        loop {
            stream.has_changed().ok()?;
            self.same_app(app, listener).then_some(())?;
            let scene = *stream.borrow_and_update();
            if self.is_clear(scene) && current(self.device.as_ref()?, scene).is_some() {
                return Some(false);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // Arming can still finish the decode. Only at_down can
                // adopt the picture, without waiting after permission.
                return Some(!scene.is_still && scene.changed.is_some_and(|at| at >= now));
            }
            self.nap(left.min(NOTICE)).await;
        }
    }

    pub(super) async fn baseline(
        &mut self,
        after: After,
        app: &Front,
        point: Point,
        scan_began: Option<Instant>,
    ) -> Option<Baseline> {
        let sent = after == After::Nothing
            && self.direction == Some(Orientation::Portrait)
            && matches!(app, Front::App(id) if id == crate::elements::CALCULATOR);
        if !(after == After::Change || sent)
            || !self.trust_events
            || self.tracks.batch.is_some()
            || point.y() < crate::control::TOP_EDGE
        {
            return None;
        }
        let (scene, mut stream) = self.watched_still()?;
        if !self.is_clear(scene) {
            return None;
        }
        let listener = self.monitored().map(|v| (v.source, v.app_changes));
        self.same_app(app, listener).then_some(())?;
        let mut waiting_for_key = false;
        let verified = self
            .keypad_contact
            .as_ref()
            .filter(|c| !sent && c.stationary_since.is_some())
            .map(|c| c.frame)
            .filter(|mark| self.stationary_mark() == Some(*mark));
        let pixels = match (verified, self.device.as_ref()?.tap_frame()) {
            (Some(mark), _) => Pixels::Verified(mark),
            (None, TapFrame::Unsupported) if sent => return None,
            (None, TapFrame::Unsupported) => {
                Pixels::Png(self.captured_pixels(app, listener).await?)
            }
            (None, frame) => {
                // Only the comparison starts anew. The AX reading and
                // permission checks still cover every intervening change.
                if !sent
                    && fresh(frame, scene).is_none()
                    && let Some(began) = scan_began
                {
                    waiting_for_key = self
                        .prepare_tap_video(&mut stream, app, listener, began)
                        .await?;
                }
                Pixels::Video(TapFrame::Missing)
            }
        };
        Some(Baseline {
            pixels,
            stream,
            app: app.clone(),
            listener,
            waiting_for_key,
        })
    }

    pub(super) async fn restored(
        &mut self,
        before: Baseline,
        mut answer: Answered,
        changed: Instant,
    ) -> bool {
        let until = Instant::now() + self.limits.change + DRAWN;
        let compare = async {
            let delivered = answer.wait_for(Option::is_some).await.ok()?.clone()?;
            if delivered.ok()? != before.app {
                return None;
            }
            if let Pixels::Verified(old) = before.pixels {
                let until = until.min(Instant::now() + DRAWN);
                loop {
                    self.same_app(&before.app, before.listener).then_some(())?;
                    if let Some((scene, live)) = self.watched_still()
                        && live.same_channel(&before.stream)
                        && scene.changed >= Some(changed)
                        && let Some(now) = self.stationary_mark()
                    {
                        return Some(
                            now == old
                                && !live.has_changed().ok()?
                                && self.same_app(&before.app, before.listener),
                        );
                    }
                    if Instant::now() >= until {
                        return None;
                    }
                    self.hold(NOTICE.min(until.saturating_duration_since(Instant::now())))
                        .await
                        .ok()?;
                }
            }
            // Compare from the observed spike, even when it was too early
            // to attribute. Only a return to the same pixels can explain it.
            self.until_drawn_since(Some(changed), until).await.ok()?;
            let (scene, now) = self.watched_still()?;
            if !now.same_channel(&before.stream) || Instant::now() >= until {
                return None;
            }
            let same = match before.pixels {
                Pixels::Png(old) => {
                    self.captured_pixels(&before.app, before.listener).await? == old
                }
                Pixels::Video(TapFrame::Current {
                    generation,
                    picture: old,
                    ..
                }) => {
                    self.same_app(&before.app, before.listener).then_some(())?;
                    let TapFrame::Current {
                        generation: next,
                        picture,
                        came,
                    } = current(self.device.as_ref()?, scene)?
                    else {
                        return None;
                    };
                    if generation != next || came <= changed {
                        return None;
                    }
                    let way = self.direction?;
                    tokio::task::spawn_blocking(move || similar(&old, &picture, way))
                        .await
                        .ok()?
                }
                Pixels::Video(_) | Pixels::Verified(_) => return None,
            };
            let (_, live) = self.watched_still()?;
            Some(
                same && now.same_channel(&live)
                    && !now.has_changed().ok()?
                    && self.same_app(&before.app, before.listener),
            )
        };
        tokio::time::timeout_at(until, compare).await.ok().flatten() == Some(true)
    }
}

#[test]
#[ignore]
fn perf_t2_suite_seen_mark_and_keypad_sha() {
    use std::{hint::black_box, sync::Arc};
    for depth in [8, 10, 12] {
        let mut pic = Picture::new(1284, 2778, 1, depth, depth);
        let mut seed = 42u32;
        for plane in &mut pic.planes {
            for y in 0..plane.height {
                for value in plane.row_mut(y) {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *value = (seed >> (32 - depth)) as u16;
                }
            }
        }
        pic.crop = (1, 3, 1282, 2774);
        let frame = TapFrame::Current {
            picture: Arc::new(pic),
            generation: 42,
            came: Instant::now(),
        };
        let query = || {
            (
                mark(black_box(frame.clone())).unwrap(),
                fingerprint(black_box(frame.clone()), 0.55).unwrap(),
            )
        };
        let expected = query();
        println!("T2 sha{depth} {:02x?}", expected.1);
        for repeats in [20, 100] {
            crate::control::picture::bench_t2(&format!("seen{depth}x{repeats}"), || {
                for _ in 0..repeats {
                    assert!(black_box(query()) == expected);
                }
            });
        }
    }
}

#[test]
fn evidence_tracks_allocation_generation_and_cut() {
    use std::sync::Arc;
    for depth in [8, 10, 12] {
        let mut pic = Arc::new(Picture::new(32, 64, 1, depth, depth));
        let frame = |pic: &Arc<Picture>, generation| TapFrame::Current {
            picture: pic.clone(),
            generation,
            came: Instant::now(),
        };
        let weak = Arc::downgrade(&pic);
        for from in [0.07, 0.55, 0.07] {
            for generation in [1, 2] {
                assert!(
                    mark_region(frame(&pic, generation), Region::rows(from, 1.))
                        == hash_mark(&pic, generation, Region::rows(from, 1.))
                );
                assert_eq!(
                    fingerprint(frame(&pic, generation), from),
                    hash_rows(&pic, from)
                );
            }
        }
        let before = fingerprint(frame(&pic, 1), 0.55);
        Arc::make_mut(&mut pic).planes[2].row_mut(30)[0] = 1;
        assert!(weak.upgrade().is_none());
        assert_ne!(fingerprint(frame(&pic, 1), 0.55), before);
        assert_eq!(Arc::strong_count(&pic), 1);
    }
}

#[test]
fn display_edges_keep_shared_chroma_on_both_sides() {
    // The display starts and ends halfway through chroma samples.
    let left = Region {
        right: 9. / 32.,
        ..Region::rows(0.25, 0.5)
    };
    let right = Region {
        left: 23. / 32.,
        ..Region::rows(0.25, 0.5)
    };
    let picture = Picture::new(32, 64, 1, 10, 10);
    let sides = |picture| {
        let frame = TapFrame::Current {
            picture: std::sync::Arc::new(picture),
            generation: 1,
            came: Instant::now(),
        };
        [left, right].map(|region| mark_region(frame.clone(), region).unwrap())
    };
    let original = sides(picture.clone());
    for (x, expected) in [(4, [true, false]), (7, [false, false]), (11, [false, true])] {
        let mut changed = picture.clone();
        changed.planes[1].row_mut(9)[x] = 1;
        let now = sides(changed);
        assert_eq!([now[0] != original[0], now[1] != original[1]], expected);
    }
}
