//! A video spike can be just a key lighting up. For a named tap that
//! explicitly waits, compare the app pixels on either side of the spike.
//! A sample is never a Shot, never authorizes input and never leaves this job.

use super::*;
use std::{
    hash::{BuildHasher, RandomState},
    sync::LazyLock,
};

pub(super) struct Baseline {
    pixels: u64,
    stream: Changes,
    app: Front,
    listener: Option<(u64, u64)>,
}

impl Baseline {
    pub(super) fn still_current(&self, watch: &Watched) -> bool {
        watch.is_clear
            && matches!(self.stream.has_changed(), Ok(false))
            && watch
                .changes
                .as_ref()
                .is_some_and(|now| self.stream.same_channel(now))
    }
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

    async fn app_pixels(&mut self, app: &Front, listener: Option<(u64, u64)>) -> Option<u64> {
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

    pub(super) async fn baseline(
        &mut self,
        after: After,
        app: &Front,
        point: Point,
    ) -> Option<Baseline> {
        if after != After::Change
            || !self.trust_events
            || self.tracks.batch.is_some()
            || point.y() < crate::control::TOP_EDGE
        {
            return None;
        }
        let (scene, stream) = self.watched_still()?;
        if !self.is_clear(scene) {
            return None;
        }
        let listener = self.monitored().map(|v| (v.source, v.app_changes));
        let pixels = self.app_pixels(app, listener).await?;
        Some(Baseline {
            pixels,
            stream,
            app: app.clone(),
            listener,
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
            // The motion already qualified relative to finger down. Measuring
            // from lift again would discard a fast response to the same tap.
            self.until_drawn_since(Some(changed), until).await.ok()?;
            let (_, now) = self.watched_still()?;
            if !now.same_channel(&before.stream) || Instant::now() >= until {
                return None;
            }
            self.app_pixels(&before.app, before.listener).await
        };
        tokio::time::timeout_at(until, compare).await.ok().flatten() == Some(before.pixels)
    }
}
