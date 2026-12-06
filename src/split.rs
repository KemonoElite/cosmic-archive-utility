// SPDX-License-Identifier: GPL-3.0-only

//! 7-Zip's Split File and Combine Files: a file cut into `name.001`, `name.002`, …
//! of a fixed size, and those pieces joined back. Plain bytes, not an archive, so
//! 7-Zip's command line has no command for it; 7-Zip File Manager does it itself.

use std::path::{Path, PathBuf};

use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::sevenzip::{Controller, Error};

/// Volume sizes offered in the dialog, as 7-Zip lists them.
pub const PRESETS: [&str; 9] = [
    "10M",
    "100M",
    "1000M",
    "650M - CD",
    "700M - CD",
    "4092M - FAT",
    "4480M - DVD",
    "8128M - DVD DL",
    "23040M - BD",
];

const BUFFER_SIZE: usize = 1024 * 1024;

/// Reads a size the way 7-Zip does: a number with an optional `B`, `K`, `M`, `G`
/// or `T` (powers of 1024). Text after a space, like "- CD", is a note.
pub fn parse_size(text: &str) -> Option<u64> {
    let token = text.split_whitespace().next()?;
    let digits = token.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &token[digits.len()..];
    let number: u64 = digits.parse().ok()?;
    let shift = match suffix.to_ascii_lowercase().as_str() {
        "" | "b" => 0,
        "k" => 10,
        "m" => 20,
        "g" => 30,
        "t" => 40,
        _ => return None,
    };
    number.checked_mul(1 << shift).filter(|&size| size > 0)
}

/// A volume size in the units 7-Zip's sizes use (powers of 1024): "10 MiB".
pub fn format_volume(size: u64) -> String {
    for (shift, unit) in [(40, "TiB"), (30, "GiB"), (20, "MiB"), (10, "KiB")] {
        if size >= 1 << shift && size.is_multiple_of(1 << shift) {
            return format!("{} {unit}", size >> shift);
        }
    }
    if size >= 1 << 20 {
        format!("{:.1} MiB", size as f64 / f64::from(1 << 20))
    } else {
        format!("{size} B")
    }
}

/// `name.001` for the first piece. Past 999 the number grows, as in 7-Zip.
pub fn volume_path(dir: &Path, name: &str, index: usize) -> PathBuf {
    dir.join(format!("{name}.{index:03}"))
}

/// The name a split file had, if `path` is the first of its pieces (`name.001`).
pub fn combined_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(".001")?;
    (!stem.is_empty()).then(|| stem.to_string())
}

/// `name.001` and the pieces that follow it, in order, until one is missing.
pub fn parts(first: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (first.parent(), combined_name(first)) else {
        return Vec::new();
    };
    (1..)
        .map(|index| volume_path(dir, &name, index))
        .take_while(|path| path.is_file())
        .collect()
}

/// Cuts `source` into pieces of `volume_size` bytes in `dest_dir`. Returns the first.
/// Cancelling or failing removes the pieces written so far.
///
/// # Errors
///
/// [`Error::Failed`] when a piece already exists or `source` shrank while being
/// read, [`Error::Cancelled`], or [`Error::Io`].
pub async fn split(
    source: &Path,
    dest_dir: &Path,
    volume_size: u64,
    controller: &Controller,
) -> Result<PathBuf, Error> {
    let name = crate::folder::file_name_lossy(source);
    if name.is_empty() {
        return Err(Error::Failed(source.display().to_string()));
    }
    let total = fs::metadata(source).await?.len();
    let count = total.div_ceil(volume_size).max(1) as usize;
    // Never overwrite pieces of an earlier split
    for index in 1..=count {
        let path = volume_path(dest_dir, &name, index);
        if fs::symlink_metadata(&path).await.is_ok() {
            return Err(Error::Failed(crate::fl!(
                "split-exists",
                name = path.display().to_string()
            )));
        }
    }
    fs::create_dir_all(dest_dir).await?;

    let mut written = Vec::with_capacity(count);
    let result = async {
        let mut input = File::open(source).await?;
        let mut buffer = vec![0; BUFFER_SIZE];
        let mut done = 0u64;
        for index in 1..=count {
            let path = volume_path(dest_dir, &name, index);
            controller.set_current(&path.file_name().unwrap_or_default().to_string_lossy());
            let mut output = File::create_new(&path).await?;
            written.push(path);
            let mut left = volume_size.min(total - done);
            while left > 0 {
                if controller.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let want = buffer.len().min(left as usize);
                let read = input.read(&mut buffer[..want]).await?;
                if read == 0 {
                    // The file got shorter while it was being split
                    return Err(Error::Failed(crate::fl!(
                        "split-changed",
                        name = name.clone()
                    )));
                }
                output.write_all(&buffer[..read]).await?;
                left -= read as u64;
                done += read as u64;
                controller.set_progress(done as f32 / total.max(1) as f32);
            }
            output.flush().await?;
        }
        Ok(())
    }
    .await;

    if let Err(err) = result {
        for path in &written {
            let _ = fs::remove_file(path).await;
        }
        return Err(err);
    }
    Ok(volume_path(dest_dir, &name, 1))
}

