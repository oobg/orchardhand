//! What the server has for one iPhone. A second iPhone gets a second one, and nothing
//! here is shared by the whole process.

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::{
    broken,
    desk::{Desk, Reach},
    state::Store,
};
use crate::{
    cli::{saved::Address, way::Way},
    control::{Connect, Limits},
    hooks,
    notices::Feed,
};

pub(super) struct Gate {
    /// The connection, the queue, the state of control and what happened.
    pub desk: Desk,
    /// Tells waiting agents and hooks.
    pub feed: Feed,
    /// Where the runs of its batches are kept.
    pub runs: PathBuf,
    /// Apart from what stops an input. Ends with this.
    _telling: JoinSet<()>,
}

impl Gate {
    /// The owner's rules for the iPhone are in `store`. `iphone` is for the commands, and
    /// `None` for a pretend one, which they do not use. `stop` ends all waiting.
    pub fn open<C: Connect>(
        phone: impl FnOnce() -> C + Send + 'static,
        store: &Store,
        limits: Limits,
        iphone: Option<Address>,
        stop: CancellationToken,
    ) -> io::Result<Self> {
        let runs = runs(store.dir(), iphone.is_some());
        let reach = iphone.as_ref().map(Reach::of);
        let home = iphone.map(|address| (store.dir().to_owned(), address));
        let desk = Desk::open(phone, Arc::new(store.clone()), limits, home)?;
        let (feed, mut telling) = hooks::open_feed(
            store.dir(),
            desk.screen_memory(),
            desk.logins().clone(),
            stop,
        );
        let control = desk.clone();
        let link = move || control.control().map(|control| control.link());
        let way = move || async move {
            match reach {
                Some(reach) => reach.way().await,
                None => Way::default(),
            }
        };
        telling.spawn(broken::follow(link, way, feed.clone()));
        Ok(Self {
            desk,
            feed,
            runs,
            _telling: telling,
        })
    }
}

/// What a pretend iPhone did says nothing about the real one.
fn runs(folder: &Path, is_real: bool) -> PathBuf {
    match is_real {
        true => folder.to_owned(),
        false => folder.join("pretend"),
    }
}
