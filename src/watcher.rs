// SPDX-License-Identifier: GPL-3.0-only

//! Watches the folders tabs show, so they refresh when something changes on disk.
//!
//! Works like COSMIC Files: one debounced `notify` watcher is created by a subscription
//! and handed to the app, which then watches each tab's folder non-recursively.

use std::any::TypeId;
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cosmic::iced::futures::SinkExt;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::{Subscription, stream};
use notify_debouncer_full::notify::{self, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{
    DebounceEventResult, DebouncedEvent, Debouncer, RecommendedCache, new_debouncer,
};

use crate::app::Message;

pub type FileWatcher = Debouncer<RecommendedWatcher, RecommendedCache>;

/// Carries the watcher from the subscription to the app. Messages must be `Clone`,
/// a clone carries nothing.
pub struct WatcherWrapper {
    pub watcher_opt: Option<FileWatcher>,
}

impl Clone for WatcherWrapper {
    fn clone(&self) -> Self {
        Self { watcher_opt: None }
    }
}

impl fmt::Debug for WatcherWrapper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WatcherWrapper").finish()
    }
}

/// The watcher and the folders it watches.
pub struct Watcher {
    watcher: FileWatcher,
    paths: HashSet<PathBuf>,
}

impl Watcher {
    pub fn new(watcher: FileWatcher) -> Self {
        Self {
            watcher,
            paths: HashSet::new(),
        }
    }

    /// Watches exactly `paths`: new ones are added, ones no longer shown are dropped.
    pub fn set_paths(&mut self, paths: HashSet<PathBuf>) {
        for path in self.paths.difference(&paths) {
            if let Err(err) = self.watcher.unwatch(path) {
                log::debug!("failed to unwatch {}: {err}", path.display());
            }
        }
        let mut watched = HashSet::with_capacity(paths.len());
        for path in paths {
            if self.paths.contains(&path) {
                watched.insert(path);
                continue;
            }
            match self.watcher.watch(&path, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    log::debug!("watching {}", path.display());
                    watched.insert(path);
                }
                // Not fatal: the folder may be gone, or the watch limit reached
                Err(err) => log::debug!("failed to watch {}: {err}", path.display()),
            }
        }
        self.paths = watched;
    }
}

/// Whether an event changes what a folder listing shows.
fn changes_listing(event: &DebouncedEvent) -> bool {
    use notify::EventKind;
    use notify::event::{MetadataKind, ModifyKind};
    match &event.kind {
        // Reading a file changes nothing
        EventKind::Access(_) => false,
        // Only data and the modification time are shown
        EventKind::Modify(ModifyKind::Metadata(kind)) => {
            matches!(kind, MetadataKind::Any | MetadataKind::WriteTime)
        }
        _ => true,
    }
}

/// Our own extraction staging folders come and go while extracting; the result is
/// what matters and it produces its own event.
fn is_staging(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(".archive-utility-"))
}

/// Paths changed by `events` that are worth a refresh.
pub fn changed_paths(events: &[DebouncedEvent]) -> Vec<PathBuf> {
    events
        .iter()
        .filter(|event| changes_listing(event))
        .flat_map(|event| event.paths.iter())
        .filter(|path| !path.ancestors().any(is_staging))
        .cloned()
        .collect()
}

/// Creates the watcher, sends it to the app, then forwards its events.
pub fn subscription() -> Subscription<Message> {
    struct WatcherSubscription;
    Subscription::run_with(TypeId::of::<WatcherSubscription>(), |_| {
        stream::channel(100, |mut output: mpsc::Sender<Message>| async move {
            let watcher_res = {
                let mut output = output.clone();
                new_debouncer(
                    Duration::from_millis(250),
                    Some(Duration::from_millis(250)),
                    move |events_res: DebounceEventResult| match events_res {
                        Ok(events) => {
                            let paths = changed_paths(&events);
                            if !paths.is_empty()
                                && let Err(err) = cosmic::iced::futures::executor::block_on(
                                    output.send(Message::FilesChanged(paths)),
                                )
                            {
                                log::warn!("failed to send file events: {err:?}");
                            }
                        }
                        Err(errs) => log::warn!("failed to watch files: {errs:?}"),
                    },
                )
            };
            match watcher_res {
                Ok(watcher) => {
                    let wrapper = WatcherWrapper {
                        watcher_opt: Some(watcher),
                    };
                    if let Err(err) = output.send(Message::Watcher(wrapper)).await {
                        log::warn!("failed to send file watcher: {err:?}");
                    }
                }
                Err(err) => log::warn!("failed to create file watcher: {err}"),
            }
            std::future::pending::<()>().await;
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_staging_folders() {
        assert!(is_staging(Path::new("/home/me/.archive-utility-x1Y2")));
        assert!(
            Path::new("/home/me/.archive-utility-x1Y2/a/b")
                .ancestors()
                .any(is_staging)
        );
        assert!(!is_staging(Path::new("/home/me/photos")));
    }
}
