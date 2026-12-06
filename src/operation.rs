// SPDX-License-Identifier: GPL-3.0-only

//! Long running archive operations, each backed by one or two 7-Zip processes.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use cosmic::widget::segmented_button::Entity;

use crate::archive::{ArchiveFormat, CompressionLevel, archive_stem, unique_path};
use crate::checksum::{self, HashMethod};
use crate::config::{ExtractLayout, OverwriteMode};
use crate::fl;
use crate::folder::display_name;
use crate::sevenzip::{
    self, Controller, Error, Invocation, ProgressFrom, known_password_arg, password_arg,
};

/// Switches shared by commands that report progress on stdout.
const PROGRESS_SWITCHES: [&str; 4] = ["-bsp1", "-bso0", "-bse2", "-sccUTF-8"];

/// A job the user started, described fully enough to run it again with a password.
#[derive(Clone, Debug)]
pub enum Operation {
    /// Extracts the whole archive, or the given entries, to `dest`.
    Extract {
        archive: PathBuf,
        password: Option<String>,
        tarball: bool,
        /// Raw 7-Zip paths. Empty extracts everything.
        entries: Vec<String>,
        /// Folder inside the archive the entries are in, removed from their paths.
        strip_prefix: String,
        dest: PathBuf,
        layout: ExtractLayout,
        overwrite: OverwriteMode,
    },
    /// Extracts files to a private folder so one of them can be opened: with its
    /// default application, or as an archive inside the archive (with all its volumes).
    Open {
        archive: PathBuf,
        password: Option<String>,
        tarball: bool,
        /// Raw 7-Zip paths to extract.
        entries: Vec<String>,
        /// Normalized path of the file to open once extracted.
        path: String,
        temp_root: PathBuf,
        target: OpenTarget,
    },
    /// Makes a new archive of `sources`.
    Create {
        output: PathBuf,
        sources: Vec<PathBuf>,
        format: ArchiveFormat,
        level: CompressionLevel,
        password: Option<String>,
        encrypt_names: bool,
    },
    /// Adds files and folders to `target_dir` inside the archive.
    Add {
        archive: PathBuf,
        password: Option<String>,
        sources: Vec<PathBuf>,
        target_dir: String,
    },
    /// Removes raw 7-Zip paths from the archive.
    Delete {
        archive: PathBuf,
        password: Option<String>,
        entries: Vec<String>,
    },
    /// Renames items inside the archive, as `(from, to)` raw 7-Zip paths.
    Rename {
        archive: PathBuf,
        password: Option<String>,
        pairs: Vec<(String, String)>,
    },
    /// Checks the archive's integrity (`7zz t`).
    Test {
        archive: PathBuf,
        password: Option<String>,
    },
    /// Cuts a file into `name.001`, `name.002`, … like 7-Zip's Split File.
    Split {
        source: PathBuf,
        dest_dir: PathBuf,
        volume_size: u64,
    },
    /// Joins `name.001` and the pieces after it, like 7-Zip's Combine Files.
    Combine { first: PathBuf, dest_dir: PathBuf },
    /// Calculates checksums of files and folders on disk, or of entries of an archive,
    /// which are extracted to a private folder first.
    Checksum {
        method: HashMethod,
        /// The folder the names are relative to: on disk, or inside the archive.
        dir: PathBuf,
        names: Vec<PathBuf>,
        /// The archive the names are in, with what is needed to extract them.
        archive: Option<PathBuf>,
        password: Option<String>,
        tarball: bool,
        /// Raw 7-Zip paths to extract.
        entries: Vec<String>,
        temp_root: PathBuf,
    },
}

/// Where a file extracted by [`Operation::Open`] is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    /// With the file's default application.
    DefaultApp,
    /// As a nested archive, in this tab.
    Tab(Entity),
}

/// What a finished operation produced.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// The extracted item or folder, the created archive, or the opened file.
    pub path: Option<PathBuf>,
    pub checksums: Option<checksum::Report>,
}

