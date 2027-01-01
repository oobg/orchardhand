//! Bind the coordinates of a request to the interface that supplied them.
//! Recheck after preparation for each down. A Calculator preset checks
//! once for the row, then compares the direction on every new reading.

use super::*;

#[derive(Clone, Copy)]
pub(super) struct Picture {
    pub id: ShotId,
    pub asked: Instant,
    pub way: Option<Orientation>,
    pub aspect: Option<f64>,
    pub watch: Option<crate::control::PictureWatch>,
}

pub(super) struct CanvasProof {
    baseline: Arc<[u8]>,
    pub required: bool,
    restarted: bool,
    // An interrupted sample can veto a restart, never authorize it.
    pending: Option<Vec<u8>>,
}

impl CanvasProof {
    pub fn new(decision: &crate::control::PictureDecision) -> Self {
        Self {
            baseline: decision
                .canvas
                .as_ref()
                .unwrap_or(&decision.original)
                .clone(),
            required: decision.canvas.is_some(),
            restarted: false,
            pending: None,
        }
    }

    pub fn restart(&mut self, original: Arc<[u8]>) {
        self.baseline = original;
        self.required = true;
        self.restarted = true;
    }
}

impl Touch {
    pub(super) fn on_phone(self, way: Orientation) -> Self {
        match self {
            Self::Down(point) => Self::Down(way.digitizer(point)),
            Self::Move(point) => Self::Move(way.digitizer(point)),
            Self::Up(point) => Self::Up(way.digitizer(point)),
            Self::Several(mut fingers) => {
                fingers.at = fingers.at.map(|p| way.digitizer(p));
                Self::Several(fingers)
            }
        }
    }
}

impl<C: Connect> Worker<C> {
    // Only a completed NoData reply can stand in for a missing AX root.
    // A cancelled read, lost tunnel or unconfirmed stop never qualifies.
    pub(super) async fn point_tree(&mut self, canvas: bool) -> Result<Option<RawTree>, Reason> {
        let reading = self.start_reading(true)?;
        let tree = if canvas {
            let result = tokio::select! {
                biased;
                () = over(self.turn.clone(), self.closing.clone()) => return Err(self.why(Reason::Interrupted)),
                reply = timeout(self.limits.read, reading) => reply,
            };
            self.last_call = Instant::now();
            match result {
                Ok(Err(Unread::NoData(_)))
                    if self.device.as_ref().is_some_and(|d| !d.is_reading_stuck()) =>
                {
                    return Ok(None);
                }
                Ok(Err(Unread::Disconnected(why))) => return Err(Reason::Phone(Fault::Lost(why))),
                Ok(Err(why)) => return Err(unread_to_tap(why)),
                reply => self.input_tree(reply.ok())?,
            }
        } else {
            self.wait_for_tree(reading).await?
        };
        let tree = tree.ok_or_else(|| {
            Reason::NoScreen(Fault::Failed("could not check what covers the app".into()))
        })?;
        self.check_point_root(&tree)?;
        Ok(Some(tree))
    }

    // A missing root or size requires a separate three-picture proof. Never
    // substitute pixels for a conflicting direction, bounds or system root.
    pub(super) fn check_canvas(
        &mut self,
        expect: &Expect,
        tree: Option<&RawTree>,
        infer: bool,
    ) -> Result<bool, Reason> {
        let refused = if infer {
            Reason::OrientationUnknown
        } else {
            Reason::Moved
        };
        let Some(picture) = self.named else {
            return Err(refused);
        };
        let watched = self
            .device
            .as_ref()
            .and_then(Device::front_revision)
            .is_some_and(|rev| {
                rev.screen.is_some()
                    && !rev.provisional
                    && !rev.unclear
                    && rev.last.as_deref() == Some(&expected_front(expect))
                    && Some(rev.picture_watch()) == picture.watch
            });
        if !matches!(expect, Expect::App(_))
            || tree.is_some_and(|t| {
                !t.elements.is_empty() || t.has_gaps || !t.has_ended || !t.is_of_an_app()
            })
        {
            return Err(refused);
        }
        let way = picture.way.unwrap_or(Orientation::Portrait);
        if tree
            .and_then(|t| t.orientation)
            .is_some_and(|current| current != way)
        {
            return Err(Reason::Landscape);
        }
        let check_watch = |worker: &mut Self| {
            if !watched {
                worker.check_picture_watch()?;
                return Err(refused.clone());
            }
            Ok(())
        };
        let Some((width, height)) = tree.and_then(|t| t.size) else {
            if way != Orientation::Portrait || !picture.aspect.is_some_and(|a| a > 1.) {
                return Err(refused);
            }
            check_watch(self)?;
            return Ok(true);
        };
        if width <= 0.
            || height <= 0.
            || !width.is_finite()
            || !height.is_finite()
            || !picture
                .aspect
                .is_some_and(|aspect| (aspect * width - height).abs() <= 1.)
        {
            return Err(refused);
        }
        if infer && height <= width {
            return Err(Reason::Landscape);
        }
        way.check_size((width, height))?;
        check_watch(self)?;
        Ok(false)
    }

