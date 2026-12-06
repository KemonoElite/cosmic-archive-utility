// SPDX-License-Identifier: GPL-3.0-only

//! Browsing folders on disk, so archives can be found and opened in place.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A file or folder on disk.
#[derive(Clone, Debug)]
pub struct FsEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<String>,
    pub hidden: bool,
    /// Number of entries in a folder, hidden ones included, as COSMIC Files counts.
    pub children: Option<usize>,
}

/// The last component of `path` as text, or `""` when it has none (`/`, `..`).
pub fn file_name_lossy(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The last component of `path`, or the whole path when it has none, for labels.
pub fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// A typed path: a leading `~` stands for the home folder.
pub fn expand_home(text: &str) -> PathBuf {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => dirs::home_dir().map_or_else(
            || PathBuf::from(text),
            |home| home.join(rest.trim_start_matches('/')),
        ),
        _ => PathBuf::from(text),
    }
}

/// A folder typed in a dialog: `~` is the home folder and a relative path is taken
/// from `base`. `None` when nothing was typed.
pub fn resolve_typed_folder(text: &str, base: &Path) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(base.join(expand_home(text)))
}

/// The folder that holds `path`, or `/` for the root itself.
pub fn parent_dir(path: &Path) -> &Path {
    path.parent().unwrap_or_else(|| Path::new("/"))
}

/// Formats a file time in the local time zone, like 7-Zip lists them.
pub fn format_time(time: SystemTime) -> Option<String> {
    let timestamp = jiff::Timestamp::try_from(time).ok()?;
    let zoned = timestamp.to_zoned(jiff::tz::TimeZone::system());
    Some(zoned.strftime("%Y-%m-%d %H:%M:%S").to_string())
}

/// Lists a folder. Symbolic links are followed, so a link to a folder browses like one.
///
/// # Errors
///
/// Returns the folder and the reason when it cannot be read.
pub fn scan(dir: &Path) -> Result<Vec<FsEntry>, String> {
    let read_dir = fs::read_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let metadata = fs::metadata(&path).or_else(|_| entry.metadata());
        let (is_dir, size, modified) = match &metadata {
            Ok(m) => (
                m.is_dir(),
                if m.is_dir() { 0 } else { m.len() },
                m.modified().ok().and_then(format_time),
            ),
            Err(_) => (false, 0, None),
        };
        let children = if is_dir {
            fs::read_dir(&path).ok().map(Iterator::count)
        } else {
            None
        };
        entries.push(FsEntry {
            children,
            hidden: name.starts_with('.'),
            name,
            path,
            is_dir,
            size,
            modified,
        });
    }
    Ok(entries)
}

