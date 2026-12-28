//! The listener generation, rather than elapsed time, limits a public
//! screen and the separate candidate for a repeated button.

use super::*;

pub(super) struct Button {
    pub screen: Snapshot,
    pub id: String,
}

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
    video: Option<(Scene, Changes)>,
    tree: Tree,
}

pub(super) fn eligible(how: &Read) -> bool {
    how.quick && !how.is_part && !how.is_result && how.gone.is_empty()
}

/// Tree::new has already removed private text. Only retain its markers
/// when the corresponding text is indeed absent.
fn public_copy(tree: &Tree) -> Option<Tree> {
    if tree.repeats_withheld {
        return None;
    }
    for e in &tree.elements {
        if e.kind.is_field()
            || e.kind == tree::Kind::Key
            || e.value_status == tree::ValueStatus::Withheld && e.value.is_some()
            || e.withheld.iter().any(|what| match *what {
                "name" => e.name.is_some(),
                "identifier" => e.identifier.is_some(),
                _ => true,
            })
        {
            return None;
        }
    }
    let mut copy = tree.clone();
    for e in &mut copy.elements {
        e.handle = None;
        // A slider can carry a number parsed from its withheld value.
        e.percent = None;
    }
    Some(copy)
}

impl Snapshot {
    fn matches(&self, how: &Read) -> bool {
        eligible(how) && self.reader == how.reader && self.keep_out == how.keep_out
    }
}

impl<C: Connect> Worker<C> {
    /// The first text read starts the listener itself. Its first heartbeat
    /// must predate the data, and nothing may have changed since. This only
    /// nominates a candidate. Delivery requires the reconciled live view.
    fn initial_home(&self) -> Option<View> {
        let revision = self.device.as_ref()?.front_revision()?;
        let (on, layout) = revision.first_beat?;
        if on > self.earliest_dump?
            || revision.changes != layout
            || revision.app_changes != 0
            || revision.unclear
            || revision.provisional
            || revision
                .last
                .as_deref()
                .is_some_and(|front| *front != Front::Home)
        {
            return None;
        }
        Some(View {
            source: revision.source,
            app_changes: 0,
            layout,
            front: Front::Home,
        })
    }

    pub(super) fn remember_view(
        &mut self,
        how: &Read,
        tree: &Tree,
        view: Option<View>,
        began: Instant,
    ) -> Option<Snapshot> {
        let view = match view {
            Some(view) if self.monitored_screen().as_ref() == Some(&view) => view,
            None if tree.front == Some(Front::Home) => self.initial_home()?,
            _ => return None,
        };
        if !eligible(how)
            || tree.front.as_ref() != Some(&view.front)
            || !tree.is_known_screen()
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
        Some(Snapshot {
            view,
            reader: how.reader.clone(),
            keep_out: how.keep_out.clone(),
            began,
            video,
            tree: public_copy(tree)?,
        })
    }