    // Private evidence only. Do not publish a new picture or extend the
    // original decision interval while preparing a contact.
    async fn canvas_sample(&mut self, expect: &Expect) -> Result<Vec<u8>, Reason> {
        self.ask_for(expect).await?;
        self.check_picture_watch()?;
        self.may_show()?;
        let png = ask!(self, self.limits.capture, capture()).map_err(Reason::Phone)?;
        if !is_whole_png(&png) {
            return Err(Reason::Moved);
        }
        Self::display_picture(png, self.named.and_then(|p| p.way)).await
    }

    // Only the first direct contact may use this proof. Never synthesize
    // a direction for a drag, keys, a named control or later batch steps.
    pub(super) async fn confirm_canvas(
        &mut self,
        expect: &Expect,
        point: Point,
        proof: &mut CanvasProof,
        infer: bool,
        no_bounds: bool,
    ) -> Result<(), Reason> {
        self.stage = StopStage::Canvas1;
        let tree = self.point_tree(true).await?;
        let require_three = self.check_canvas(expect, tree.as_ref(), infer)? || no_bounds;
        // A silent edit or half turn can preserve the bounds. Recheck the
        // last verified picture even when the orientation is known.
        let current = self.canvas_sample(expect).await?;
        if require_three || proof.restarted || current != proof.baseline.as_ref() {
            let pending = proof.pending.replace(current);
            self.check_picture_watch()?;
            self.stage = StopStage::Canvas2;
            let next = self.canvas_sample(expect).await?;
            let current = proof.pending.take().unwrap();
            let baseline = proof.baseline.clone();
            tokio::task::spawn_blocking(move || {
                use crate::control::picture::fixed_canvas;
                fixed_canvas(&baseline, &current, &next, point)?;
                if let Some(earlier) = pending {
                    fixed_canvas(&earlier, &current, &next, point)?;
                }
                Ok(())
            })
            .await
            .map_err(|_| Reason::Moved)??;
        }
        self.check_picture_watch()?;
        if !infer {
            // The normal direction check still runs before contact.
            return Ok(());
        }
        match self.orientation_now().await {
            Some(Orientation::UpsideDown) => return Err(Reason::OrientationUnknown),
            Some(Orientation::LandscapeLeft | Orientation::LandscapeRight) => {
                return Err(Reason::Landscape);
            }
            _ => {}
        }
        self.check_picture_watch()?;
        self.prepared_direction = Some(Orientation::Portrait);
        Ok(())
    }

