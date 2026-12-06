// SPDX-License-Identifier: GPL-3.0-only

//! The archive model: what an archive contains, and the formats we can write.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fl;

/// One item reported by `7zz l -slt`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// The path exactly as 7-Zip reported it, used when passing it back to 7-Zip.
    pub raw_path: String,
    /// Normalized path: `/` separated, no leading `./` or `/`, no trailing `/`.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub packed_size: Option<u64>,
    pub modified: Option<String>,
    pub crc: Option<String>,
    pub method: Option<String>,
    pub encrypted: bool,
    pub comment: Option<String>,
}

/// Archive-wide properties from the header block of `7zz l -slt`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// 7-Zip's format name, such as `7z`, `zip` or `tar`.
    pub kind: String,
    pub physical_size: Option<u64>,
    pub method: Option<String>,
    pub solid: Option<bool>,
    pub volumes: Option<u64>,
    pub comment: Option<String>,
    /// Set when this is a tar inside a compression stream (`gzip`, `xz`...).
    pub compressed_tarball: Option<String>,
}

/// Everything `7zz l -slt` reported about an archive.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub info: Info,
    pub entries: Vec<Entry>,
}

impl Listing {
    /// Formats 7-Zip can update in place. Anything else is opened read-only.
    pub fn is_writable(&self) -> bool {
        self.info.compressed_tarball.is_none()
            && self.info.volumes.is_none()
            && matches!(
                self.info.kind.to_ascii_lowercase().as_str(),
                "7z" | "zip" | "tar" | "wim"
            )
    }

    /// Whether this is a tar inside a compression stream, read through a pipe.
    pub fn is_tarball(&self) -> bool {
        self.info.compressed_tarball.is_some()
    }

    /// Whether the archive's contents can be encrypted with a password.
    pub fn supports_password(&self) -> bool {
        matches!(self.info.kind.to_ascii_lowercase().as_str(), "7z" | "zip")
    }

    /// The format as shown to the user: `zip`, or `tar (gzip)` for a compressed tarball.
    pub fn display_kind(&self) -> String {
        match &self.info.compressed_tarball {
            Some(outer) => format!("tar ({outer})"),
            None => self.info.kind.clone(),
        }
    }
}

/// Normalizes a path reported by 7-Zip so the tree can be built from it.
pub fn normalize_path(raw: &str) -> String {
    let mut path = raw.replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    let path = path.trim_matches('/');
    let mut out = String::with_capacity(path.len());
    for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(part);
    }
    out
}

/// Joins a normalized archive folder and a name; the root folder is `""`.
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// The folder of a normalized archive path, `""` for the root.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// The last component of a normalized archive path.
pub fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// A folder inside the archive.
#[derive(Clone, Debug, Default)]
pub struct DirNode {
    /// The listing entry for this folder, if the archive stores one.
    pub entry: Option<usize>,
    pub subdirs: BTreeSet<String>,
    pub files: Vec<usize>,
    /// Total unpacked size of every file below this folder.
    pub size: u64,
    /// Number of files below this folder.
    pub file_count: usize,
}

/// The folder hierarchy of an archive, including folders the archive only implies.
#[derive(Clone, Debug, Default)]
pub struct ArchiveTree {
    pub dirs: HashMap<String, DirNode>,
}

impl ArchiveTree {
    /// Builds the tree of `entries`, the entries of a [`Listing`].
    pub fn new(entries: &[Entry]) -> Self {
        let mut tree = Self::default();
        tree.dirs.insert(String::new(), DirNode::default());

        for (i, entry) in entries.iter().enumerate() {
            if entry.path.is_empty() {
                continue;
            }
            if entry.is_dir {
                tree.ensure_dir(&entry.path).entry = Some(i);
            } else {
                let mut dir = parent(&entry.path);
                tree.ensure_dir(dir).files.push(i);
                // Account the file in every ancestor
                loop {
                    if let Some(node) = tree.dirs.get_mut(dir) {
                        node.size += entry.size;
                        node.file_count += 1;
                    }
                    if dir.is_empty() {
                        break;
                    }
                    dir = parent(dir);
                }
            }
        }

        tree
    }