/// Private folder for files extracted so they can be opened, such as inner archives.
///
/// # Errors
///
/// Returns the I/O error if the folder cannot be created.
pub fn cache_dir() -> std::io::Result<PathBuf> {
    let dir = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("cosmic-archive-utility");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The app's temporary files that `in_use` (the folders of open tabs) does not hold,
/// with their total size, for Tools → Delete Temporary Files.
pub fn temporary_files(in_use: &[PathBuf]) -> (Vec<PathBuf>, u64) {
    let Ok(dir) = cache_dir() else {
        return (Vec::new(), 0);
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return (Vec::new(), 0);
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| !in_use.iter().any(|used| used == p))
        .collect();
    paths.sort();
    let size = paths.iter().map(|p| disk_usage(p)).sum();
    (paths, size)
}

/// Size of a file, or of everything in a folder, without following links.
fn disk_usage(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !metadata.is_dir() {
        return metadata.len();
    }
    fs::read_dir(path).map_or(0, |entries| {
        entries.flatten().map(|e| disk_usage(&e.path())).sum()
    })
}

/// Removes what earlier runs left in the cache folder, if they did not exit cleanly.
pub fn clean_cache() {
    const STALE: std::time::Duration = std::time::Duration::from_secs(12 * 60 * 60);
    let Ok(dir) = cache_dir() else {
        return;
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE);
        if stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Extensions opened in the browser rather than handed to another application.
const ARCHIVE_SUFFIXES: &[&str] = &[
    ".7z",
    ".zip",
    ".rar",
    ".tar",
    ".tgz",
    ".tbz",
    ".tbz2",
    ".txz",
    ".tzst",
    ".tlz",
    ".taz",
    ".gz",
    ".xz",
    ".bz2",
    ".zst",
    ".lzma",
    ".lz",
    ".lz4",
    ".z",
    ".iso",
    ".wim",
    ".swm",
    ".esd",
    ".cab",
    ".arj",
    ".cpio",
    ".rpm",
    ".deb",
    ".jar",
    ".war",
    ".ear",
    ".apk",
    ".xpi",
    ".dmg",
    ".lzh",
    ".lha",
    ".vhd",
    ".vhdx",
    ".vmdk",
    ".qcow2",
    ".msi",
    ".chm",
    ".cbz",
    ".cbr",
    ".cb7",
    ".nupkg",
    ".whl",
    ".squashfs",
    ".udf",
    ".xar",
    ".pkg",
    ".ar",
    ".a",
    ".nsis",
];

/// Whether a file name looks like something 7-Zip opens.
pub fn is_archive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    // Split volumes: name.7z.001, name.zip.001, name.001
    if let Some((_, ext)) = lower.rsplit_once('.')
        && ext.len() == 3
        && ext.chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    ARCHIVE_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

/// Compressed tarballs are listed and extracted through a pipe.
pub fn is_tarball_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".tar.gz",
        ".tgz",
        ".tar.xz",
        ".txz",
        ".tar.bz2",
        ".tbz2",
        ".tbz",
        ".tar.zst",
        ".tzst",
        ".tar.lzma",
        ".tlz",
        ".tar.z",
        ".taz",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// Splits a typed location into an archive and the folder inside it.
///
/// `/home/me/a.zip/docs/x` becomes (`/home/me/a.zip`, `docs/x`). A plain folder or file
/// returns itself with an empty inner path. `None` when nothing on the path exists.
pub fn resolve(path: &Path) -> Option<(PathBuf, String)> {
    if path.exists() {
        return Some((path.to_path_buf(), String::new()));
    }
    for ancestor in path.ancestors().skip(1) {
        if ancestor.is_file() {
            let inner = path
                .strip_prefix(ancestor)
                .ok()?
                .to_string_lossy()
                .trim_matches('/')
                .to_string();
            return Some((ancestor.to_path_buf(), inner));
        }
        if ancestor.exists() {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_names() {
        assert!(is_archive_name("photos.tar.gz"));
        assert!(is_archive_name("Backup.7Z"));
        assert!(is_archive_name("disk.7z.001"));
        assert!(!is_archive_name("notes.txt"));
        assert!(is_tarball_name("a.tar.xz"));
        assert!(!is_tarball_name("a.xz"));
    }

    #[test]
    fn expands_home_only_as_a_whole_component() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/x"), home.join("x"));
        assert_eq!(expand_home("~x"), PathBuf::from("~x"));
        assert_eq!(expand_home("/tmp"), PathBuf::from("/tmp"));
    }

    #[test]
    fn typed_folders_are_relative_to_the_base() {
        let base = Path::new("/home/me/Downloads");
        assert_eq!(
            resolve_typed_folder(" pieces ", base),
            Some(base.join("pieces"))
        );
        assert_eq!(
            resolve_typed_folder("/tmp/out", base),
            Some(PathBuf::from("/tmp/out"))
        );
        assert_eq!(resolve_typed_folder("   ", base), None);
    }

    #[test]
    fn names_of_paths() {
        assert_eq!(file_name_lossy(Path::new("/a/b.zip")), "b.zip");
        assert_eq!(file_name_lossy(Path::new("/")), "");
        assert_eq!(display_name(Path::new("/")), "/");
    }

    #[test]
    fn resolves_paths_inside_archives() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        fs::write(&archive, "x").unwrap();
        assert_eq!(
            resolve(&archive.join("docs/sub")),
            Some((archive.clone(), "docs/sub".to_string()))
        );
        assert_eq!(
            resolve(dir.path()),
            Some((dir.path().to_path_buf(), String::new()))
        );
        assert_eq!(resolve(&dir.path().join("missing/x")), None);
    }

    #[test]
    fn scans_folders() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join(".hidden"), "abc").unwrap();
        let mut entries = scan(dir.path()).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(entries.len(), 2);
        assert!(entries[0].hidden && entries[0].size == 3);
        assert!(entries[1].is_dir);
        assert!(entries[1].modified.is_some());
    }
}
