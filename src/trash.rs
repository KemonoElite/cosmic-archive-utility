// SPDX-License-Identifier: GPL-3.0-only

//! Deleting files on disk: to the Trash (the freedesktop trash, shared with COSMIC
//! Files), back out of it, or permanently.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the epoch, the unit the trash records deletion times in.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// In a Flatpak, points `$XDG_DATA_HOME` back at the user's real data folder, so the
/// Trash is the one COSMIC Files shows (`~/.local/share/Trash`) rather than a private
/// one in `~/.var/app/<id>/data`. Flatpak redirects `$XDG_DATA_HOME` into the sandbox
/// and keeps the real value in `$HOST_XDG_DATA_HOME` when the user had set one.
///
/// It changes the process environment, so it must run first thing in `main`, before
/// any other thread starts.
pub fn use_host_data_home() {
    if std::env::var_os("FLATPAK_ID").is_none() {
        return;
    }
    let host = std::env::var_os("HOST_XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".local/share")));
    if let Some(host) = host.filter(|dir| dir.is_dir()) {
        // SAFETY: called at the start of `main`, while the process has one thread
        unsafe { std::env::set_var("XDG_DATA_HOME", host) };
    }
}

/// Moves files and folders to the Trash.
pub fn move_to_trash(paths: &[PathBuf]) -> Result<(), String> {
    trash::delete_all(paths).map_err(|err| err.to_string())
}

/// Puts back what [`move_to_trash`] moved at or after `since`. When the Trash holds
/// several items from the same place, the most recent one is restored.
pub fn restore(paths: &[PathBuf], since: i64) -> Result<usize, String> {
    let items = trash::os_limited::list().map_err(|err| err.to_string())?;
    let mut newest: HashMap<PathBuf, trash::TrashItem> = HashMap::new();
    for item in items {
        // Allow for the clock ticking over between our timestamp and the trash's
        if item.time_deleted < since - 2 {
            continue;
        }
        let original = item.original_path();
        if !paths.contains(&original) {
            continue;
        }
        let keep = newest
            .get(&original)
            .is_none_or(|kept| kept.time_deleted < item.time_deleted);
        if keep {
            newest.insert(original, item);
        }
    }
    let count = newest.len();
    if count == 0 {
        return Err("the items are no longer in the Trash".to_string());
    }
    trash::os_limited::restore_all(newest.into_values()).map_err(|err| err.to_string())?;
    Ok(count)
}

/// Deletes files and folders for good. Symbolic links are removed, not followed.
pub fn delete_permanently(paths: &[PathBuf]) -> Result<usize, String> {
    let mut deleted = 0;
    for path in paths {
        let metadata =
            fs::symlink_metadata(path).map_err(|err| format!("{}: {err}", path.display()))?;
        let result = if metadata.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        result.map_err(|err| format!("{}: {err}", path.display()))?;
        deleted += 1;
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletes_permanently_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), "keep").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let folder = dir.path().join("folder");
        fs::create_dir_all(folder.join("sub")).unwrap();
        fs::write(folder.join("sub/x"), "x").unwrap();

        assert_eq!(delete_permanently(&[link.clone(), folder.clone()]), Ok(2));
        assert!(!link.exists() && !folder.exists());
        // The link's target is untouched
        assert!(target.join("keep.txt").exists());
    }

    #[test]
    fn trash_round_trip() {
        // Uses the real Trash of the user running the tests, under a temporary home
        let home = tempfile::tempdir().unwrap();
        // SAFETY: tests in this module do not read the environment concurrently
        unsafe { std::env::set_var("XDG_DATA_HOME", home.path().join("data")) };
        let file = home.path().join("doomed.txt");
        fs::write(&file, "bye").unwrap();
        let since = now();
        if move_to_trash(std::slice::from_ref(&file)).is_err() {
            eprintln!("no trash available here, skipping");
            return;
        }
        assert!(!file.exists());
        assert_eq!(restore(std::slice::from_ref(&file), since), Ok(1));
        assert_eq!(fs::read_to_string(&file).unwrap(), "bye");
    }
}
