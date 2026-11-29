// SPDX-License-Identifier: GPL-3.0-only

//! Runs the 7-Zip backend against real archives. Skipped when no 7-Zip is installed.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cosmic_archive_utility::archive::{ArchiveFormat, ArchiveTree, CompressionLevel};
use cosmic_archive_utility::checksum::HashMethod;
use cosmic_archive_utility::config::{ExtractLayout, OverwriteMode};
use cosmic_archive_utility::operation::{OpenTarget, Operation};
use cosmic_archive_utility::sevenzip::{self, Controller, Error};

fn bin() -> Option<PathBuf> {
    let bin = sevenzip::find_binary("");
    if bin.is_none() {
        eprintln!("7-Zip not found, skipping");
    }
    bin
}

/// src/a.txt, src/sub/b.md, src/sub/deep/c.bin
fn sample_tree(root: &Path) -> PathBuf {
    let src = root.join("src");
    fs::create_dir_all(src.join("sub/deep")).unwrap();
    fs::write(src.join("a.txt"), "alpha").unwrap();
    fs::write(src.join("sub/b.md"), "# beta").unwrap();
    fs::write(src.join("sub/deep/c.bin"), vec![7u8; 4096]).unwrap();
    src
}

fn create_op(
    output: PathBuf,
    sources: Vec<PathBuf>,
    format: ArchiveFormat,
    password: Option<&str>,
) -> Operation {
    Operation::Create {
        output,
        sources,
        format,
        level: CompressionLevel::Fast,
        password: password.map(String::from),
        encrypt_names: true,
    }
}

fn paths(listing: &cosmic_archive_utility::archive::Listing) -> Vec<String> {
    let mut paths: Vec<String> = listing.entries.iter().map(|e| e.path.clone()).collect();
    paths.sort();
    paths
}

#[tokio::test]
async fn encrypted_7z_round_trip() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = sample_tree(dir.path());
    let archive = dir.path().join("secret.7z");

    create_op(
        archive.clone(),
        vec![src],
        ArchiveFormat::SevenZip,
        Some("hunter2"),
    )
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();

    assert_eq!(
        sevenzip::list(&bin, &archive, None).await.unwrap_err(),
        Error::PasswordRequired
    );
    assert_eq!(
        sevenzip::list(&bin, &archive, Some("nope"))
            .await
            .unwrap_err(),
        Error::WrongPassword
    );
    let listing = sevenzip::list(&bin, &archive, Some("hunter2"))
        .await
        .unwrap();
    assert_eq!(listing.info.kind, "7z");
    assert!(listing.is_writable());
    assert!(paths(&listing).contains(&"src/sub/deep/c.bin".to_string()));
    assert!(
        listing
            .entries
            .iter()
            .filter(|e| !e.is_dir)
            .all(|e| e.encrypted)
    );

    // Extracting without the password asks for one
    let out = dir.path().join("out");
    let extract = Operation::Extract {
        archive: archive.clone(),
        password: None,
        tarball: false,
        entries: Vec::new(),
        strip_prefix: String::new(),
        dest: out.clone(),
        layout: ExtractLayout::Smart,
        overwrite: OverwriteMode::Rename,
    };
    let err = extract
        .clone()
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap_err();
    assert_eq!(err, Error::PasswordRequired);
    let controller = Controller::default();
    let outcome = extract
        .with_password("hunter2".into())
        .perform(bin.clone(), controller.clone())
        .await
        .unwrap();
    // Smart layout: a single top-level folder lands directly in the destination
    assert_eq!(outcome.path.unwrap(), out.join("src"));
    assert_eq!(
        fs::read_to_string(out.join("src/sub/b.md")).unwrap(),
        "# beta"
    );
    assert!((controller.progress() - 1.0).abs() < f32::EPSILON);
    // No staging folders left behind
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
}

