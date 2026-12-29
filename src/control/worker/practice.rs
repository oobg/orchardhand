//! Hints for one connection, never serialized. Taking a hint removes it.
//! Only a confirmed result puts it back. The answer is always chosen on a
//! fresh tree, with the normal input and stability checks.

use super::*;
use std::hash::{BuildHasher, RandomState};

const LIMIT: usize = 64;
const REPEATS: u8 = 2;

#[derive(Default)]
pub(super) struct Practice {
    key: RandomState,
    scope: Option<u64>,
    tried_button: bool,
    places: VecDeque<Place>,
    pending: Option<PendingTap>,
    launches: VecDeque<(u64, Samples)>,
    /// Only during the tap whose place matched.
    pub(super) calm: Option<Duration>,
}

struct PendingTap {
    place: Place,
    track: Arc<Track>,
    lifted: Instant,
    changes: Changes,
}

#[derive(Clone, Copy, Default)]
struct Samples {
    count: u8,
    slow: Duration,
}

impl Samples {
    fn add(&mut self, took: Duration) {
        self.count = self.count.saturating_add(1);
        self.slow = took.max(self.slow * 9 / 10);
    }

    fn learned(self) -> Option<Duration> {
        (self.count >= REPEATS).then_some(self.slow)
    }
}

pub(super) struct Place {
    app: u64,
    name: u64,
    layout: u64,
    index: usize,
    samples: Samples,
}

impl Place {
    pub(super) fn matches(&self, tree: &Tree) -> bool {
        tree.layout() == Some(self.layout)
    }

    pub(super) fn hint(&self) -> Option<usize> {
        self.samples.learned().map(|_| self.index)
    }

    pub(super) fn target(&mut self, tree: &Tree, picked: &tree::Element) -> bool {
        if picked.kind != tree::Kind::Button || picked.name.is_none() || !picked.withheld.is_empty()
        {
            return false;
        }
        let Some(index) = tree.elements.iter().position(|e| e.id == picked.id) else {
            return false;
        };
        if index != self.index {
            self.samples = Samples::default();
            self.index = index;
        }
        true
    }
}

impl Practice {
    pub(super) fn enabled(&self) -> bool {
        self.scope.is_some()
    }

    pub(super) fn reset_samples(&mut self) {
        self.tried_button = false;
        self.places.clear();
        self.pending = None;
        self.launches.clear();
        self.calm = None;
    }

    /// Don't ask for app versions for a one-off command. A preset can
    /// supply its own version check right after the first press.
    pub(super) fn another_button(&mut self) -> bool {
        std::mem::replace(&mut self.tried_button, true)
    }

    pub(super) fn begin(&mut self, scope: Option<u64>) {
        if self.scope != scope {
            *self = Self {
                scope,
                ..Self::default()
            };
        }
        self.calm = None;
        let Some(pending) = self.pending.take() else {
            return;
        };
        // A quick command can return before the stream notices the tap.
        // Don't delay it to learn. No evidence by the next input means no hit.
        if pending.track.state() != State::Seen || pending.changes.has_changed().is_err() {
            return;
        }
        let scene = *pending.changes.borrow();
        let Some(changed) = scene.changed.filter(|at| *at > pending.lifted) else {
            return;
        };
        let took = changed - pending.lifted;
        if took > BEFORE_CAPTURE {
            return;
        }
        let mut place = pending.place;
        place.samples.add(took);
        self.places.push_front(place);
        self.places.truncate(LIMIT);
    }

    fn app(&self, app: &str, apps: &KnownApps) -> Option<u64> {
        self.scope?;
        let known = apps.lock().ok()?;
        let version = known
            .iter()
            .find(|a| a.bundle_id == app)
            .and_then(|a| a.version.as_deref());
        Some(self.key.hash_one((app, version)))
    }

    pub(super) fn take(&mut self, tree: &Tree, name: u64, apps: &KnownApps) -> Option<Place> {
        let app = self.app(tree.app.bundle_id.as_deref()?, apps)?;
        let app = self.key.hash_one((app, tree.screen.direction().ok()?));
        let old = self
            .places
            .iter()
            .position(|p| (p.app, p.name) == (app, name));
        let old = old.and_then(|i| self.places.remove(i));
        let layout = tree.layout()?;
        Some(old.filter(|p| p.layout == layout).unwrap_or(Place {
            app,
            name,
            layout,
            index: usize::MAX,
            samples: Samples::default(),
        }))
    }

    pub(super) fn prepare(&mut self, place: &Place) {
        // Start looking earlier only after a real change and a still screen.
        // The full observation window and late-change retry remain in force.
        self.calm = place.samples.learned().map(|slow| {
            (slow / 2 + Duration::from_millis(60)).clamp(Duration::from_millis(150), DRAWN)
        });
    }

    pub(super) fn finish(
        &mut self,
        place: Place,
        track: Arc<Track>,
        lifted: Instant,
        changes: Changes,
    ) {
        self.pending = Some(PendingTap {
            place,
            track,
            lifted,
            changes,
        });
    }

    /// Check for arrival sooner after repeated quick launches. Even a bad
    /// estimate cannot shorten the time allowed for the app to appear.
    pub(super) fn opening(&mut self, app: &str, apps: &KnownApps) -> Option<LaunchTime> {
        let app = self.app(app, apps)?;
        let old = self.launches.iter().position(|(id, _)| *id == app);
        let samples = old
            .and_then(|i| self.launches.remove(i))
            .map(|(_, s)| s)
            .unwrap_or_default();
        Some(LaunchTime { app, samples })
    }

    pub(super) fn opened(&mut self, mut time: LaunchTime, took: Duration) {
        if took < Duration::from_secs(5) {
            time.samples.add(took);
            self.launches.push_front((time.app, time.samples));
            self.launches.truncate(LIMIT);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct LaunchTime {
    app: u64,
    samples: Samples,
}

impl LaunchTime {
    pub(super) fn poll(self) -> Duration {
        self.samples.learned().map_or(POLL, |slow| {
            (slow / 3 + Duration::from_millis(30)).clamp(Duration::from_millis(80), POLL)
        })
    }
}

#[cfg(test)]
mod tests;
