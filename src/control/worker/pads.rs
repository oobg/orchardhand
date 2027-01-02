//! How much the keys differ where a launch, a result or a Clear compares
//! them, to tell a faint redraw from other keys. Nothing is decided by this.
//! Only a command with `--timing` keeps pictures for it, in memory, and they are
//! counted once it has its answer. Only numbers go out.

use super::*;
use crate::control::{ClearEnd, PadKind, PadTrace, TapFrame};
use rusty_h265::Picture;

/// The centers of the keys, as parts of the width and height of the screen.
pub(super) type Centers = Vec<[f64; 2]>;

/// What one comparison saw.
pub(super) struct PadLook {
    pub(super) kind: PadKind,
    pub(super) reference: Option<Arc<Picture>>,
    pub(super) first: Option<Arc<Picture>>,
    pub(super) last: Option<Arc<Picture>>,
    pub(super) regions: Vec<seen::Region>,
    pub(super) keys: Centers,
    pub(super) trace: PadTrace,
}

/// The keys as they were when a pad was learned. Everything above them is
/// painted over, and it ends with this process.
pub(super) struct Learned {
    picture: Arc<Picture>,
    from: f64,
    check: String,
    is_cut: bool,
}

impl Learned {
    pub(super) fn new(picture: TapFrame, from: f64, check: String) -> Option<Self> {
        Some(Self {
            picture: picture_of(&picture)?,
            from,
            check,
            is_cut: false,
        })
    }

    pub(super) fn of(&self, check: &str) -> Option<Arc<Picture>> {
        (self.check == check).then(|| self.picture.clone())
    }

    /// After the answer went out, because this copies a whole picture.
    pub(super) fn cut(&mut self) {
        if std::mem::replace(&mut self.is_cut, true) {
            return;
        }
        let mut picture = (*self.picture).clone();
        seen::paint_over(&mut picture, self.from);
        self.picture = Arc::new(picture);
    }
}

pub(super) fn picture_of(frame: &TapFrame) -> Option<Arc<Picture>> {
    match frame {
        TapFrame::Current { picture, .. } => Some(picture.clone()),
        TapFrame::Missing | TapFrame::Unsupported => None,
    }
}

pub(super) fn centers(tree: &Tree) -> Centers {
    let (Some(width), Some(height)) = (tree.screen.width, tree.screen.height) else {
        return vec![];
    };
    let keys = tree.elements.iter().filter(|e| {
        crate::elements::calculator_key(tree, e) || crate::elements::calculator_clear(tree, e)
    });
    keys.filter_map(|key| {
        let frame = key.frame?;
        let (x, y) = (frame.x + frame.width / 2., frame.y + frame.height / 2.);
        Some([x / width, y / height])
    })
    .collect()
}

/// The part of Calculator that shows the number. It ends well above the first
/// keys, because the light of a pressed one can reach beyond it.
pub(super) fn number_area(tree: &Tree) -> Option<seen::Region> {
    let height = tree.screen.height?;
    let keys = tree.elements.iter().filter(|e| {
        crate::elements::calculator_key(tree, e) || crate::elements::calculator_clear(tree, e)
    });
    let first = keys
        .filter_map(|key| key.frame)
        .min_by(|a, b| a.y.total_cmp(&b.y))?;
    let end = (first.y - first.height / 2.) / height;
    (end > crate::control::TOP_EDGE && end < 1.)
        .then(|| seen::Region::rows(crate::control::TOP_EDGE, end))
}

pub(super) fn ms_since(at: Instant) -> Option<u32> {
    u32::try_from(at.elapsed().as_millis()).ok()
}

impl PadLook {
    fn measure(self) -> PadTrace {
        let against = |now: &Option<Arc<Picture>>| {
            let (old, now) = (self.reference.as_ref()?, now.as_ref()?);
            seen::difference(old, now, &self.regions, &self.keys)
        };
        let mut trace = self.trace;
        trace.first = against(&self.first);
        trace.last = against(&self.last);
        // Without the learned picture, the two looks still tell whether the
        // keys went on changing.
        trace.fades = (trace.first.zip(trace.last)).map(|(first, last)| last.faded_from(first));
        trace.between = self
            .first
            .as_ref()
            .zip(self.last.as_ref())
            .and_then(|(a, b)| seen::difference(a, b, &self.regions, &self.keys));
        trace
    }
}

impl<C: Connect> Worker<C> {
    pub(super) fn current_picture(&self) -> Option<Arc<Picture>> {
        picture_of(&self.device.as_ref()?.tap_frame())
    }

    pub(super) fn is_timed(&self) -> bool {
        self.device.as_ref().is_some_and(Device::is_timed)
    }

    pub(super) fn note_keys(&mut self, tree: &Tree) {
        if self.is_timed() {
            self.pad_keys = centers(tree);
        }
    }

    pub(super) fn looked(&mut self, look: PadLook) {
        if !self.is_timed() {
            return;
        }
        self.pad_looks.retain(|old| old.kind != look.kind);
        self.pad_looks.push(look);
    }

    /// Before the answer of a command goes out. Nothing is counted yet.
    pub(super) fn tell_looks(&mut self) {
        for look in std::mem::take(&mut self.pad_looks) {
            let (kind, measure) = (look.kind, Box::new(move || look.measure()));
            self.skip(CalculatorSkip::PadLook(kind, measure));
        }
    }

    /// For a tap in Calculator that waits for what it did.
    pub(super) fn clear_look(&self, before: Option<&seen::Baseline>) -> Option<PadLook> {
        (!self.pad_keys.is_empty()).then(|| PadLook {
            kind: PadKind::Clear,
            reference: before.and_then(seen::Baseline::looked),
            first: self.current_picture(),
            last: None,
            regions: vec![seen::Region::rows(crate::control::TOP_EDGE, 1.)],
            keys: self.pad_keys.clone(),
            trace: PadTrace::default(),
        })
    }

    pub(super) fn end_clear_look(&mut self, look: Option<PadLook>, began: Instant) {
        let Some(mut look) = look else { return };
        look.last = self.current_picture();
        look.trace.waited_ms = ms_since(began);
        if look.trace.end.is_none() {
            look.trace.end = match self.track.as_ref().map(|t| t.state()) {
                Some(State::Seen) => Some(ClearEnd::Seen),
                Some(State::NoChange) => Some(ClearEnd::Quiet),
                _ => None,
            };
        }
        self.looked(look);
    }
}