/// The file name, or the number of items, a checksum is calculated for.
pub fn checksum_subject(names: &[PathBuf]) -> String {
    match names {
        [name] => display_name(name),
        names => fl!("items", items = names.len()),
    }
}

impl Operation {
    /// The archive this operation reads or writes.
    pub fn archive(&self) -> &Path {
        match self {
            Self::Extract { archive, .. }
            | Self::Open { archive, .. }
            | Self::Add { archive, .. }
            | Self::Delete { archive, .. }
            | Self::Rename { archive, .. }
            | Self::Test { archive, .. } => archive,
            Self::Create { output, .. } => output,
            Self::Checksum { archive, dir, .. } => archive.as_deref().unwrap_or(dir),
            Self::Split { source, .. } => source,
            Self::Combine { first, .. } => first,
        }
    }

    /// Returns the same operation using `new_password`.
    pub fn with_password(mut self, new_password: String) -> Self {
        match &mut self {
            Self::Extract { password, .. }
            | Self::Open { password, .. }
            | Self::Add { password, .. }
            | Self::Delete { password, .. }
            | Self::Rename { password, .. }
            | Self::Test { password, .. }
            | Self::Checksum { password, .. }
            | Self::Create { password, .. } => *password = Some(new_password),
            // Plain files, no password
            Self::Split { .. } | Self::Combine { .. } => {}
        }
        self
    }

    /// Whether a password was given, so a password error means it was wrong.
    pub const fn has_password(&self) -> bool {
        match self {
            Self::Extract { password, .. }
            | Self::Open { password, .. }
            | Self::Add { password, .. }
            | Self::Delete { password, .. }
            | Self::Rename { password, .. }
            | Self::Test { password, .. }
            | Self::Checksum { password, .. }
            | Self::Create { password, .. } => password.is_some(),
            Self::Split { .. } | Self::Combine { .. } => false,
        }
    }

    /// Operations that change the archive, so open tabs must be reloaded.
    pub const fn modifies_archive(&self) -> bool {
        matches!(
            self,
            Self::Add { .. } | Self::Delete { .. } | Self::Rename { .. } | Self::Create { .. }
        )
    }

    /// What the progress footer says while the operation runs.
    pub fn pending_text(&self) -> String {
        let name = display_name(self.archive());
        match self {
            Self::Extract { .. } => fl!("pending-extract", name = name),
            Self::Open { path, .. } => {
                fl!(
                    "pending-open",
                    name = crate::archive::file_name(path).to_string()
                )
            }
            Self::Create { .. } => fl!("pending-create", name = name),
            Self::Add { sources, .. } => {
                fl!("pending-add", items = sources.len(), name = name)
            }
            Self::Delete { entries, .. } => {
                fl!("pending-delete", items = entries.len(), name = name)
            }
            Self::Rename { .. } => fl!("pending-rename", name = name),
            Self::Test { .. } => fl!("pending-test", name = name),
            Self::Split { .. } => fl!("pending-split", name = name),
            Self::Combine { first, .. } => fl!(
                "pending-combine",
                name = crate::split::combined_name(first).unwrap_or(name)
            ),
            Self::Checksum { method, names, .. } => fl!(
                "pending-checksum",
                method = method.label(),
                name = checksum_subject(names)
            ),
        }
    }

    /// What the toast says when the operation succeeded; empty for operations whose
    /// result is shown another way.
    pub fn completed_text(&self) -> String {
        let name = display_name(self.archive());
        match self {
            Self::Extract { .. } => fl!("completed-extract", name = name),
            Self::Open { .. } | Self::Checksum { .. } => String::new(),
            Self::Create { .. } => fl!("completed-create", name = name),
            Self::Add { sources, .. } => {
                fl!("completed-add", items = sources.len(), name = name)
            }
            Self::Delete { entries, .. } => {
                fl!("completed-delete", items = entries.len(), name = name)
            }
            Self::Rename { .. } => fl!("completed-rename", name = name),
            Self::Test { .. } => fl!("completed-test", name = name),
            Self::Split { .. } => fl!("completed-split", name = name),
            Self::Combine { first, .. } => fl!(
                "completed-combine",
                name = crate::split::combined_name(first).unwrap_or(name)
            ),
        }
    }