    /// No confirmed push source for the interface direction. While a stream
    /// is already open, sample when the picture settles. A job, handoff or
    /// shutdown cancels this idle work. Never use it to authorize an input.
    pub(super) async fn observe_turn(&mut self, last: Option<Instant>) -> Instant {
        let Some(film) = self.film.as_ref().filter(|film| !film.is_paused()) else {
            return std::future::pending().await;
        };
        if !self.shows && self.armed_at.is_none() {
            return std::future::pending().await;
        }
        let Some(mut changes) = self.device.as_mut().and_then(Device::changes) else {
            return std::future::pending().await;
        };
        // A picture already checked the direction. Give foreground work a
        // quiet second after a command before asking about new motion.
        let since = last.max(
            self.reader
                .state
                .image
                .as_ref()
                .map(|image| image.picture.asked),
        );
        let first_view = film.is_wanted() && last.is_none();
        if let Some(at) = last.max(self.armed_at) {
            sleep_until(at + Duration::from_secs(1)).await;
        }
        let settled = |scene: &Scene| scene.is_still && (first_view || scene.last_moved() > since);
        if changes.wait_for(settled).await.is_err() {
            return std::future::pending().await;
        }
        let mut began = Instant::now();
        let scene = *changes.borrow_and_update();
        let device = self.device.as_mut().unwrap();
        let limit = self.limits.call;
        if matches!(timeout(limit, device.confirm_front()).await, Ok(Ok(_))) {
            // A later still report for this same movement, already
            // present before asking direction, needs no second idle scan.
            // Any new movement or update during the question stays due.
            let latest = *changes.borrow();
            let asked = Instant::now();
            let direction = self.orientation_now().await;
            if direction.is_some()
                && scene.is_still
                && latest.is_still
                && scene.changed == latest.changed
                && changes.has_changed().is_ok()
                && latest.settled > scene.settled
                && latest.settled <= Some(asked)
            {
                began = began.max(latest.settled.unwrap());
            }
            if let Some(way) = direction
                && self
                    .reader
                    .state
                    .image
                    .as_ref()
                    .is_some_and(|image| image.picture.way.unwrap_or(Orientation::Portrait) != way)
            {
                self.reader.state.image = None;
            }
            if let Some(device) = self.device.as_mut() {
                let _ = timeout(limit, device.confirm_front()).await;
            }
        }
        began
    }

    fn ask_direction(&mut self) -> Option<crate::control::Turning> {
        let (send, ready) = oneshot::channel();
        let asking = self.device.as_mut()?.ask_orientation(ready);
        let _ = send.send(());
        Some(asking)
    }

    pub(super) async fn orientation_now(&mut self) -> Option<Orientation> {
        timeout(self.limits.call, self.ask_direction()?)
            .await
            .ok()
            .flatten()
    }

    /// A batch keeps its first direction even after the picture is used.
    pub(super) fn pin_direction(
        &mut self,
        value: Option<Orientation>,
    ) -> Result<Orientation, Reason> {
        let way = Orientation::for_input(value)?;
        if let Some(named) = self.named
            && Orientation::for_input(named.way)? != way
        {
            return Err(Reason::Landscape);
        }
        if *self.direction.get_or_insert(way) != way {
            return Err(Reason::Landscape);
        }
        Ok(way)
    }

    /// For point commands without a picture, take a baseline before arming.
    pub(super) async fn point_direction(
        &mut self,
        before: Option<&Screen>,
    ) -> Result<Orientation, Reason> {
        let value = match (self.direction, self.named) {
            (Some(way), _) => Some(way),
            (_, Some(named)) => named.way,
            _ => self.orientation_now().await,
        };
        let way = self.pin_direction(value)?;
        if let Some(screen) = before {
            way.check_size(screen.size)?;
        }
        Ok(way)
    }

    /// A fresh reading after a failed check is for observation alone.
    /// Never reselect a target or retry this step, even if it turns back.
    pub(super) async fn recheck_direction(
        &mut self,
        expect: &Expect,
    ) -> Result<Orientation, Reason> {
        let value = match self.ask_direction() {
            Some(reply) => self
                .watch_clear(timeout(self.limits.call, reply))
                .await?
                .ok()
                .flatten(),
            None => None,
        };
        self.go_on()?;
        match self.pin_direction(value) {
            Ok(way) => Ok(way),
            Err(reason) => {
                self.reader.state.image = None;
                self.reader.state.ax = None;
                self.button = None;
                if !self.touched && self.reached.is_none() {
                    let how = Read {
                        keep_out: self.keep_out.clone(),
                        ..Read::default()
                    };
                    let _ = Box::pin(self.read_to_tap(&how, &mut Some(expect.clone()))).await;
                }
                Err(reason)
            }
        }
    }
}
