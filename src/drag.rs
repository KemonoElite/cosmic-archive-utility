// SPDX-License-Identifier: GPL-3.0-only

//! Dragging items out of the window into a file manager or another app.
//!
//! Files on disk are offered as they are. Items inside an archive have no file to
//! offer, so when the drag starts they are extracted in the background into a private
//! folder, and the drop target gets those copies once extraction has finished
//! (usually long before the pointer reaches it).

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use cosmic::iced::clipboard::mime::AsMimeTypes;
use url::Url;

use crate::config::{ExtractLayout, OverwriteMode};
use crate::operation::Operation;
use crate::sevenzip::Controller;

/// How long a drop waits for extraction before giving up.
const MAX_WAIT: Duration = Duration::from_secs(30 * 60);

/// What to extract for a drag out of an archive.
#[derive(Clone, Debug)]
pub struct ArchiveItems {
    pub bin: PathBuf,
    pub archive: PathBuf,
    pub password: Option<String>,
    pub tarball: bool,
    /// Raw 7-Zip paths, split volumes included.
    pub entries: Vec<String>,
    /// The folder inside the archive the items are in.
    pub strip_prefix: String,
    /// The dragged items, relative to `strip_prefix`.
    pub names: Vec<String>,
    /// Where to make the private folder: the app's cache folder when not given.
    pub temp_root: Option<PathBuf>,
}

/// The source of a drag: files on disk, or items being extracted for it.
#[derive(Clone, Debug)]
pub enum DragSource {
    Files(Vec<PathBuf>),
    Archive(ArchiveItems),
}

#[derive(Debug)]
enum State {
    Extracting,
    Ready(Vec<PathBuf>),
    Failed,
}

/// The data of a drag, as the drop target asks for it.
#[derive(Clone, Debug)]
pub struct DragData {
    state: Arc<(Mutex<State>, Condvar)>,
}

impl DragData {
    /// Called when the drag starts: archive items begin extracting right away.
    pub fn start(source: &DragSource) -> Self {
        let data = Self {
            state: Arc::new((Mutex::new(State::Extracting), Condvar::new())),
        };
        match source {
            DragSource::Files(paths) => data.finish(State::Ready(paths.clone())),
            DragSource::Archive(items) => {
                let items = items.clone();
                let data = data.clone();
                std::thread::spawn(move || {
                    let result = extract(&items);
                    if let Err(err) = &result {
                        log::warn!("dragging out of {}: {err}", items.archive.display());
                    }
                    data.finish(result.map_or(State::Failed, State::Ready));
                });
            }
        }
        data
    }

    fn finish(&self, state: State) {
        let (lock, ready) = &*self.state;
        if let Ok(mut current) = lock.lock() {
            *current = state;
        }
        ready.notify_all();
    }

    /// The files to hand over, once they exist. Waits for extraction to end.
    pub fn paths(&self) -> Option<Vec<PathBuf>> {
        let (lock, ready) = &*self.state;
        let guard = lock.lock().ok()?;
        let (guard, _timeout) = ready
            .wait_timeout_while(guard, MAX_WAIT, |state| matches!(state, State::Extracting))
            .ok()?;
        match &*guard {
            State::Ready(paths) if !paths.is_empty() => Some(paths.clone()),
            _ => None,
        }
    }
}

/// Extracts the items into a new private folder; returns them there.
fn extract(items: &ArchiveItems) -> Result<Vec<PathBuf>, String> {
    let root = match &items.temp_root {
        Some(root) => root.clone(),
        None => crate::folder::cache_dir().map_err(|e| e.to_string())?,
    };
    let dir = tempfile::Builder::new()
        .prefix("drag-")
        .tempdir_in(root)
        .map_err(|e| e.to_string())?
        // Kept for the drop target to copy from; the cache is cleaned later
        .keep();
    let operation = Operation::Extract {
        archive: items.archive.clone(),
        password: items.password.clone(),
        tarball: items.tarball,
        entries: items.entries.clone(),
        strip_prefix: items.strip_prefix.clone(),
        dest: dir.clone(),
        layout: ExtractLayout::Direct,
        overwrite: OverwriteMode::Overwrite,
    };
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
        .and_then(|runtime| {
            runtime
                .block_on(operation.perform(items.bin.clone(), Controller::default()))
                .map_err(|e| e.to_string())
        });
    if let Err(err) = result {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(err);
    }
    let paths: Vec<PathBuf> = items
        .names
        .iter()
        .map(|name| dir.join(name))
        .filter(|path| path.symlink_metadata().is_ok())
        .collect();
    if paths.is_empty() {
        return Err("nothing was extracted".into());
    }
    Ok(paths)
}

fn uris(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|path| Url::from_file_path(path).ok())
        .map(String::from)
        .collect()
}