    /// Runs the operation with the 7-Zip at `bin`; `controller` reports progress and
    /// cancels it.
    ///
    /// # Errors
    ///
    /// See [`sevenzip::run`]. An [`Operation::Create`] that fails leaves no partial
    /// archive behind.
    pub async fn perform(self, bin: PathBuf, controller: Controller) -> Result<Outcome, Error> {
        match self {
            Self::Extract {
                archive,
                password,
                tarball,
                entries,
                strip_prefix,
                dest,
                layout,
                overwrite,
            } => {
                extract(
                    &bin,
                    &archive,
                    password.as_deref(),
                    tarball,
                    &entries,
                    strip_prefix,
                    dest,
                    layout,
                    overwrite,
                    &controller,
                )
                .await
            }
            Self::Open {
                archive,
                password,
                tarball,
                entries,
                path,
                temp_root,
                target: _,
            } => {
                tokio::fs::create_dir_all(&temp_root).await?;
                let (producer, main, progress) =
                    extract_invocations(&archive, password.as_deref(), tarball, &temp_root);
                let (main, _list) = main.paths(&entries)?;
                sevenzip::run(
                    &bin,
                    producer,
                    main,
                    progress,
                    password.is_some(),
                    &controller,
                )
                .await?;
                let file = temp_root.join(&path);
                if file.exists() {
                    Ok(Outcome {
                        path: Some(file),
                        ..Outcome::default()
                    })
                } else {
                    Err(Error::Failed(fl!("extracted-file-missing")))
                }
            }
            Self::Split {
                source,
                dest_dir,
                volume_size,
            } => crate::split::split(&source, &dest_dir, volume_size, &controller)
                .await
                .map(|first| Outcome {
                    path: Some(first),
                    ..Outcome::default()
                }),
            Self::Combine { first, dest_dir } => {
                crate::split::combine(&first, &dest_dir, &controller)
                    .await
                    .map(|file| Outcome {
                        path: Some(file),
                        ..Outcome::default()
                    })
            }
            Self::Checksum {
                method,
                dir,
                names,
                archive,
                password,
                tarball,
                entries,
                temp_root,
            } => {
                checksums(
                    &bin,
                    method,
                    &dir,
                    &names,
                    archive.as_deref(),
                    password.as_deref(),
                    tarball,
                    &entries,
                    &temp_root,
                    &controller,
                )
                .await
            }
            Self::Create {
                output,
                sources,
                format,
                level,
                password,
                encrypt_names,
            } => {
                let result = create(
                    &bin,
                    &output,
                    &sources,
                    format,
                    level,
                    password.as_deref(),
                    encrypt_names,
                    &controller,
                )
                .await;
                if result.is_err() {
                    // Do not leave a partial archive behind
                    let _ = tokio::fs::remove_file(&output).await;
                }
                result.map(|()| Outcome {
                    path: Some(output),
                    ..Outcome::default()
                })
            }
            Self::Add {
                archive,
                password,
                sources,
                target_dir,
            } => add(
                &bin,
                &archive,
                password.as_deref(),
                &sources,
                &target_dir,
                &controller,
            )
            .await
            .map(|()| Outcome::default()),
            Self::Delete {
                archive,
                password,
                entries,
            } => {
                let main = Invocation::new(["d", "-spd"])
                    .args(PROGRESS_SWITCHES)
                    .args(known_password_arg(password.as_deref()))
                    .arg("--")
                    .arg(&archive);
                let (main, _list) = main.paths(&entries)?;
                run_single(&bin, main, password.is_some(), &controller).await?;
                Ok(Outcome::default())
            }
            Self::Rename {
                archive,
                password,
                pairs,
            } => {
                let main = Invocation::new(["rn", "-spd"])
                    .args(PROGRESS_SWITCHES)
                    .args(known_password_arg(password.as_deref()))
                    .arg("--")
                    .arg(&archive);
                let flat: Vec<String> = pairs.into_iter().flat_map(|(a, b)| [a, b]).collect();
                let (main, _list) = main.paths(&flat)?;
                run_single(&bin, main, password.is_some(), &controller).await?;
                Ok(Outcome::default())
            }
            Self::Test { archive, password } => {
                let main = Invocation::new(["t"])
                    .args(PROGRESS_SWITCHES)
                    .arg(password_arg(password.as_deref()))
                    .arg("--")
                    .arg(&archive);
                run_single(&bin, main, password.is_some(), &controller).await?;
                Ok(Outcome::default())
            }
        }
    }
}