    /// The node of the folder `path`, created with its missing ancestors.
    fn ensure_dir(&mut self, path: &str) -> &mut DirNode {
        if !path.is_empty() && !self.dirs.contains_key(path) {
            self.ensure_dir(parent(path))
                .subdirs
                .insert(file_name(path).to_string());
        }
        self.dirs.entry(path.to_string()).or_default()
    }

    /// The folder at the normalized `path`; `""` is the root.
    pub fn get(&self, path: &str) -> Option<&DirNode> {
        self.dirs.get(path)
    }

    /// Whether `path` is a folder, stored in the archive or implied by its contents.
    pub fn is_dir(&self, path: &str) -> bool {
        self.dirs.contains_key(path)
    }

    /// Number of direct children of a folder.
    pub fn child_count(&self, path: &str) -> usize {
        self.dirs
            .get(path)
            .map_or(0, |node| node.subdirs.len() + node.files.len())
    }

    /// Paths to hand to 7-Zip so a folder and everything below it is matched.
    ///
    /// A folder stored in the archive matches its children too. A folder the archive
    /// only implies has no item of its own, so its descendants are listed one by one.
    pub fn command_paths(&self, entries: &[Entry], path: &str) -> Vec<String> {
        let Some(node) = self.dirs.get(path) else {
            return entries
                .iter()
                .filter(|e| e.path == path)
                .map(|e| e.raw_path.clone())
                .collect();
        };
        if let Some(i) = node.entry {
            return vec![entries[i].raw_path.clone()];
        }
        let mut paths = Vec::new();
        for &i in &node.files {
            paths.push(entries[i].raw_path.clone());
        }
        for name in &node.subdirs {
            paths.extend(self.command_paths(entries, &join(path, name)));
        }
        paths
    }

    /// Rename pairs for 7-Zip's `rn` command that move `from` to `to`.
    pub fn rename_pairs(&self, entries: &[Entry], from: &str, to: &str) -> Vec<(String, String)> {
        match self.dirs.get(from) {
            Some(DirNode { entry: Some(i), .. }) => {
                // 7-Zip renames the children of a stored folder along with it
                let raw = &entries[*i].raw_path;
                vec![(raw.clone(), rename_raw(raw, from, to))]
            }
            Some(_) => {
                let prefix = format!("{from}/");
                entries
                    .iter()
                    .filter(|e| e.path.starts_with(&prefix))
                    .map(|e| (e.raw_path.clone(), rename_raw(&e.raw_path, from, to)))
                    .collect()
            }
            None => entries
                .iter()
                .filter(|e| e.path == from)
                .map(|e| (e.raw_path.clone(), rename_raw(&e.raw_path, from, to)))
                .collect(),
        }
    }

    /// Whether any file at or below `path` is encrypted.
    pub fn any_encrypted(&self, entries: &[Entry], path: &str) -> bool {
        let prefix = format!("{path}/");
        entries.iter().any(|e| {
            e.encrypted && (e.path == path || path.is_empty() || e.path.starts_with(&prefix))
        })
    }
}

/// Replaces the normalized prefix `from` of a raw 7-Zip path with `to`.
fn rename_raw(raw: &str, from: &str, to: &str) -> String {
    let normalized = normalize_path(raw);
    let rest = normalized.strip_prefix(from).unwrap_or("");
    format!("{to}{rest}")
}

/// Formats Archive Utility can create.
///
/// `AsRef<str>` gives the extension, which is how the format dropdowns label it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum ArchiveFormat {
    SevenZip,
    #[default]
    Zip,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
}

impl ArchiveFormat {
    /// Every format, in the order the format dropdowns list them.
    pub const ALL: [Self; 6] = [
        Self::Zip,
        Self::SevenZip,
        Self::TarGz,
        Self::TarXz,
        Self::TarBz2,
        Self::Tar,
    ];