#[tokio::test]
async fn zip_edit_operations() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = sample_tree(dir.path());
    let archive = dir.path().join("edit.zip");
    create_op(archive.clone(), vec![src.clone()], ArchiveFormat::Zip, None)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();

    // Add a file into a sub folder
    let extra = dir.path().join("extra.txt");
    fs::write(&extra, "gamma").unwrap();
    Operation::Add {
        archive: archive.clone(),
        password: None,
        sources: vec![extra],
        target_dir: "src/sub/deep".into(),
    }
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    let listing = sevenzip::list(&bin, &archive, None).await.unwrap();
    assert!(paths(&listing).contains(&"src/sub/deep/extra.txt".to_string()));

    // Rename a folder
    let tree = ArchiveTree::new(&listing.entries);
    let pairs = tree.rename_pairs(&listing.entries, "src/sub", "src/moved");
    Operation::Rename {
        archive: archive.clone(),
        password: None,
        pairs,
    }
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    let listing = sevenzip::list(&bin, &archive, None).await.unwrap();
    let all = paths(&listing);
    assert!(
        all.contains(&"src/moved/deep/extra.txt".to_string()),
        "{all:?}"
    );
    assert!(!all.iter().any(|p| p.starts_with("src/sub")), "{all:?}");

    // Delete it again
    let tree = ArchiveTree::new(&listing.entries);
    Operation::Delete {
        archive: archive.clone(),
        password: None,
        entries: tree.command_paths(&listing.entries, "src/moved"),
    }
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    let listing = sevenzip::list(&bin, &archive, None).await.unwrap();
    assert_eq!(paths(&listing), vec!["src", "src/a.txt"]);

    Operation::Test {
        archive,
        password: None,
    }
    .perform(bin, Controller::default())
    .await
    .unwrap();
}

#[tokio::test]
async fn tarball_listing_and_selection() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = sample_tree(dir.path());
    let archive = dir.path().join("bundle.tar.gz");
    create_op(archive.clone(), vec![src], ArchiveFormat::TarGz, None)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();

    let listing = sevenzip::list(&bin, &archive, None).await.unwrap();
    assert_eq!(listing.info.compressed_tarball.as_deref(), Some("gzip"));
    assert!(!listing.is_writable());
    assert!(paths(&listing).contains(&"src/sub/deep/c.bin".to_string()));

    // Extract two items from a sub folder: they land directly in the destination
    let tree = ArchiveTree::new(&listing.entries);
    let mut entries = tree.command_paths(&listing.entries, "src/sub/b.md");
    entries.extend(tree.command_paths(&listing.entries, "src/sub/deep"));
    let out = dir.path().join("picked");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("b.md"), "already here").unwrap();
    Operation::Extract {
        archive: archive.clone(),
        password: None,
        tarball: true,
        entries,
        strip_prefix: "src/sub".into(),
        dest: out.clone(),
        layout: ExtractLayout::Smart,
        overwrite: OverwriteMode::Rename,
    }
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    assert_eq!(
        fs::read_to_string(out.join("b.md")).unwrap(),
        "already here"
    );
    assert_eq!(fs::read_to_string(out.join("b (1).md")).unwrap(), "# beta");
    assert_eq!(fs::read(out.join("deep/c.bin")).unwrap().len(), 4096);
    assert!(!out.join("src").exists());

    // Open one file
    let temp = tempfile::tempdir().unwrap();
    let entry = listing
        .entries
        .iter()
        .find(|e| e.path == "src/a.txt")
        .unwrap();
    let outcome = Operation::Open {
        archive,
        password: None,
        tarball: true,
        entries: vec![entry.raw_path.clone()],
        path: entry.path.clone(),
        temp_root: temp.path().to_path_buf(),
        target: OpenTarget::DefaultApp,
    }
    .perform(bin, Controller::default())
    .await
    .unwrap();
    assert_eq!(fs::read_to_string(outcome.path.unwrap()).unwrap(), "alpha");
}

#[tokio::test]
async fn folder_layout_and_overwrite() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("one.txt");
    let b = dir.path().join("two.txt");
    fs::write(&a, "1").unwrap();
    fs::write(&b, "2").unwrap();
    let archive = dir.path().join("pair.7z");
    create_op(archive.clone(), vec![a, b], ArchiveFormat::SevenZip, None)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();

    let out = dir.path().join("dest");
    let extract = |overwrite| Operation::Extract {
        archive: archive.clone(),
        password: None,
        tarball: false,
        entries: Vec::new(),
        strip_prefix: String::new(),
        dest: out.clone(),
        layout: ExtractLayout::Smart,
        overwrite,
    };
    // Two top-level items: a folder named after the archive
    let first = extract(OverwriteMode::Rename)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();
    assert_eq!(first.path.unwrap(), out.join("pair"));
    let second = extract(OverwriteMode::Rename)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();
    assert_eq!(second.path.unwrap(), out.join("pair (1)"));
    // Replace merges into the existing folder
    fs::write(out.join("pair/one.txt"), "changed").unwrap();
    let third = extract(OverwriteMode::Overwrite)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();
    assert_eq!(third.path.unwrap(), out.join("pair"));
    assert_eq!(fs::read_to_string(out.join("pair/one.txt")).unwrap(), "1");
    // Skip keeps it
    fs::write(out.join("pair/one.txt"), "kept").unwrap();
    extract(OverwriteMode::Skip)
        .perform(bin, Controller::default())
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(out.join("pair/one.txt")).unwrap(),
        "kept"
    );
    assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
}