/// Runs one 7-Zip process that reports progress on stdout.
async fn run_single(
    bin: &Path,
    main: Invocation,
    had_password: bool,
    controller: &Controller,
) -> Result<String, Error> {
    sevenzip::run(
        bin,
        None,
        main,
        ProgressFrom::Stdout,
        had_password,
        controller,
    )
    .await
}

fn output_arg(dir: &Path) -> OsString {
    let mut arg = OsString::from("-o");
    arg.push(dir);
    arg
}

/// Builds the processes that extract `archive` into `dir`. Item paths may be
/// appended to the returned main invocation.
fn extract_invocations(
    archive: &Path,
    password: Option<&str>,
    tarball: bool,
    dir: &Path,
) -> (Option<Invocation>, Invocation, ProgressFrom) {
    if tarball {
        (
            Some(sevenzip::tarball_producer(archive, password, true)),
            Invocation::new([
                "x",
                "-y",
                "-spd",
                "-si",
                "-ttar",
                "-bsp0",
                "-bso0",
                "-bse2",
                "-sccUTF-8",
            ])
            .arg(output_arg(dir))
            .arg("--"),
            ProgressFrom::ProducerStderr,
        )
    } else {
        (
            None,
            Invocation::new(["x", "-y", "-spd"])
                .args(PROGRESS_SWITCHES)
                .arg(password_arg(password))
                .arg(output_arg(dir))
                .arg("--")
                .arg(archive),
            ProgressFrom::Stdout,
        )
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the fields of Operation::Extract, destructured by its only caller"
)]
async fn extract(
    bin: &Path,
    archive: &Path,
    password: Option<&str>,
    tarball: bool,
    entries: &[String],
    strip_prefix: String,
    dest: PathBuf,
    layout: ExtractLayout,
    overwrite: OverwriteMode,
    controller: &Controller,
) -> Result<Outcome, Error> {
    tokio::fs::create_dir_all(&dest).await?;
    // Extract next to the destination first, so the result can be moved into place
    // with a rename and conflicts are handled by us rather than by 7-Zip.
    let staging = tempfile::Builder::new()
        .prefix(".archive-utility-")
        .tempdir_in(&dest)?;

    let (producer, main, progress) =
        extract_invocations(archive, password, tarball, staging.path());
    let (main, _list) = main.paths(entries)?;
    sevenzip::run(
        bin,
        producer,
        main,
        progress,
        password.is_some(),
        controller,
    )
    .await?;

    let staging_path = staging.path().to_path_buf();
    let stem = archive_stem(archive);
    // A selection always lands directly in the destination
    let layout = if entries.is_empty() {
        layout
    } else {
        ExtractLayout::Direct
    };
    let placed = tokio::task::spawn_blocking(move || -> io::Result<PathBuf> {
        let mut root = staging_path.join(&strip_prefix);
        if strip_prefix.is_empty() || !root.is_dir() {
            root.clone_from(&staging_path);
        }
        let top: Vec<PathBuf> = fs::read_dir(&root)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        let target_of = |item: &Path| dest.join(item.file_name().unwrap_or_default());
        match layout {
            ExtractLayout::Smart if top.len() == 1 => {
                place(&top[0], &target_of(&top[0]), overwrite)
            }
            ExtractLayout::Smart | ExtractLayout::Folder => {
                let name = if stem.is_empty() {
                    fl!("extracted")
                } else {
                    stem
                };
                place(&root, &dest.join(name), overwrite)
            }
            ExtractLayout::Direct => {
                let mut last = dest.clone();
                for item in &top {
                    last = place(item, &target_of(item), overwrite)?;
                }
                Ok(if top.len() == 1 { last } else { dest })
            }
        }
    })
    .await
    .map_err(|err| Error::Io(err.to_string()))??;

    // Removes whatever was skipped
    drop(staging);
    Ok(Outcome {
        path: Some(placed),
        ..Outcome::default()
    })
}