    /// The file extension, with its leading dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::SevenZip => ".7z",
            Self::Zip => ".zip",
            Self::Tar => ".tar",
            Self::TarGz => ".tar.gz",
            Self::TarXz => ".tar.xz",
            Self::TarBz2 => ".tar.bz2",
        }
    }

    /// The 7-Zip `-t` type of the outer container.
    pub const fn seven_zip_type(self) -> &'static str {
        match self {
            Self::SevenZip => "7z",
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "gzip",
            Self::TarXz => "xz",
            Self::TarBz2 => "bzip2",
        }
    }

    /// Compressed tarballs are built by piping a tar stream into a compressor.
    pub const fn is_compressed_tarball(self) -> bool {
        matches!(self, Self::TarGz | Self::TarXz | Self::TarBz2)
    }

    /// Whether contents can be encrypted with a password.
    pub const fn supports_password(self) -> bool {
        matches!(self, Self::SevenZip | Self::Zip)
    }

    /// Whether file names can be encrypted too (`-mhe`).
    pub const fn supports_encrypted_names(self) -> bool {
        matches!(self, Self::SevenZip)
    }

    /// Whether a compression level applies; a plain tar does not compress.
    pub const fn supports_level(self) -> bool {
        !matches!(self, Self::Tar)
    }
}

impl AsRef<str> for ArchiveFormat {
    fn as_ref(&self) -> &str {
        self.extension()
    }
}

/// The compression levels 7-Zip's Add to Archive dialog offers.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum CompressionLevel {
    Store,
    Fastest,
    Fast,
    #[default]
    Normal,
    Maximum,
    Ultra,
}

impl CompressionLevel {
    /// Every level, fastest to smallest.
    pub const ALL: [Self; 6] = [
        Self::Store,
        Self::Fastest,
        Self::Fast,
        Self::Normal,
        Self::Maximum,
        Self::Ultra,
    ];

    /// The value for 7-Zip's `-mx` switch.
    pub const fn mx(self) -> u8 {
        match self {
            Self::Store => 0,
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 5,
            Self::Maximum => 7,
            Self::Ultra => 9,
        }
    }

    /// The localized name.
    pub fn label(self) -> String {
        match self {
            Self::Store => fl!("level-store"),
            Self::Fastest => fl!("level-fastest"),
            Self::Fast => fl!("level-fast"),
            Self::Normal => fl!("level-normal"),
            Self::Maximum => fl!("level-maximum"),
            Self::Ultra => fl!("level-ultra"),
        }
    }
}

/// Multi-part extensions, longest first, that are stripped to get an archive's name.
const STEM_SUFFIXES: &[&str] = &[
    ".tar.gz",
    ".tar.xz",
    ".tar.bz2",
    ".tar.zst",
    ".tar.lzma",
    ".tar.lz",
    ".tar.z",
    ".tgz",
    ".txz",
    ".tbz2",
    ".tbz",
    ".tzst",
    ".tlz",
    ".7z",
    ".zip",
    ".rar",
    ".tar",
    ".gz",
    ".xz",
    ".bz2",
    ".zst",
    ".lzma",
    ".iso",
    ".wim",
    ".cab",
    ".arj",
    ".cpio",
    ".rpm",
    ".deb",
    ".jar",
    ".apk",
    ".dmg",
    ".vhd",
    ".vhdx",
    ".img",
    ".chm",
    ".msi",
    ".lzh",
    ".lha",
    ".z",
];