/// Joins the pieces that start with `first` into one file in `dest_dir`, named as
/// before the split (or with a number added if that name is taken). Returns it.
///
/// # Errors
///
/// [`Error::Failed`] when `first` is not a `.001` piece, [`Error::Cancelled`], or
/// [`Error::Io`]. Nothing is left in `dest_dir` on failure.
pub async fn combine(
    first: &Path,
    dest_dir: &Path,
    controller: &Controller,
) -> Result<PathBuf, Error> {
    let name =
        combined_name(first).ok_or_else(|| Error::Failed(crate::fl!("combine-not-first")))?;
    let parts = parts(first);
    if parts.is_empty() {
        return Err(Error::Failed(crate::fl!("combine-not-first")));
    }
    let mut total = 0;
    for part in &parts {
        total += fs::metadata(part).await?.len();
    }
    fs::create_dir_all(dest_dir).await?;

    // Written next to the result and renamed when complete, so a cancelled or
    // failed combine leaves no half file behind
    let temp = tempfile::Builder::new()
        .prefix(".archive-utility-combine-")
        .tempfile_in(dest_dir)?;
    async {
        let mut output = File::from_std(temp.reopen()?);
        let mut buffer = vec![0; BUFFER_SIZE];
        let mut done = 0u64;
        for part in &parts {
            controller.set_current(&part.file_name().unwrap_or_default().to_string_lossy());
            let mut input = File::open(part).await?;
            loop {
                if controller.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let read = input.read(&mut buffer).await?;
                if read == 0 {
                    break;
                }
                output.write_all(&buffer[..read]).await?;
                done += read as u64;
                controller.set_progress(done as f32 / total.max(1) as f32);
            }
        }
        output.flush().await?;
        output.sync_all().await?;
        Ok::<(), Error>(())
    }
    .await?;

    // The temporary file is private; the result gets the pieces' permissions
    let permissions = fs::metadata(first).await?.permissions();
    fs::set_permissions(temp.path(), permissions).await?;
    let output = crate::archive::unique_path(&dest_dir.join(&name));
    temp.persist(&output)
        .map_err(|err| Error::Io(err.error.to_string()))?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("10M"), Some(10 << 20));
        assert_eq!(parse_size("650M - CD"), Some(650 << 20));
        assert_eq!(parse_size("4092m"), Some(4092 << 20));
        assert_eq!(parse_size("2g"), Some(2 << 30));
        assert_eq!(parse_size("1000"), Some(1000));
        assert_eq!(parse_size("512b"), Some(512));
        assert_eq!(parse_size("64K"), Some(64 << 10));
        assert_eq!(parse_size("0"), None);
        assert_eq!(parse_size("ten"), None);
        assert_eq!(parse_size("5X"), None);
        assert_eq!(parse_size(""), None);
        assert_eq!(format_volume(10 << 20), "10 MiB");
        assert_eq!(format_volume(4092 << 20), "4092 MiB");
        assert_eq!(format_volume(2 << 30), "2 GiB");
        assert_eq!(format_volume(1000), "1000 B");
    }

    #[test]
    fn names() {
        let dir = Path::new("/tmp");
        assert_eq!(volume_path(dir, "a.zip", 1), Path::new("/tmp/a.zip.001"));
        assert_eq!(
            volume_path(dir, "a.zip", 1000),
            Path::new("/tmp/a.zip.1000")
        );
        assert_eq!(
            combined_name(Path::new("/x/a.zip.001")).as_deref(),
            Some("a.zip")
        );
        assert_eq!(combined_name(Path::new("/x/a.zip.002")), None);
        assert_eq!(combined_name(Path::new("/x/.001")), None);
    }

    #[tokio::test]
    async fn split_and_combine() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("data.bin");
        let data: Vec<u8> = (0..2_500_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&source, &data).unwrap();

        // 1 MiB pieces: two full and one with the rest
        let out = dir.path().join("pieces");
        let controller = Controller::default();
        let first = split(&source, &out, 1 << 20, &controller).await.unwrap();
        assert_eq!(first, out.join("data.bin.001"));
        let found = parts(&first);
        assert_eq!(found.len(), 3);
        let sizes: Vec<u64> = found
            .iter()
            .map(|p| std::fs::metadata(p).unwrap().len())
            .collect();
        assert_eq!(sizes, [1 << 20, 1 << 20, 2_500_000 - 2 * (1 << 20)]);
        assert!((controller.progress() - 1.0).abs() < f32::EPSILON);

        // Splitting again would overwrite the pieces
        let err = split(&source, &out, 1 << 20, &Controller::default())
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Failed(_)), "{err:?}");

        // Joined back next to the original, which keeps its name
        let combined = combine(&first, dir.path(), &Controller::default())
            .await
            .unwrap();
        assert_eq!(combined, dir.path().join("data (1).bin"));
        assert_eq!(std::fs::read(&combined).unwrap(), data);
        assert_eq!(
            std::fs::metadata(&combined).unwrap().permissions(),
            std::fs::metadata(&first).unwrap().permissions()
        );
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".archive-utility")
            })
            .collect();
        assert!(leftovers.is_empty());
    }

    #[tokio::test]
    async fn cancelled_split_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("big.bin");
        std::fs::write(&source, vec![7u8; 3 << 20]).unwrap();
        let controller = Controller::default();
        controller.cancel();
        let err = split(&source, dir.path(), 1 << 20, &controller)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Cancelled));
        assert!(!dir.path().join("big.bin.001").exists());
    }
}
