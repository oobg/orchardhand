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
        let began = Instant::now();
        let device = self.device.as_mut().unwrap();
        let limit = self.limits.call;
        if matches!(timeout(limit, device.confirm_front()).await, Ok(Ok(_))) {
            let _ = self.orientation_now().await;
            if let Some(device) = self.device.as_mut() {
                let _ = timeout(limit, device.confirm_front()).await;
            }
        }
        began
    }

    pub(super) async fn orientation_now(&mut self) -> Option<Orientation> {
        let (send, ready) = oneshot::channel();
        let asking = self.device.as_mut()?.ask_orientation(ready);
        let _ = send.send(());
        timeout(self.limits.call, asking).await.ok().flatten()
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
        let value = self.orientation_now().await;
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