impl AsMimeTypes for DragData {
    fn available(&self) -> Cow<'static, [String]> {
        Cow::Owned(vec![
            "text/uri-list".to_string(),
            "x-special/gnome-copied-files".to_string(),
            "text/plain;charset=utf-8".to_string(),
            "text/plain".to_string(),
        ])
    }

    fn as_bytes(&self, mime_type: &str) -> Option<Cow<'static, [u8]>> {
        let paths = self.paths()?;
        let text = match mime_type {
            "text/uri-list" => uris(&paths)
                .into_iter()
                .map(|uri| uri + "\r\n")
                .collect::<String>(),
            // Nautilus' format: a copy, never a move of the private files
            "x-special/gnome-copied-files" => std::iter::once("copy".to_string())
                .chain(uris(&paths))
                .collect::<Vec<_>>()
                .join("\n"),
            "text/plain" | "text/plain;charset=utf-8" => paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => return None,
        };
        Some(Cow::Owned(text.into_bytes()))
    }
}

/// Files a drop brought from this app's own private folder, such as a drag out
/// that came back: they must not be added to an archive.
pub fn is_own_temporary(path: &std::path::Path) -> bool {
    crate::folder::cache_dir().is_ok_and(|cache| path.starts_with(cache))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_on_disk_are_offered_as_they_are() {
        let data = DragData::start(&DragSource::Files(vec![PathBuf::from("/home/me/a b.txt")]));
        let bytes = data.as_bytes("text/uri-list").unwrap();
        assert_eq!(&*bytes, b"file:///home/me/a%20b.txt\r\n");
        let gnome = data.as_bytes("x-special/gnome-copied-files").unwrap();
        assert_eq!(&*gnome, b"copy\nfile:///home/me/a%20b.txt");
        assert!(data.as_bytes("image/png").is_none());
    }

    #[test]
    fn archive_items_are_extracted_for_the_drop() {
        let Some(bin) = crate::sevenzip::find_binary("") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("photos/day 1")).unwrap();
        std::fs::write(src.join("photos/notes.txt"), "trip").unwrap();
        std::fs::write(src.join("photos/day 1/a.jpg"), "jpeg").unwrap();
        std::fs::write(src.join("other.txt"), "x").unwrap();
        let archive = dir.path().join("trip.7z");
        let status = std::process::Command::new(&bin)
            .args(["a", "-pPW", "-bso0", "-bsp0"])
            .arg(&archive)
            .arg(src.join("photos"))
            .arg(src.join("other.txt"))
            .status()
            .unwrap();
        assert!(status.success());

        // Drag "notes.txt" and the folder "day 1" from inside "photos"
        let items = ArchiveItems {
            bin,
            archive,
            password: Some("PW".into()),
            tarball: false,
            entries: vec!["photos/notes.txt".into(), "photos/day 1".into()],
            strip_prefix: "photos".into(),
            names: vec!["notes.txt".into(), "day 1".into()],
            // Not the cache folder: builds such as Nix's have no writable home
            temp_root: Some(dir.path().join("cache")),
        };
        std::fs::create_dir_all(dir.path().join("cache")).unwrap();
        let data = DragData::start(&DragSource::Archive(items));
        let paths = data.paths().expect("extracted");
        assert_eq!(paths.len(), 2);
        assert!(
            paths
                .iter()
                .all(|p| p.starts_with(dir.path().join("cache")))
        );
        assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), "trip");
        assert_eq!(
            std::fs::read_to_string(paths[1].join("a.jpg")).unwrap(),
            "jpeg"
        );
        // Only what was dragged
        let folder = paths[0].parent().unwrap();
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["day 1", "notes.txt"]);
        let uri_list = data.as_bytes("text/uri-list").unwrap();
        assert!(String::from_utf8_lossy(&uri_list).contains("day%201"));
    }

    #[test]
    fn wrong_password_offers_nothing() {
        let Some(bin) = crate::sevenzip::find_binary("") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "secret").unwrap();
        let archive = dir.path().join("s.7z");
        std::process::Command::new(&bin)
            .args(["a", "-pPW", "-bso0", "-bsp0"])
            .arg(&archive)
            .arg(dir.path().join("a.txt"))
            .status()
            .unwrap();
        let data = DragData::start(&DragSource::Archive(ArchiveItems {
            bin,
            archive,
            password: Some("wrong".into()),
            tarball: false,
            entries: vec!["a.txt".into()],
            strip_prefix: String::new(),
            names: vec!["a.txt".into()],
            temp_root: Some(dir.path().to_path_buf()),
        }));
        assert!(data.paths().is_none());
        assert!(data.as_bytes("text/uri-list").is_none());
        // Its private folder was removed again
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("drag-"))
            .count();
        assert_eq!(leftovers, 0);
    }
}