/// Moves `src` to `dst`, resolving a conflict according to `mode`. Folders are merged.
fn place(src: &Path, dst: &Path, mode: OverwriteMode) -> io::Result<PathBuf> {
    let Ok(dst_meta) = fs::symlink_metadata(dst) else {
        fs::rename(src, dst)?;
        return Ok(dst.to_path_buf());
    };
    let src_is_dir = fs::symlink_metadata(src)?.is_dir();
    match mode {
        OverwriteMode::Rename => {
            let target = unique_path(dst);
            fs::rename(src, &target)?;
            Ok(target)
        }
        OverwriteMode::Skip | OverwriteMode::Overwrite if src_is_dir && dst_meta.is_dir() => {
            for child in fs::read_dir(src)? {
                let child = child?;
                place(&child.path(), &dst.join(child.file_name()), mode)?;
            }
            Ok(dst.to_path_buf())
        }
        OverwriteMode::Skip => Ok(dst.to_path_buf()),
        OverwriteMode::Overwrite => {
            if dst_meta.is_dir() {
                fs::remove_dir_all(dst)?;
            } else {
                fs::remove_file(dst)?;
            }
            fs::rename(src, dst)?;
            Ok(dst.to_path_buf())
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the fields of Operation::Create, destructured by its only caller"
)]
async fn create(
    bin: &Path,
    output: &Path,
    sources: &[PathBuf],
    format: ArchiveFormat,
    level: CompressionLevel,
    password: Option<&str>,
    encrypt_names: bool,
    controller: &Controller,
) -> Result<(), Error> {
    if output.exists() {
        return Err(Error::Failed(fl!("file-already-exists")));
    }
    let level_arg = format!("-mx{}", level.mx());
    let type_arg = format!("-t{}", format.seven_zip_type());

    if format.is_compressed_tarball() {
        let producer = Invocation::new([
            "a",
            "-ttar",
            "-so",
            "-an",
            "-bsp2",
            "-sccUTF-8",
            "-spd",
            "--",
        ])
        .args(sources);
        let mut stdin_name = OsString::from("-si");
        stdin_name.push(format!("{}.tar", archive_stem(output)));
        let main = Invocation::new([
            "a",
            type_arg.as_str(),
            level_arg.as_str(),
            "-bsp0",
            "-bso0",
            "-bse2",
            "-sccUTF-8",
        ])
        .arg(stdin_name)
        .arg("--")
        .arg(output);
        sevenzip::run(
            bin,
            Some(producer),
            main,
            ProgressFrom::ProducerStderr,
            false,
            controller,
        )
        .await?;
        return Ok(());
    }

    let mut main = Invocation::new(["a", type_arg.as_str(), "-spd"]).args(PROGRESS_SWITCHES);
    if format.supports_level() {
        main = main.arg(level_arg);
    }
    if let Some(password) = password.filter(|p| !p.is_empty())
        && format.supports_password()
    {
        main = main.arg(password_arg(Some(password)));
        match format {
            ArchiveFormat::SevenZip if encrypt_names => main = main.arg("-mhe=on"),
            ArchiveFormat::Zip => main = main.arg("-mem=AES256"),
            _ => {}
        }
    }
    let main = main.arg("--").arg(output).args(sources);
    run_single(bin, main, false, controller).await?;
    Ok(())
}

async fn add(
    bin: &Path,
    archive: &Path,
    password: Option<&str>,
    sources: &[PathBuf],
    target_dir: &str,
    controller: &Controller,
) -> Result<(), Error> {
    let main = Invocation::new(["a", "-spd"])
        .args(PROGRESS_SWITCHES)
        .args(known_password_arg(password));

    if target_dir.is_empty() {
        // 7-Zip stores absolute paths by their last component
        let main = main.arg("--").arg(archive).args(sources);
        run_single(bin, main, password.is_some(), controller).await?;
        return Ok(());
    }

    // To add into a folder, mirror the folder in a staging directory with links to the
    // sources. 7-Zip follows symbolic links by default, so their content is stored.
    let staging = tempfile::Builder::new()
        .prefix("archive-utility-add-")
        .tempdir()?;
    let dir = staging.path().join(target_dir);
    fs::create_dir_all(&dir)?;
    for source in sources {
        let Some(name) = source.file_name() else {
            continue;
        };
        std::os::unix::fs::symlink(source, dir.join(name))?;
    }
    let top = target_dir.split('/').next().unwrap_or(target_dir);
    let main = main.arg("--").arg(archive).arg(top).cwd(staging.path());
    run_single(bin, main, password.is_some(), controller).await?;
    Ok(())
}

/// Runs `7zz h` on `names` in `dir`, extracting them from `archive` first if given.
#[expect(
    clippy::too_many_arguments,
    reason = "the fields of Operation::Checksum, destructured by its only caller"
)]
async fn checksums(
    bin: &Path,
    method: HashMethod,
    dir: &Path,
    names: &[PathBuf],
    archive: Option<&Path>,
    password: Option<&str>,
    tarball: bool,
    entries: &[String],
    temp_root: &Path,
    controller: &Controller,
) -> Result<Outcome, Error> {
    // Removed when dropped, whatever happens
    let mut staging = None;
    let cwd = match archive {
        Some(archive) => {
            tokio::fs::create_dir_all(temp_root).await?;
            let temp = tempfile::Builder::new()
                .prefix("checksum-")
                .tempdir_in(temp_root)?;
            let (producer, main, progress) =
                extract_invocations(archive, password, tarball, temp.path());
            let (main, _list) = main.paths(entries)?;
            sevenzip::run(
                bin,
                producer,
                main,
                progress,
                password.is_some(),
                controller,
            )
            .await?;
            let cwd = temp.path().join(dir);
            staging = Some(temp);
            cwd
        }
        None => dir.to_path_buf(),
    };

    let main = Invocation::new(["h"])
        .arg(format!("-scrc{}", method.switch()))
        .args(["-bsp2", "-bso1", "-bse2", "-sccUTF-8", "-spd"])
        .cwd(&cwd)
        .arg("--")
        .args(names.iter().map(|n| n.as_os_str().to_os_string()));
    let result = sevenzip::run(bin, None, main, ProgressFrom::Stderr, false, controller).await;
    // The extracted copies are not needed past this point
    drop(staging);
    let stdout = result.map_err(|err| match err {
        Error::Failed(message) if message.contains("E_NOTIMPL") => {
            Error::Failed(fl!("checksum-unsupported", method = method.label()))
        }
        other => other,
    })?;
    let mut report = checksum::parse(&stdout);
    // The same order whatever order this 7-Zip walks folders in
    report.files.sort_by(|a, b| a.name.cmp(&b.name));
    if report.files.is_empty() && report.folders == 0 {
        return Err(Error::Failed(fl!("checksum-nothing")));
    }
    Ok(Outcome {
        path: None,
        checksums: Some(report),
    })
}