    fn view_is_current(&mut self, cached: &Snapshot) -> bool {
        if self.look_after.is_some() || self.is_flickering() {
            return false;
        }
        let now = self.monitored_screen();
        let changes = self.device.as_mut().and_then(Device::changes);
        if now.as_ref() != Some(&cached.view) {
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

    pub(super) fn can_repeat(&mut self, button: &Button) -> bool {
        // The live channel, when present, supplies an additional veto.
        // No new frame or extra wait is required after our own finger lifts.
        self.view_is_current(&button.screen)
    }

    pub(super) fn repeat_point(
        &mut self,
        button: &Button,
        how: &Read,
        pick: &mut Pick,
    ) -> Option<Point> {
        if !button.screen.matches(how) || !self.can_repeat(button) {
            return None;
        }
        // Re-run the caller's selector and all geometry checks. A different
        // choice, even in the same view, needs its own fresh reading.
        let tree = &button.screen.tree;
        let picked = choose(pick, tree, None).ok()?;
        if picked.id != button.id {
            return None;
        }
        tree.point_of(&picked).ok()
    }

    pub(super) async fn read_view(&mut self, how: &Read) -> Result<(Tree, Option<Front>), Unread> {
        let previous = self.snapshot.take();
        self.keep_out = how.keep_out.clone();
        self.may_show().map_err(Unread::Refused)?;
        if let Some(mut cached) = previous
            && cached.matches(how)
            && cached.tree.told.is_set()
        {
            // A first Home dump can finish just before the listener adopts
            // the closing process list. Wait at most one beat for publication.
            if self.awaits_first_news()
                && self.initial_home().as_ref() == Some(&cached.view)
                && let Some(mut fronts) = self.device.as_mut().and_then(Device::fronts)
            {
                let _ = timeout(PICTURE_AFTER, fronts.wait_for(Option::is_some)).await;
            }
            if self.view_is_current(&cached) {
                let tree = cached.tree.redeliver();
                cached.tree.told = tree.told.clone();
                let front = cached.view.front.clone();
                self.snapshot = Some(cached);
                return Ok((tree, Some(front)));
            }
        }
        let began = Instant::now();
        let view = self.monitored_screen();
        let (tree, front) = self.read_shown(how.clone(), None, None).await?;
        self.snapshot = self.remember_view(how, &tree, view, began);
        Ok((tree, front))
    }
}

#[test]
fn a_withheld_pin_cannot_be_cached_under_another_label() {
    for label in [Some("PIN"), None] {
        let raw = RawTree {
            app_name: Some("Example".into()),
            has_ended: true,
            elements: vec![
                tree::RawElement {
                    name: label.map(str::to_owned),
                    value: Some("4702".into()),
                    ..Default::default()
                },
                tree::RawElement {
                    traits: Some(1),
                    name: Some("Done".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let app = Front::App("org.example.app".into());
        let clean = Tree::new(raw.clone(), true, Some(&app));
        assert_eq!(clean.elements[0].value_status, tree::ValueStatus::Withheld);
        assert!(public_copy(&clean).is_some());
        for field in ["app", "bundle", "name", "identifier", "value"] {
            let mut raw = raw.clone();
            let mut front = app.clone();
            match field {
                "app" => raw.app_name = Some("Example 4-7-0-2".into()),
                "bundle" => front = Front::App("org.example.pin4702".into()),
                "name" => raw.elements[1].name = Some("Code 4702".into()),
                "identifier" => raw.elements[1].identifier = Some("label-4702".into()),
                _ => raw.elements[1].value = Some("Result 4702".into()),
            }
            let tree = Tree::new(raw, true, Some(&front));
            if let Some(copy) = public_copy(&tree) {
                let json = serde_json::to_string(&(&copy.app, &copy.elements)).unwrap();
                assert!(
                    !json.contains("4702") && !json.contains("4-7-0-2"),
                    "{field}"
                );
                assert!(!matches!(copy.front, Some(Front::App(id)) if id.contains("4702")));
            }
        }
    }
}

#[test]
fn a_marker_cannot_hide_private_text_or_a_device_handle_in_the_cache() {
    let raw = RawTree {
        elements: vec![
            tree::RawElement {
                name: Some("sample-4702".into()),
                identifier: Some("sample-4702".into()),
                value: Some("sample-4702".into()),
                handle: Some(vec![1, 2, 3]),
                ..Default::default()
            },
            tree::RawElement {
                traits: Some(1 << 12),
                value: Some("34%".into()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let tree = Tree::new(raw, true, Some(&Front::Home));
    assert_eq!(tree.elements[0].withheld, ["name", "identifier"]);
    assert_eq!(tree.elements[1].percent, Some(34.0));
    let copy = public_copy(&tree).unwrap();
    assert!(
        copy.elements
            .iter()
            .all(|e| e.handle.is_none() && e.percent.is_none())
    );
    for field in ["name", "identifier", "value"] {
        let mut unsafe_tree = tree.clone();
        let e = &mut unsafe_tree.elements[0];
        let text = match field {
            "name" => &mut e.name,
            "identifier" => &mut e.identifier,
            _ => &mut e.value,
        };
        *text = Some("unexpected".into());
        assert!(public_copy(&unsafe_tree).is_none(), "{field}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_first_home_read_can_outpace_the_monitors_initial_list() {
    use crate::control::iphone::synthetic::Phone;

    let mut phone = Phone::new(None);
    let mut device = phone.connect(&|_| {}).await.unwrap();
    let mut worker = Worker::new(
        phone.clone(),
        Limits::default(),
        watch::Sender::new(Link::Connecting),
        watch::channel(false).1,
        Arc::new(Mutex::new(true)),
        Arc::new(Hub::new()),
    );
    let began = Instant::now();
    assert_eq!(device.ask_front().await, Ok(Front::Home));
    sleep(Duration::from_millis(1)).await;
    // The synthetic iPhone has the real monitor and process services but
    // no AX tree service. Supply just the dump here.
    assert!(matches!(
        device.read_tree(true).await,
        Err(Unread::ServiceMissing)
    ));
    sleep(Duration::from_millis(500)).await;
    let revision = device.front_revision().unwrap();
    let (on, _) = revision.first_beat.unwrap();
    assert!(revision.last.is_none() && revision.screen.is_none());
    let ended = Instant::now();
    assert_eq!(device.ask_front().await, Ok(Front::Home));
    worker.device = Some(device);
    let how = Read {
        quick: true,
        ..Read::default()
    };
    let raw = RawTree {
        app_name: Some(" ".into()),
        has_ended: true,
        elements: vec![tree::RawElement {
            traits: Some(1),
            ..Default::default()
        }],
        ..Default::default()
    };
    let tree = Tree::new(raw, true, Some(&Front::Home));
    tree.told.set();
    worker.earliest_dump = Some(on - Duration::from_millis(1));
    assert!(worker.remember_view(&how, &tree, None, began).is_none());
    worker.earliest_dump = Some(ended);
    let candidate = worker.remember_view(&how, &tree, None, began).unwrap();
    assert!(!worker.view_is_current(&candidate));
    worker.snapshot = Some(candidate);
    // The closing list becomes the baseline on the next beat.
    sleep(Duration::from_millis(500)).await;
    let (next, front) = worker.read_view(&how).await.unwrap();
    assert_eq!(front, Some(Front::Home));
    assert_ne!(tree.screen_id, next.screen_id);
    assert_eq!(tree.captured_at, next.captured_at);
    assert_eq!(phone.counts().lists, 2);
    worker.device.as_mut().unwrap().release().await;
}