#[tokio::test]
async fn implicit_folders_and_many_paths() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    // 300 files so the list file path is used, stored without folder entries
    let src = dir.path().join("many");
    fs::create_dir_all(src.join("inner")).unwrap();
    for i in 0..300 {
        fs::write(src.join(format!("inner/file-{i}.txt")), format!("{i}")).unwrap();
    }
    let archive = dir.path().join("many.zip");
    let status = std::process::Command::new(&bin)
        .args(["a", "-tzip", "-bso0", "-bsp0", "-r"])
        .arg(&archive)
        .arg("inner/*.txt")
        .current_dir(&src)
        .status()
        .unwrap();
    assert!(status.success());

    let listing = sevenzip::list(&bin, &archive, None).await.unwrap();
    assert!(
        listing.entries.iter().all(|e| !e.is_dir),
        "no folder entries expected"
    );
    let tree = ArchiveTree::new(&listing.entries);
    assert!(tree.is_dir("inner"));
    let entries = tree.command_paths(&listing.entries, "inner");
    assert_eq!(entries.len(), 300);

    let out = dir.path().join("out");
    Operation::Extract {
        archive: archive.clone(),
        password: None,
        tarball: false,
        entries: entries.clone(),
        strip_prefix: String::new(),
        dest: out.clone(),
        layout: ExtractLayout::Smart,
        overwrite: OverwriteMode::Rename,
    }
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    assert_eq!(fs::read_dir(out.join("inner")).unwrap().count(), 300);

    Operation::Delete {
        archive: archive.clone(),
        password: None,
        entries: entries[..250].to_vec(),
    }
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    let listing = sevenzip::list(&bin, &archive, None).await.unwrap();
    assert_eq!(listing.entries.len(), 50);
}