/// The name of an archive without its extensions, used for extraction folders.
pub fn archive_stem(path: &Path) -> String {
    let name = crate::folder::file_name_lossy(path);
    let mut stem = name.as_str();

    // Volume suffixes: .001, .part1 ...
    if let Some((base, ext)) = stem.rsplit_once('.')
        && ext.len() >= 2
        && ext.chars().all(|c| c.is_ascii_digit())
    {
        stem = base;
    }
    let lower = stem.to_ascii_lowercase();
    if let Some((base, part)) = lower.rsplit_once(".part")
        && let Some(digits) = part.split('.').next()
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        stem = &stem[..base.len()];
    }

    let lower = stem.to_ascii_lowercase();
    for suffix in STEM_SUFFIXES {
        if lower.ends_with(suffix) && lower.len() > suffix.len() {
            return stem[..stem.len() - suffix.len()].to_string();
        }
    }
    match stem.rsplit_once('.') {
        Some((base, _)) if !base.is_empty() => base.to_string(),
        _ => stem.to_string(),
    }
}

/// Returns `path` if it is free, otherwise `name (1).ext`, `name (2).ext`...
pub fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() && path.symlink_metadata().is_err() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    let file_name = crate::folder::file_name_lossy(path);
    let (base, ext) = if path.is_dir() {
        (file_name.as_str(), "")
    } else {
        split_extension(&file_name)
    };
    let mut i: u64 = 1;
    loop {
        let candidate = parent.join(format!("{base} ({i}){ext}"));
        if candidate.symlink_metadata().is_err() {
            return candidate;
        }
        i += 1;
    }
}

