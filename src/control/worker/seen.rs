//! A video spike can be just a key lighting up. Compare the app pixels
//! on either side of the spike. A sent tap leaves only an exact, local
//! fingerprint for its feedback task. No picture enters the screen cache.

use super::*;
use crate::control::{ClearEnd, PadTrace, TapFrame};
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
    /// The last picture before the finger.
    looked: TapFrame,
    /// Where a Clear changes the number.
    number: Option<Region>,
}

/// A Clear can take effect long before the whole screen is still. The number
/// has to be another one for a while, so that what only flashes does not count.
struct NewNumber {
    old: TapFrame,
    area: Region,
    /// When the finger had changed something.
    changed: Instant,
    /// The first picture of it, and when it was seen.
    now: Option<(TapFrame, Instant)>,
}

impl NewNumber {
    fn of(before: &Baseline, changed: Instant) -> Option<Self> {
        let old = match &before.pixels {
            Pixels::Video(frame) => frame.clone(),
            Pixels::Verified(pinned) => {
                Some(before.looked.clone()).filter(|old| mark(old.clone()) == Some(*pinned))?
            }
            Pixels::Png(_) => return None,
        };
        Some(Self {
            old,
            area: before.number?,
            changed,
            now: None,
        })
    }

    /// Whether it has been the same new number for long enough. `is_last` tells
    /// whether nothing can have come after this picture.
    fn is_there(&mut self, frame: TapFrame, is_last: bool) -> bool {
        let is_new = match &frame {
            TapFrame::Current { came, .. } => *came > self.changed,
            _ => false,
        };
        if !is_new || region_same(&self.old, &frame, self.area) != Some(false) {
            self.now = None;
            return false;
        }
        match &self.now {
            Some((first, since)) if region_same(first, &frame, self.area) == Some(true) => {
                is_last && since.elapsed() >= DRAWN
            }
            _ => {
                self.now = Some((frame, Instant::now()));
                false
            }
        }
    }
}

enum Pixels {
    Png(u64),
    // Dispatch verifies this exact mark again before down. Compare only
    // a new decoded frame on the same stream for stationary AC feedback.
    Verified(FrameMark),
    Video(TapFrame),
}

