//! One quick, public screen for text delivery only. No input can select
//! an element from this cache. A hit never renews the capture time.

use super::*;

const MAX_AGE: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq)]
pub(super) struct View {
    pub source: u64,
    pub app_changes: u64,
    pub layout: u64,
    pub front: Front,
}

pub(super) struct Snapshot {
    view: View,
    reader: String,
    keep_out: Vec<String>,
    began: Instant,
    captured: Instant,
    video: Option<(Scene, Changes)>,
    tree: Tree,
}

impl Snapshot {
    fn eligible(how: &Read) -> bool {
        how.quick && !how.is_part && !how.is_result && how.gone.is_empty()
    }

    fn matches(&self, how: &Read) -> bool {
        Self::eligible(how) && self.reader == how.reader && self.keep_out == how.keep_out
    }
}

impl<C: Connect> Worker<C> {
    fn remember_view(
        &mut self,
        how: &Read,
        tree: &Tree,
        view: Option<View>,
        began: Instant,
    ) -> Option<Snapshot> {
        let view = view?;
        if !Snapshot::eligible(how)
            || tree.front.as_ref() != Some(&view.front)
            || tree
                .app
                .name
                .as_ref()
                .is_none_or(|name| name.trim().is_empty())
            || tree.public_sample(how).is_none()
            || tree.elements.iter().any(|e| {
                e.kind.is_field()
                    || e.kind == tree::Kind::Key
                    || !e.withheld.is_empty()
                    || e.value_status == tree::ValueStatus::Withheld
            })
            || self.monitored().as_ref() != Some(&view)
            || self.is_flickering()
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
        let mut tree = tree.clone();
        for element in &mut tree.elements {
            element.handle = None;
        }
        Some(Snapshot {
            view,
            reader: how.reader.clone(),
            keep_out: how.keep_out.clone(),
            began,
            captured: self.last_dump?,
            video,
            tree,
        })
    }

    fn view_is_current(&mut self) -> bool {
        if self.snapshot.is_none() || self.look_after.is_some() || self.is_flickering() {
            return false;
        }
        let now = self.monitored();
        let changes = self.device.as_mut().and_then(Device::changes);
        let cached = self.snapshot.as_ref().unwrap();
        if now.as_ref() != Some(&cached.view) || cached.captured.elapsed() > MAX_AGE {
            return false;
        }
        match (&cached.video, changes) {
            (None, None) => true,
            (Some((scene, old)), Some(rx)) => {
                let Some((from, through)) = self.device.as_ref().and_then(Device::video_span)
                else {
                    return false;
                };
                old.same_channel(&rx)
                    && rx.has_changed().is_ok()
                    && *rx.borrow() == *scene
                    && from <= cached.began
                    && through >= cached.began
                    && through.elapsed() <= PICTURE_AFTER
            }
            _ => false,
        }
    }

    pub(super) async fn read_view(&mut self, how: &Read) -> Result<(Tree, Option<Front>), Unread> {
        self.keep_out = how.keep_out.clone();
        self.may_show().map_err(Unread::Refused)?;
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.matches(how) && s.tree.told.is_set())
            && self.view_is_current()
        {
            // Neither a still frame nor a heartbeat rules out a missed
            // foreground event. Require the process list and lock state.
            let front = self
                .ask_now(None)
                .await
                .map_err(|e| Unread::Refused(Reason::Phone(e)))?;
            if front == Front::Locked {
                return Err(Unread::Locked);
            }
            self.may_read(&front, how.keep_out.is_empty())
                .map_err(Unread::Refused)?;
            if self.view_is_current()
                && let Some(cached) = &mut self.snapshot
                && front == cached.view.front
            {
                let tree = cached.tree.redeliver();
                cached.tree.told = tree.told.clone();
                return Ok((tree, Some(front)));
            }
        }
        self.snapshot = None;
        let began = Instant::now();
        let view = self.monitored();
        let (tree, front) = self.read_shown(how.clone(), None, None).await?;
        self.snapshot = self.remember_view(how, &tree, view, began);
        Ok((tree, front))
    }
}