/// Splits `photo.tar.gz` into (`photo`, `.tar.gz`) and `notes.txt` into (`notes`, `.txt`).
pub fn split_extension(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for compound in [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst"] {
        if lower.ends_with(compound) && lower.len() > compound.len() {
            let i = name.len() - compound.len();
            return (&name[..i], &name[i..]);
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// Groups multi-volume archive names: the set a name belongs to and its order in it.
///
/// Handles `name.part1.rar`, old style `name.rar` + `name.r00`, numbered volumes such as
/// `name.7z.001` / `name.zip.001` / `name.001`, and split zips (`name.z01` + `name.zip`).
/// The lowest order is the volume 7-Zip opens.
fn volume_key(name: &str) -> Option<(String, u32)> {
    let lower = name.to_ascii_lowercase();
    if let Some(stem) = lower.strip_suffix(".rar") {
        if let Some((base, num)) = stem.rsplit_once(".part")
            && !num.is_empty()
            && num.chars().all(|c| c.is_ascii_digit())
        {
            return Some((format!("part:{base}"), num.parse().unwrap_or(0)));
        }
        return Some((format!("rar:{stem}"), 0));
    }
    let (base, ext) = lower.rsplit_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if ext == "zip" {
        return Some((format!("zip:{base}"), 0));
    }
    if ext.len() == 3 {
        let (first, rest) = ext.split_at(1);
        if first == "r" && digits(rest) {
            return Some((format!("rar:{base}"), rest.parse::<u32>().unwrap_or(0) + 1));
        }
        if first == "z" && digits(rest) {
            return Some((format!("zip:{base}"), rest.parse().unwrap_or(0)));
        }
        if digits(ext) {
            return Some((format!("num:{base}"), ext.parse().unwrap_or(0)));
        }
    }
    None
}

/// The volumes of a split archive among `siblings`, the names in the same folder.
///
/// Returns the name to open and every volume, or `None` when `name` is a single file.
pub fn volume_set(siblings: &[String], name: &str) -> Option<(String, Vec<String>)> {
    let (key, _) = volume_key(name)?;
    let mut members: Vec<(u32, String)> = siblings
        .iter()
        .filter_map(|s| {
            let (k, order) = volume_key(s)?;
            (k == key).then(|| (order, s.clone()))
        })
        .collect();
    if members.len() < 2 {
        return None;
    }
    members.sort();
    let opener = members[0].1.clone();
    Some((opener, members.into_iter().map(|(_, n)| n).collect()))
}

/// Glob patterns for the open dialog filter.
pub const OPEN_GLOBS: &[&str] = &[
    "*.7z",
    "*.7z.001",
    "*.zip",
    "*.zip.001",
    "*.rar",
    "*.tar",
    "*.tar.gz",
    "*.tgz",
    "*.tar.xz",
    "*.txz",
    "*.tar.bz2",
    "*.tbz2",
    "*.tbz",
    "*.tar.zst",
    "*.tzst",
    "*.tar.lzma",
    "*.gz",
    "*.xz",
    "*.bz2",
    "*.zst",
    "*.lzma",
    "*.iso",
    "*.wim",
    "*.cab",
    "*.arj",
    "*.cpio",
    "*.rpm",
    "*.deb",
    "*.jar",
    "*.apk",
    "*.dmg",
    "*.lzh",
    "*.lha",
    "*.vhd",
    "*.vhdx",
    "*.msi",
    "*.chm",
    "*.z",
    "*.001",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, is_dir: bool, size: u64) -> Entry {
        Entry {
            raw_path: path.to_string(),
            path: normalize_path(path),
            is_dir,
            size,
            ..Entry::default()
        }
    }

    #[test]
    fn normalizes_paths() {
        assert_eq!(normalize_path("./a//b/"), "a/b");
        assert_eq!(normalize_path("/abs/x"), "abs/x");
        assert_eq!(normalize_path("win\\style\\p"), "win/style/p");
        assert_eq!(normalize_path("a/./b"), "a/b");
    }

    #[test]
    fn builds_implicit_tree() {
        let entries = vec![
            entry("a/b/c.txt", false, 10),
            entry("a/d.txt", false, 5),
            entry("e", true, 0),
        ];
        let tree = ArchiveTree::new(&entries);
        assert!(tree.is_dir("a"));
        assert!(tree.is_dir("a/b"));
        assert_eq!(tree.get("").unwrap().size, 15);
        assert_eq!(tree.get("a").unwrap().file_count, 2);
        assert_eq!(tree.child_count(""), 2);
        // Implicit folder lists its descendants
        let mut paths = tree.command_paths(&entries, "a");
        paths.sort();
        assert_eq!(paths, vec!["a/b/c.txt", "a/d.txt"]);
        // Stored folder is matched by its own path
        assert_eq!(tree.command_paths(&entries, "e"), vec!["e"]);
        let pairs = tree.rename_pairs(&entries, "a", "z");
        assert!(pairs.contains(&("a/b/c.txt".into(), "z/b/c.txt".into())));
    }

    #[test]
    fn archive_stems() {
        assert_eq!(archive_stem(Path::new("/x/photos.tar.gz")), "photos");
        assert_eq!(archive_stem(Path::new("backup.7z.001")), "backup");
        assert_eq!(archive_stem(Path::new("Game.part1.rar")), "Game");
        assert_eq!(archive_stem(Path::new("notes.zip")), "notes");
        assert_eq!(archive_stem(Path::new("v1.2.zip")), "v1.2");
        assert_eq!(archive_stem(Path::new("README")), "README");
    }

    #[test]
    fn finds_volume_sets() {
        let names: Vec<String> = [
            "movie.part2.rar",
            "movie.part1.rar",
            "movie.part10.rar",
            "other.rar",
            "old.rar",
            "old.r00",
            "old.r01",
            "disk.7z.001",
            "disk.7z.002",
            "split.z01",
            "split.zip",
            "readme.txt",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        let (open, all) = volume_set(&names, "movie.part2.rar").unwrap();
        assert_eq!(open, "movie.part1.rar");
        assert_eq!(all.len(), 3);
        assert_eq!(volume_set(&names, "other.rar"), None);
        assert_eq!(volume_set(&names, "old.r01").unwrap().0, "old.rar");
        assert_eq!(volume_set(&names, "disk.7z.002").unwrap().0, "disk.7z.001");
        assert_eq!(volume_set(&names, "split.z01").unwrap().0, "split.zip");
        assert_eq!(volume_set(&names, "readme.txt"), None);
    }

    #[test]
    fn splits_extensions() {
        assert_eq!(split_extension("a.tar.gz"), ("a", ".tar.gz"));
        assert_eq!(split_extension("a.txt"), ("a", ".txt"));
        assert_eq!(split_extension(".hidden"), (".hidden", ""));
    }
}