#[tokio::test]
async fn cancel_removes_partial_archive() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.bin");
    // Random data compresses slowly at the highest level
    let data: Vec<u8> = (0..64u32 * 1024 * 1024)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    fs::write(&big, data).unwrap();
    let output = dir.path().join("big.7z");
    let controller = Controller::default();
    let op = Operation::Create {
        output: output.clone(),
        sources: vec![big],
        format: ArchiveFormat::SevenZip,
        level: CompressionLevel::Ultra,
        password: None,
        encrypt_names: false,
    };
    let task = tokio::spawn(op.perform(bin, controller.clone()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    controller.cancel();
    let result = task.await.unwrap();
    assert_eq!(result.unwrap_err(), Error::Cancelled);
    assert!(!output.exists());
}

#[tokio::test]
async fn reports_broken_archives() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake.zip");
    fs::write(&fake, "this is not an archive").unwrap();
    match sevenzip::list(&bin, &fake, None).await {
        Err(Error::Failed(message)) => assert!(!message.is_empty()),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn nested_split_encrypted_archive() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();

    // An encrypted 7z split into volumes...
    let inner_src = dir.path().join("secret.bin");
    let data: Vec<u8> = (0..90_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8)
        .collect();
    fs::write(&inner_src, &data).unwrap();
    let pack = dir.path().join("pack");
    fs::create_dir_all(&pack).unwrap();
    let status = std::process::Command::new(&bin)
        .args([
            "a", "-t7z", "-mx0", "-pinner", "-mhe=on", "-v32k", "-bso0", "-bsp0",
        ])
        .arg(pack.join("inner.7z"))
        .arg(&inner_src)
        .status()
        .unwrap();
    assert!(status.success());
    let volumes = fs::read_dir(&pack).unwrap().count();
    assert!(volumes >= 3, "expected several volumes, got {volumes}");

    // ...stored in an outer archive
    let outer = dir.path().join("outer.zip");
    create_op(outer.clone(), vec![pack], ArchiveFormat::Zip, None)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();

    let listing = sevenzip::list(&bin, &outer, None).await.unwrap();
    let tree = ArchiveTree::new(&listing.entries);
    let siblings: Vec<String> = tree
        .get("pack")
        .unwrap()
        .files
        .iter()
        .map(|&i| cosmic_archive_utility::archive::file_name(&listing.entries[i].path).to_string())
        .collect();
    // Clicking any volume opens the set from its first volume
    let (opener, members) =
        cosmic_archive_utility::archive::volume_set(&siblings, "inner.7z.002").unwrap();
    assert_eq!(opener, "inner.7z.001");
    assert_eq!(members.len(), volumes);

    let temp = tempfile::tempdir().unwrap();
    let outcome = Operation::Open {
        archive: outer,
        password: None,
        tarball: false,
        entries: members.iter().map(|m| format!("pack/{m}")).collect(),
        path: format!("pack/{opener}"),
        temp_root: temp.path().to_path_buf(),
        target: OpenTarget::DefaultApp,
    }
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    let inner = outcome.path.unwrap();

    // The inner archive is locked, and opens with its own password
    assert_eq!(
        sevenzip::list(&bin, &inner, None).await.unwrap_err(),
        Error::PasswordRequired
    );
    let inner_listing = sevenzip::list(&bin, &inner, Some("inner")).await.unwrap();
    assert_eq!(inner_listing.info.volumes, Some(volumes as u64));
    assert_eq!(inner_listing.entries[0].path, "secret.bin");
    assert_eq!(inner_listing.entries[0].size, 90_000);
}

const ALPHA_SHA256: &str = "8ed3f6ad685b959ead7022518e1af76cd816f8e8ec7ccdda1ed4018e8f2223f8";
const BETA_SHA256: &str = "88cca27a433ef8c54280a9885bc591b617bbe42ee7a83f1c48f108172000ae33";

fn checksum_op(method: HashMethod, dir: &Path, names: &[&str]) -> Operation {
    Operation::Checksum {
        method,
        dir: dir.to_path_buf(),
        names: names.iter().map(PathBuf::from).collect(),
        archive: None,
        password: None,
        tarball: false,
        entries: Vec::new(),
        temp_root: PathBuf::new(),
    }
}

#[tokio::test]
async fn checksums_of_files_and_entries() {
    let Some(bin) = bin() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = sample_tree(dir.path());

    // One file on disk
    let outcome = checksum_op(HashMethod::Sha256, &src, &["a.txt"])
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();
    let report = outcome.checksums.unwrap();
    assert_eq!(report.methods, ["SHA256"]);
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].name, "a.txt");
    assert_eq!(report.files[0].values, [ALPHA_SHA256]);
    assert!(!report.has_totals());

    // A file and a folder, every method this 7-Zip has
    let outcome = checksum_op(HashMethod::All, &src, &["a.txt", "sub"])
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();
    let report = outcome.checksums.unwrap();
    assert!(report.methods.len() >= 5, "{:?}", report.methods);
    // 7-Zip versions walk folders in different orders
    let mut names: Vec<&str> = report.files.iter().map(|f| f.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["a.txt", "sub/b.md", "sub/deep/c.bin"]);
    assert!(report.has_totals());
    assert_eq!(report.folders, 2);

    // An entry of an encrypted archive, extracted to a private folder first
    let archive = dir.path().join("secret.7z");
    create_op(
        archive.clone(),
        vec![src.clone()],
        ArchiveFormat::SevenZip,
        Some("pw"),
    )
    .perform(bin.clone(), Controller::default())
    .await
    .unwrap();
    let temp_root = dir.path().join("temp");
    let entry_op = |password: Option<&str>| Operation::Checksum {
        method: HashMethod::Sha256,
        dir: PathBuf::from("src/sub"),
        names: vec![PathBuf::from("b.md")],
        archive: Some(archive.clone()),
        password: password.map(String::from),
        tarball: false,
        entries: vec!["src/sub/b.md".to_string()],
        temp_root: temp_root.clone(),
    };
    let err = entry_op(None)
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::PasswordRequired), "{err:?}");
    let outcome = entry_op(Some("pw"))
        .perform(bin.clone(), Controller::default())
        .await
        .unwrap();
    let report = outcome.checksums.unwrap();
    assert_eq!(report.files[0].name, "b.md");
    assert_eq!(report.files[0].values, [BETA_SHA256]);
    // The extracted copy is gone
    assert_eq!(fs::read_dir(&temp_root).unwrap().count(), 0);
}
