//! A video spike can be just a key lighting up. For a named tap that
//! explicitly waits, compare the app pixels on either side of the spike.
//! A sample is never a Shot, never authorizes input and never leaves this job.

use super::*;
use crate::control::TapFrame;
use rusty_h265::Picture;
use std::{
    hash::{BuildHasher, RandomState},
    sync::LazyLock,
};

pub(super) struct Baseline {
    pixels: Pixels,
    stream: Changes,
    app: Front,
    listener: Option<(u64, u64)>,
}

enum Pixels {
    Png(u64),
    Video(TapFrame),
}

impl Baseline {
    pub(super) fn at_down(mut self, watch: &Watched, device: &impl Device) -> Option<Self> {
        let now = watch.changes.as_ref()?;
        if !watch.is_clear || !self.stream.same_channel(now) || self.stream.has_changed().ok()? {
            return None;
        }
        // Orientation and any mandatory second scan can take seconds. Pick up
        // the latest picture here without adding any work on the phone.
        if let Pixels::Video(frame) = &mut self.pixels {
            let scene = *now.borrow();
            *frame = current(device, scene)?;
        }
        Some(self)
    }
}

fn current(device: &impl Device, scene: Scene) -> Option<TapFrame> {
    let frame = device.tap_frame();
    let TapFrame::Current { came, .. } = frame else {
        return None;
    };
    let age = Instant::now().checked_duration_since(came)?;
    (age < Duration::from_millis(150) && Some(came) >= scene.last_moved()).then_some(frame)
}

// HEVC is lossy. Compare small local runs in every plane so a changed
// digit cannot disappear in an average over a mostly stationary screen.
fn similar(a: &Picture, b: &Picture, way: Orientation) -> bool {
    if a.crop != b.crop
        || a.chroma_format_idc != b.chroma_format_idc
        || a.bit_depth_luma != b.bit_depth_luma
        || a.bit_depth_chroma != b.bit_depth_chroma
        || a.width() == 0
        || a.height() == 0
    {
        return false;
    }
    let whole = way.is_landscape() && a.width() < a.height();
    for (i, (left, right)) in a.planes.iter().zip(&b.planes).enumerate() {
        if left.width != right.width || left.height != right.height {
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
        let top = if whole {
            0
        } else {
            (left.height as f64 * crate::control::TOP_EDGE).ceil() as usize
        };
        for y in top..left.height {
            let (left, right) = (left.row(y), right.row(y));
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
        self.same_app(app, listener).then_some(())?;
        let pixels = match self.device.as_ref()?.tap_frame() {
            TapFrame::Unsupported => Pixels::Png(self.captured_pixels(app, listener).await?),
            _ => Pixels::Video(TapFrame::Missing),
        };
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
                Pixels::Video(_) => return None,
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