impl Baseline {
    pub(super) fn looked(&self) -> Option<Arc<Picture>> {
        pads::picture_of(&self.looked)
    }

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
        self.looked = device.tap_frame();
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

pub(super) fn current(device: &impl Device, scene: Scene) -> Option<TapFrame> {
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

pub(super) const PAD_QUIET: Duration = crate::control::PAD_QUIET;

impl<C: Connect> Worker<C> {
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
        pad_digest(self.result_picture()?, from, expected)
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

pub(super) fn pad_digest(frame: TapFrame, from: f64, expected: FrameMark) -> Option<[u8; 32]> {
    if !(crate::control::TOP_EDGE..1.).contains(&from) || mark(frame.clone())? != expected {
        return None;
    }
    fingerprint(frame, from)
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

/// The rows and columns of a region in one plane, and how many pixels of the
/// screen share one of its samples.
struct Span {
    plane: usize,
    rows: std::ops::Range<usize>,
    columns: std::ops::Range<usize>,
    shared: (usize, usize),
}

fn spans(picture: &Picture, region: Region) -> Option<Vec<Span>> {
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
    let mut spans = Vec::with_capacity(3);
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
        spans.push(Span {
            plane: i,
            rows,
            columns,
            shared: (dx, dy),
        });
    }
    Some(spans)
}

fn visit_rows(picture: &Picture, region: Region, mut visit: impl FnMut(&[u16])) -> Option<()> {
    for span in spans(picture, region)? {
        let plane = &picture.planes[span.plane];
        for row in span.rows {
            visit(&plane.row(row)[span.columns.clone()]);
        }
    }
    Some(())
}

/// Leaves only the rows that a comparison of what is below `from` looks at, as a
/// part of the height. Nothing is left if there can be none.
pub(super) fn paint_over(picture: &mut Picture, from: f64) {
    let left = spans(picture, Region::rows(from, 1.)).unwrap_or_default();
    for (i, plane) in picture.planes.iter_mut().enumerate() {
        let span = left.iter().find(|span| span.plane == i);
        for row in 0..span.map_or(plane.height, |span| span.rows.start) {
            plane.row_mut(row).fill(0);
        }
    }
}

/// Counts the samples of brightness and color that differ at all, on the keys
/// and in the parts around them. A key reaches halfway to the next one, and two
/// names of one key are one. `None` if the pictures cannot be compared.
pub(super) fn difference(
    old: &Picture,
    now: &Picture,
    regions: &[Region],
    keys: &[[f64; 2]],
) -> Option<crate::control::PadDiff> {
    let of = |p: &Picture| {
        let depths = (p.bit_depth_luma, p.bit_depth_chroma);
        (p.width(), p.height(), p.crop, p.chroma_format_idc, depths)
    };
    if of(old) != of(now) {
        return None;
    }
    let (x, y, width, height) = old.crop;
    // Squared, and so is the reach.
    let apart = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2);
    let mut centers: Vec<(f64, f64)> = vec![];
    for key in keys {
        let at = (
            x as f64 + key[0] * width as f64,
            y as f64 + key[1] * height as f64,
        );
        if centers.iter().all(|other| apart(*other, at) >= 1.) {
            centers.push(at);
        }
    }
    let mut reach = f64::INFINITY;
    for (i, a) in centers.iter().enumerate() {
        for b in &centers[i + 1..] {
            reach = reach.min(apart(*a, *b) / 4.);
        }
    }
    let rows = centers.iter().map(|key| key.1);
    let first = rows.clone().fold(f64::INFINITY, f64::min) - reach.sqrt();
    let last = rows.fold(f64::NEG_INFINITY, f64::max) + reach.sqrt();
    // Whether anything differs on it, and whether strongly.
    let mut hit = vec![(false, false); centers.len()];
    let mut all = crate::control::PadDiff::default();
    for region in regions {
        for span in spans(old, *region)? {
            let depth = match span.plane {
                0 => old.bit_depth_luma,
                _ => old.bit_depth_chroma,
            };
            let (dx, dy) = span.shared;
            for row in span.rows {
                let a = &old.planes[span.plane].row(row)[span.columns.clone()];
                let b = &now.planes[span.plane].row(row)[span.columns.clone()];
                if a == b {
                    continue;
                }
                // No point is within reach of two keys, and few are in this row.
                let y = (row * dy) as f64;
                let in_row: Vec<_> = (centers.iter().enumerate())
                    .filter(|(_, key)| (key.1 - y).powi(2) <= reach)
                    .collect();
                let shift = depth.saturating_sub(8);
                for (i, (a, b)) in a.chunks(8).zip(b.chunks(8)).enumerate() {
                    let deltas = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
                    let (mut points, mut most) = (0, 0);
                    for delta in deltas.filter(|delta| *delta != 0) {
                        points += 1;
                        most = most.max(delta);
                    }
                    if points == 0 {
                        continue;
                    }
                    let is_strong = !is_noise(a, b, shift);
                    let column = span.columns.start + i * 8 + a.len() / 2;
                    let at = ((column * dx) as f64, y);
                    let part = match in_row.iter().find(|(_, key)| apart(**key, at) <= reach) {
                        Some((key, _)) => {
                            hit[*key].0 = true;
                            hit[*key].1 |= is_strong;
                            &mut all.on_keys
                        }
                        None if y < first => &mut all.above,
                        None if y > last => &mut all.below,
                        None => &mut all.between,
                    };
                    // As if every sample had 8 bits, and never down to 0.
                    part.max = part.max.max(most.div_ceil(1 << shift));
                    match is_strong {
                        true => part.strong += points,
                        false => part.faint += points,
                    }
                }
            }
        }
    }
    all.keys = hit.iter().filter(|hit| hit.0).count() as u32;
    all.strong_keys = hit.iter().filter(|hit| hit.1).count() as u32;
    Some(all)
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

pub(super) fn looks_same(old: &TapFrame, now: &TapFrame) -> bool {
    let (
        TapFrame::Current {
            picture: a,
            generation: from,
            ..
        },
        TapFrame::Current {
            picture: b,
            generation: to,
            ..
        },
    ) = (old, now)
    else {
        return false;
    };
    from == to && similar(a, b, Orientation::Portrait)
}

/// Whether the compression alone can explain how a run of up to 8 samples differs.
fn is_noise(a: &[u16], b: &[u16], shift: u8) -> bool {
    let mut sum = 0;
    for (x, y) in a.iter().zip(b) {
        let delta = x.abs_diff(*y) >> shift;
        if delta > 48 {
            return false;
        }
        sum += delta;
    }
    usize::from(sum) <= 8 * a.len()
}

/// Whether the compression alone can explain how a part of two pictures of one
/// video differs. `None` if they cannot be compared.
pub(super) fn region_same(old: &TapFrame, now: &TapFrame, region: Region) -> Option<bool> {
    let (
        TapFrame::Current {
            picture: old,
            generation: from,
            ..
        },
        TapFrame::Current {
            picture: now,
            generation: to,
            ..
        },
    ) = (old, now)
    else {
        return None;
    };
    let of = |p: &Picture| {
        let depths = (p.bit_depth_luma, p.bit_depth_chroma);
        (p.width(), p.height(), p.crop, p.chroma_format_idc, depths)
    };
    let depths = [old.bit_depth_luma, old.bit_depth_chroma];
    if from != to || of(old) != of(now) || depths.iter().any(|d| !(8..=12).contains(d)) {
        return None;
    }
    let spans = spans(old, region)?;
    if Arc::ptr_eq(old, now) {
        return Some(true);
    }
    let is_same = spans.into_iter().all(|span| {
        let shift = depths[usize::from(span.plane > 0)] - 8;
        span.rows.clone().all(|row| {
            let a = &old.planes[span.plane].row(row)[span.columns.clone()];
            let b = &now.planes[span.plane].row(row)[span.columns.clone()];
            a == b || { a.chunks(8).zip(b.chunks(8)) }.all(|(a, b)| is_noise(a, b, shift))
        })
    });
    Some(is_same)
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
            let mut runs = left.chunks(8).zip(right.chunks(8));
            if !runs.all(|(a, b)| is_noise(a, b, shift)) {
                return false;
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
fn a_difference_is_counted_by_parts_and_scaled_to_eight_bits() {
    use crate::control::{PadDiff, PartDiff};
    // Two keys with their centers 40 pixels apart.
    let keys = [[0.25, 0.5], [0.75, 0.5]];
    let whole = [Region::rows(0., 1.)];
    for depth in [8, 10] {
        let of = |max: u16| max << (depth - 8);
        let plain = Picture::new(80, 120, 1, depth, depth);
        let count = |now: &Picture| difference(&plain, now, &whole, &keys).unwrap();
        assert_eq!(count(&plain), PadDiff::default());
        let mut now = plain.clone();
        now.planes[0].row_mut(60)[16..24].fill(of(5));
        now.planes[0].row_mut(61)[20] = of(19);
        let one = PadDiff {
            keys: 1,
            on_keys: PartDiff {
                max: 19,
                faint: 9,
                strong: 0,
            },
            ..PadDiff::default()
        };
        assert_eq!(count(&now), one);
        // One sample is enough, or a little in all of a run.
        for (columns, by) in [(16..17, 49), (16..24, 9)] {
            let mut now = plain.clone();
            now.planes[0].row_mut(60)[columns.clone()].fill(of(by));
            let found = count(&now);
            assert_eq!((found.keys, found.strong_keys), (1, 1));
            let strong = columns.len() as u32;
            let on_keys = PartDiff {
                max: by,
                faint: 0,
                strong,
            };
            assert_eq!(found.on_keys, on_keys);
            let frame = |picture: &Picture| TapFrame::Current {
                picture: std::sync::Arc::new(picture.clone()),
                generation: 1,
                came: Instant::now(),
            };
            assert!(!looks_same(&frame(&plain), &frame(&now)));
        }
        // Color has half the rows and columns.
        now.planes[1].row_mut(30)[30] = of(7);
        let mut two = one;
        (two.keys, two.on_keys.faint) = (2, 10);
        assert_eq!(count(&now), two);
        now.planes[0].row_mut(5)[3] = of(125);
        let all = PadDiff {
            above: PartDiff {
                max: 125,
                faint: 0,
                strong: 1,
            },
            ..two
        };
        assert_eq!(count(&now), all);
        // A second name for a key changes nothing.
        let twice = [keys[0], keys[1], keys[0]];
        assert_eq!(difference(&plain, &now, &whole, &twice), Some(all));
        let mut low = now.clone();
        low.planes[0].row_mut(110)[3] = of(3);
        low.planes[0].row_mut(75)[40] = of(2);
        let found = count(&low);
        assert_eq!((found.below.max, found.below.faint), (3, 1));
        assert_eq!((found.between.max, found.between.faint), (2, 1));
        // Only what was compared counts.
        let low = [Region::rows(0.4, 1.)];
        assert_eq!(difference(&plain, &now, &low, &keys), Some(two));
        // Without keys, everything is beside them.
        let none = difference(&plain, &now, &whole, &[]).unwrap();
        assert_eq!((none.keys, none.on_keys), (0, PartDiff::default()));
        assert_eq!((none.between.faint, none.between.strong), (10, 1));
        paint_over(&mut now, 0.4);
        assert_eq!(count(&now), two);
        let other = Picture::new(80, 122, 1, depth, depth);
        assert_eq!(difference(&plain, &other, &whole, &keys), None);
    }
    // One step of ten bits is less than one of eight, but not nothing.
    let plain = Picture::new(80, 120, 1, 10, 10);
    let mut now = plain.clone();
    now.planes[0].row_mut(60)[20] = 1;
    let least = difference(&plain, &now, &whole, &keys).unwrap();
    assert_eq!((least.on_keys.max, least.on_keys.faint), (1, 1));
}

/// Wherever the first key begins, what is left of a learned pad has all that it
/// is compared by, and nothing above that.
#[cfg(test)]
#[test]
fn a_learned_pad_does_not_differ_from_the_picture_it_came_from() {
    use crate::control::PadDiff;
    use std::sync::Arc;
    // As wide as the video of an iPhone, and as high as it or cropped.
    let wide = [
        (1296, 2816, (0, 0, 1296, 2816)),
        (1296, 2784, (6, 3, 1284, 2778)),
    ];
    let small = [(48, 96, (0, 0, 48, 96)), (48, 96, (2, 5, 42, 89))];
    let mut cases = vec![];
    for (size, step) in [(wide, 97), (small, 1)] {
        for (width, height, crop) in size {
            for format in 0..=3 {
                // A point of the screen is about three rows, and half a point can count.
                cases.extend(
                    (0..1852)
                        .step_by(step)
                        .map(|y| (width, height, crop, format, y)),
                );
            }
        }
    }
    let mut drawn: Option<(_, Arc<Picture>)> = None;
    for (width, height, crop, format, y) in cases {
        let from = f64::from(y) / 1852.;
        if !(0.1..0.95).contains(&from) {
            continue;
        }
        let kind = (width, height, crop, format);
        let depth = if format == 1 { 10 } else { 8 };
        let (_, picture) = drawn.take_if(|(old, _)| *old == kind).unwrap_or_else(|| {
            let mut picture = Picture::new(width, height, format, depth, depth);
            picture.crop = crop;
            for plane in &mut picture.planes {
                for row in 0..plane.height {
                    for (i, sample) in plane.row_mut(row).iter_mut().enumerate() {
                        *sample = (1 + (row * 31 + i * 7) % 250) as u16;
                    }
                }
            }
            (kind, Arc::new(picture))
        });
        let frame = TapFrame::Current {
            picture: picture.clone(),
            generation: 1,
            came: Instant::now(),
        };
        let mut learned = pads::Learned::new(frame, from, "one".into()).unwrap();
        learned.cut();
        let kept = learned.of("one").unwrap();
        let low = [Region::rows(from, 1.)];
        let keys = [[0.25, 0.7], [0.75, 0.7]];
        let found = difference(&kept, &picture, &low, &keys);
        assert_eq!(found, Some(PadDiff::default()), "{kind:?} {y}");
        for (i, span) in spans(&picture, low[0]).unwrap().into_iter().enumerate() {
            let plane = &kept.planes[span.plane];
            assert!(
                plane.row(span.rows.start)[span.columns]
                    .iter()
                    .all(|s| *s > 0)
            );
            for row in 0..span.rows.start {
                assert!(plane.row(row).iter().all(|s| *s == 0), "{kind:?} {y} {i}");
            }
        }
        drawn = Some((kind, picture));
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
        let began = Instant::now();
        let until = began + PICTURE_AFTER;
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
        self.skip(CalculatorSkip::Map(MapTrace {
            primed_ms: u32::try_from(began.elapsed().as_millis()).ok(),
            ..MapTrace::default()
        }));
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
            looked: TapFrame::Missing,
            number: self.number_area,
        })
    }

    fn has_new_number(&mut self, number: &mut Option<NewNumber>, before: &Baseline) -> bool {
        let Some(number) = number else { return false };
        let Some(frame) = self.device.as_ref().map(Device::tap_frame) else {
            return false;
        };
        let is_last = matches!(&frame, TapFrame::Current { came, .. } if self.is_live(*came));
        number.is_there(frame, is_last)
            && self.same_app(&before.app, before.listener)
            && self
                .device
                .as_mut()
                .and_then(Device::changes)
                .is_some_and(|live| live.same_channel(&before.stream))
    }

    /// Whether the screen is as it was before the finger. A new number of a
    /// Clear answers that early, everything else only once the screen is still.
    pub(super) async fn restored(
        &mut self,
        before: Baseline,
        mut answer: Answered,
        changed: Instant,
        trace: &mut PadTrace,
    ) -> bool {
        let began = Instant::now();
        let until = began + self.limits.change + DRAWN;
        // Whatever is still missing when the time is over.
        trace.end = Some(ClearEnd::App);
        let mut number = NewNumber::of(&before, changed);
        let compare = async {
            let delivered = answer.wait_for(Option::is_some).await.ok()?.clone()?;
            if delivered.ok()? != before.app {
                return None;
            }
            trace.app_ms = pads::ms_since(began);
            trace.end = Some(ClearEnd::Picture);
            if let Pixels::Verified(old) = before.pixels {
                let until = until.min(Instant::now() + DRAWN);
                loop {
                    self.same_app(&before.app, before.listener).then_some(())?;
                    if self.has_new_number(&mut number, &before) {
                        trace.end = Some(ClearEnd::Changed);
                        return Some(false);
                    }
                    if self.watched_still().is_none() {
                        trace.end = Some(ClearEnd::Moving);
                    } else if trace.still_ms.is_none() || trace.end == Some(ClearEnd::Moving) {
                        trace.still_ms = pads::ms_since(began);
                        trace.end = Some(ClearEnd::Picture);
                    }
                    if let Some((scene, live)) = self.watched_still()
                        && live.same_channel(&before.stream)
                        && scene.changed >= Some(changed)
                        && let Some(now) = self.stationary_mark()
                    {
                        trace.end = Some(ClearEnd::compared(now == old));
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
            trace.end = Some(ClearEnd::Moving);
            let mut is_new = false;
            self.until_drawn_or(Some(changed), until, |this| {
                is_new = this.has_new_number(&mut number, &before);
                is_new
            })
            .await
            .ok()?;
            if is_new {
                trace.end = Some(ClearEnd::Changed);
                return Some(false);
            }
            let (scene, now) = self.watched_still()?;
            if !now.same_channel(&before.stream) || Instant::now() >= until {
                return None;
            }
            trace.still_ms = pads::ms_since(began);
            trace.end = Some(ClearEnd::Picture);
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
            trace.end = Some(ClearEnd::compared(same));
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
