// SPDX-License-Identifier: GPL-3.0-only

//! Async wrapper around the 7-Zip command line program (`7zz`).
//!
//! Every call runs 7-Zip with stdin closed so it can never block on a prompt.
//! Progress (`-bsp`) is parsed from the stream it is redirected to, and a
//! [`Controller`] can cancel a running call by killing the processes.

use std::ffi::OsString;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::Notify;

use crate::archive::{Entry, Listing, normalize_path};

/// Environment variable that points at a specific 7-Zip binary.
pub const ENV_BINARY: &str = "ARCHIVE_UTILITY_7ZZ";

/// More paths than this are passed in a list file instead of on the command line.
const MAX_ARG_PATHS: usize = 200;

/// Exit code for "user break". With stdin closed it only happens when 7-Zip tried
/// to prompt for a password.
const EXIT_USER_BREAK: i32 = 255;

/// Finds the 7-Zip binary: the configured one, `$ARCHIVE_UTILITY_7ZZ`, the path baked
/// in at build time, then `7zz` and `7z` from `$PATH`.
pub fn find_binary(configured: &str) -> Option<PathBuf> {
    let runtime_env = std::env::var(ENV_BINARY).unwrap_or_default();
    let candidates = [
        configured,
        runtime_env.as_str(),
        option_env!("ARCHIVE_UTILITY_7ZZ").unwrap_or_default(),
        "7zz",
        "7z",
    ];
    candidates
        .into_iter()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .find_map(|c| which::which(c).ok())
}

/// The first line of 7-Zip's banner, such as `7-Zip (z) 24.09 (x64)`.
pub async fn version(bin: &Path) -> Option<String> {
    let output = Command::new(bin)
        .arg("i")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("7-Zip"))
        .map(|line| match line.split_once(':') {
            Some((name, _copyright)) => name.trim().to_string(),
            None => line.to_string(),
        })
}

/// Why a 7-Zip call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// No 7-Zip binary could be found.
    NotFound,
    /// The archive or some of its files are encrypted and no password was given.
    PasswordRequired,
    /// The password that was given is wrong.
    WrongPassword,
    /// The operation was cancelled by the user.
    Cancelled,
    /// 7-Zip could not be started or a file operation failed.
    Io(String),
    /// 7-Zip reported an error.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "7-Zip (7zz) was not found"),
            Self::PasswordRequired => write!(f, "a password is required"),
            Self::WrongPassword => write!(f, "wrong password"),
            Self::Cancelled => write!(f, "cancelled"),
            Self::Io(err) | Self::Failed(err) => write!(f, "{err}"),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// Shared state of a running operation: progress, current file and cancellation.
#[derive(Clone, Debug, Default)]
pub struct Controller {
    inner: Arc<ControllerInner>,
}

#[derive(Debug, Default)]
struct ControllerInner {
    cancelled: AtomicBool,
    /// Progress in hundredths of a percent.
    progress: AtomicU32,
    current: Mutex<String>,
    notify: Notify,
}

impl Controller {
    /// Asks the running call to stop. 7-Zip is killed and the call returns
    /// [`Error::Cancelled`].
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        self.inner.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    /// Resolves once [`Controller::cancel`] has been called.
    pub async fn cancelled(&self) {
        loop {
            let notified = self.inner.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }

    /// Progress from 0.0 to 1.0.
    pub fn progress(&self) -> f32 {
        self.inner.progress.load(Ordering::Relaxed) as f32 / 10_000.0
    }

    /// Sets the progress, clamped to 0.0..=1.0.
    pub fn set_progress(&self, progress: f32) {
        let value = (progress.clamp(0.0, 1.0) * 10_000.0) as u32;
        self.inner.progress.store(value, Ordering::Relaxed);
    }

    /// The file 7-Zip is working on, if it said.
    pub fn current(&self) -> String {
        self.inner
            .current
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    pub(crate) fn set_current(&self, current: &str) {
        if let Ok(mut c) = self.inner.current.lock() {
            current.clone_into(&mut c);
        }
    }
}

/// One 7-Zip process to run.
#[derive(Clone, Debug, Default)]
pub struct Invocation {
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
}

impl Invocation {
    /// A process with `args` and no working directory of its own.
    pub fn new<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self {
            args: args.into_iter().map(Into::into).collect(),
            cwd: None,
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Adds archive item paths, through a list file when there are many.
    ///
    /// Must come after the archive name. The returned file has to stay alive until
    /// the process has finished.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if the list file could not be written.
    pub fn paths(
        mut self,
        paths: &[String],
    ) -> Result<(Self, Option<tempfile::NamedTempFile>), Error> {
        if paths.len() <= MAX_ARG_PATHS {
            self.args.extend(paths.iter().map(OsString::from));
            return Ok((self, None));
        }
        let mut list = tempfile::Builder::new()
            .prefix("archive-utility-list-")
            .tempfile()?;
        for path in paths {
            writeln!(list, "{path}")?;
        }
        list.flush()?;
        // After `--` a list file would be taken as a file name, so drop the marker.
        // Archive paths are absolute, they can not be mistaken for switches.
        self.args.retain(|arg| arg != "--");
        self.args.insert(1, "-scsUTF-8".into());
        let mut list_arg = OsString::from("@");
        list_arg.push(list.path());
        self.args.push(list_arg);
        Ok((self, Some(list)))
    }
}

/// The `-p` switch. Read commands always get one, so 7-Zip never prompts.
pub fn password_arg(password: Option<&str>) -> OsString {
    let mut arg = OsString::from("-p");
    if let Some(password) = password {
        arg.push(password);
    }
    arg
}

/// The `-p` switch only when a password is known, for commands that change an archive.
pub fn known_password_arg(password: Option<&str>) -> Option<OsString> {
    password.map(|password| password_arg(Some(password)))
}

/// Parses 7-Zip progress tokens such as `42% 7 + docs/report.pdf`.
fn parse_progress(token: &str, controller: &Controller) {
    let token = token.trim();
    let Some((percent, rest)) = token.split_once('%') else {
        return;
    };
    let Ok(percent) = percent.trim().parse::<u32>() else {
        return;
    };
    controller.set_progress(percent as f32 / 100.0);

    // Skip the file counter and the operation symbol
    let rest = rest.trim_start();
    let rest = rest
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start();
    let mut chars = rest.chars();
    let name = match (chars.next(), chars.next()) {
        (Some(op), Some(' ')) if "+-=UTRDA.".contains(op) => chars.as_str(),
        _ => rest,
    };
    if !name.is_empty() {
        controller.set_current(name.trim());
    }
}

/// Reads a stream to the end, feeding progress tokens to `controller`.
async fn read_stream(mut reader: impl AsyncRead + Unpin, controller: Option<Controller>) -> String {
    let mut all = Vec::new();
    let mut token = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        all.extend_from_slice(&chunk[..count]);
        if let Some(controller) = &controller {
            for &byte in &chunk[..count] {
                if matches!(byte, b'\x08' | b'\r' | b'\n') {
                    if !token.is_empty() {
                        parse_progress(&String::from_utf8_lossy(&token), controller);
                        token.clear();
                    }
                } else {
                    token.push(byte);
                }
            }
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// Turns 7-Zip's stderr into a readable message without progress noise.
fn clean_message(stderr: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in stderr.split(['\n', '\r']) {
        // Progress output is erased with backspaces, keep what follows the last one
        let line = line.rsplit('\x08').next().unwrap_or("").trim();
        let is_progress = line.ends_with('%')
            || (line.chars().next().is_some_and(|c| c.is_ascii_digit()) && line.contains('%'));
        if line.is_empty() || is_progress {
            continue;
        }
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// Turns a failed run into an [`Error`] from its stderr and exit code.
fn classify(stderr: &str, code: Option<i32>, had_password: bool) -> Error {
    let lower = stderr.to_ascii_lowercase();
    let password_problem = lower.contains("wrong password")
        || lower.contains("cannot open encrypted archive")
        || lower.contains("can not open encrypted archive");
    if password_problem {
        return if had_password {
            Error::WrongPassword
        } else {
            Error::PasswordRequired
        };
    }
    if code == Some(EXIT_USER_BREAK) && !had_password {
        return Error::PasswordRequired;
    }
    let message = clean_message(stderr);
    if message.is_empty() {
        Error::Failed(match code {
            Some(code) => format!("7-Zip exited with code {code}"),
            None => "7-Zip was terminated".to_string(),
        })
    } else {
        Error::Failed(message)
    }
}

fn command(bin: &Path, invocation: &Invocation) -> Command {
    let mut command = Command::new(bin);
    command
        .args(&invocation.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = &invocation.cwd {
        command.current_dir(cwd);
    }
    command
}

/// Where progress output is read from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgressFrom {
    /// Progress is not reported.
    None,
    /// The main process prints progress on stdout (`-bsp1`).
    Stdout,
    /// The producer of a pipe prints progress on stderr (`-bsp2`).
    ProducerStderr,
    /// The main process prints progress on stderr (`-bsp2`), its results on stdout.
    Stderr,
}

/// Runs 7-Zip, optionally with `producer`'s stdout piped into its stdin.
///
/// Returns the main process' stdout. Exit code 1 is a warning and counts as success.
///
/// # Errors
///
/// - [`Error::Cancelled`] when `controller` was cancelled; both processes are killed.
/// - [`Error::PasswordRequired`] or [`Error::WrongPassword`] for encrypted content.
/// - [`Error::Io`] when a process could not be started.
/// - [`Error::Failed`] with 7-Zip's message for anything else.
pub async fn run(
    bin: &Path,
    producer: Option<Invocation>,
    main: Invocation,
    progress: ProgressFrom,
    had_password: bool,
    controller: &Controller,
) -> Result<String, Error> {
    log::debug!("7-Zip: producer {producer:?}, main {main:?}");

    let mut main_command = command(bin, &main);
    let mut producer_child = None;
    let mut producer_stderr = None;
    if let Some(producer) = &producer {
        let mut child = command(bin, producer).spawn()?;
        let stdout: Stdio = child
            .stdout
            .take()
            .ok_or_else(|| Error::Io("no stdout".into()))?
            .try_into()?;
        main_command.stdin(stdout);
        let stderr = child.stderr.take();
        let progress_controller =
            (progress == ProgressFrom::ProducerStderr).then(|| controller.clone());
        producer_stderr =
            stderr.map(|stderr| tokio::spawn(read_stream(stderr, progress_controller)));
        producer_child = Some(child);
    }

    let mut child = main_command.spawn()?;
    let stdout_task = child.stdout.take().map(|stdout| {
        let progress_controller = (progress == ProgressFrom::Stdout).then(|| controller.clone());
        tokio::spawn(read_stream(stdout, progress_controller))
    });
    let stderr_task = child.stderr.take().map(|stderr| {
        let progress_controller = (progress == ProgressFrom::Stderr).then(|| controller.clone());
        tokio::spawn(read_stream(stderr, progress_controller))
    });

    let status = tokio::select! {
        status = child.wait() => status?,
        () = controller.cancelled() => {
            let _ = child.kill().await;
            if let Some(producer) = &mut producer_child {
                let _ = producer.kill().await;
            }
            return Err(Error::Cancelled);
        }
    };

    let producer_status = match &mut producer_child {
        Some(producer) => Some(producer.wait().await?),
        None => None,
    };

    let stdout = match stdout_task {
        Some(task) => task.await.unwrap_or_default(),
        None => String::new(),
    };
    let mut stderr = match stderr_task {
        Some(task) => task.await.unwrap_or_default(),
        None => String::new(),
    };
    if let Some(task) = producer_stderr {
        let producer_err = task.await.unwrap_or_default();
        if !producer_err.trim().is_empty() {
            stderr = format!("{producer_err}\n{stderr}");
        }
    }

    let ok = |code: Option<i32>| matches!(code, Some(0 | 1));
    // A producer killed by a signal has no exit code, as with SIGPIPE once the main
    // process stopped reading: then the main process' status decides
    if let Some(code) = producer_status.and_then(|status| status.code())
        && !ok(Some(code))
    {
        return Err(classify(&stderr, Some(code), had_password));
    }
    if !ok(status.code()) {
        return Err(classify(&stderr, status.code(), had_password));
    }

    controller.set_progress(1.0);
    Ok(stdout)
}

/// Is `kind` a single-file compression stream that may hold a tar?
fn is_stream_format(kind: &str) -> bool {
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "gzip" | "bzip2" | "xz" | "lzma" | "zstd" | "z" | "lz" | "lz4" | "brotli"
    )
}

/// Lists an archive. A tar inside a compression stream is listed through a pipe,
/// so `.tar.gz` and friends show their real contents.
///
/// # Errors
///
/// See [`run`].
pub async fn list(bin: &Path, archive: &Path, password: Option<&str>) -> Result<Listing, Error> {
    let controller = Controller::default();
    let main = Invocation::new(["l", "-slt", "-sccUTF-8"])
        .arg(password_arg(password))
        .arg("--")
        .arg(archive);
    let output = run(
        bin,
        None,
        main,
        ProgressFrom::None,
        password.is_some(),
        &controller,
    )
    .await?;
    let outer = parse_listing(&output);

    if is_stream_format(&outer.info.kind)
        && outer.entries.len() == 1
        && outer.entries[0].path.to_ascii_lowercase().ends_with(".tar")
    {
        let mut inner = list_tarball(bin, archive, password).await?;
        inner.info.compressed_tarball = Some(outer.info.kind.clone());
        inner.info.physical_size = outer.info.physical_size;
        return Ok(inner);
    }
    Ok(outer)
}

async fn list_tarball(
    bin: &Path,
    archive: &Path,
    password: Option<&str>,
) -> Result<Listing, Error> {
    let controller = Controller::default();
    let producer = tarball_producer(archive, password, false);
    let main = Invocation::new(["l", "-slt", "-sccUTF-8", "-si", "-ttar"]);
    let output = run(
        bin,
        Some(producer),
        main,
        ProgressFrom::None,
        password.is_some(),
        &controller,
    )
    .await?;
    let mut listing = parse_listing(&output);
    listing.info.kind = "tar".to_string();
    Ok(listing)
}

/// Checks `password` by testing one encrypted `entry` of the archive.
///
/// # Errors
///
/// [`Error::WrongPassword`] when the password does not open `entry`, otherwise see
/// [`run`].
pub async fn check_password(
    bin: &Path,
    archive: &Path,
    password: &str,
    entry: &str,
) -> Result<(), Error> {
    let main = Invocation::new(["t", "-bso0", "-bsp0", "-bse2", "-sccUTF-8", "-spd"])
        .arg(password_arg(Some(password)))
        .arg("--")
        .arg(archive)
        .arg(entry);
    run(
        bin,
        None,
        main,
        ProgressFrom::None,
        true,
        &Controller::default(),
    )
    .await
    .map(|_| ())
}

/// Decompresses the outer stream of a tarball to stdout.
pub fn tarball_producer(archive: &Path, password: Option<&str>, progress: bool) -> Invocation {
    Invocation::new(["x", "-so", "-sccUTF-8"])
        .arg(if progress { "-bsp2" } else { "-bsp0" })
        .arg(password_arg(password))
        .arg("--")
        .arg(archive)
}

fn parse_u64(value: &str) -> Option<u64> {
    value.trim().parse().ok()
}

fn non_empty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Parses the output of `7zz l -slt`.
pub fn parse_listing(output: &str) -> Listing {
    let mut listing = Listing::default();
    let mut lines = output.lines();

    // Header blocks come before the `----------` separator. Nested archives (a zip
    // inside split volumes) print one block each, the innermost one last.
    let mut in_header = false;
    for line in lines.by_ref() {
        let line = line.trim_end();
        if line == "----------" {
            break;
        }
        if line == "--" || line == "----" {
            in_header = true;
            continue;
        }
        if !in_header {
            continue;
        }
        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        let info = &mut listing.info;
        match key {
            "Type" if value != "Split" => info.kind = value.trim().to_string(),
            "Physical Size" if info.volumes.is_none() => info.physical_size = parse_u64(value),
            "Total Physical Size" => info.physical_size = parse_u64(value),
            "Method" => info.method = non_empty(value),
            "Solid" => info.solid = Some(value.trim() == "+"),
            "Volumes" => info.volumes = parse_u64(value).filter(|v| *v > 1),
            "Comment" => info.comment = non_empty(value),
            _ => {}
        }
    }

    let mut current: Option<Entry> = None;
    let mut folder_flag: Option<bool> = None;
    let mut attributes = String::new();
    let finish = |entry: Option<Entry>,
                  folder_flag: Option<bool>,
                  attributes: &str,
                  entries: &mut Vec<Entry>| {
        if let Some(mut entry) = entry {
            let attr_dir = attributes
                .split_whitespace()
                .next()
                .is_some_and(|a| a.contains('D') || a.starts_with('d'));
            entry.is_dir = folder_flag.unwrap_or(attr_dir) || entry.raw_path.ends_with('/');
            entry.path = normalize_path(&entry.raw_path);
            if !entry.path.is_empty() {
                entries.push(entry);
            }
        }
    };

    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            finish(
                current.take(),
                folder_flag.take(),
                &attributes,
                &mut listing.entries,
            );
            attributes.clear();
            continue;
        }
        let Some((key, value)) = line.split_once(" = ").or_else(|| {
            // Keys with empty values print as `Key = ` which trims to `Key =`
            line.strip_suffix(" =").map(|key| (key, ""))
        }) else {
            continue;
        };
        if key == "Path" {
            finish(
                current.take(),
                folder_flag.take(),
                &attributes,
                &mut listing.entries,
            );
            attributes.clear();
            current = Some(Entry {
                raw_path: value.to_string(),
                ..Entry::default()
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        match key {
            "Folder" => folder_flag = Some(value.trim() == "+"),
            "Size" => entry.size = parse_u64(value).unwrap_or(0),
            "Packed Size" => entry.packed_size = parse_u64(value),
            "Modified" => entry.modified = non_empty(value),
            "CRC" => entry.crc = non_empty(value),
            "Method" => entry.method = non_empty(value),
            "Encrypted" => entry.encrypted = value.trim() == "+",
            "Comment" => entry.comment = non_empty(value),
            "Attributes" => value.clone_into(&mut attributes),
            "Mode" if attributes.is_empty() => {
                // tar stores a unix mode instead of attributes
                attributes = format!("{} ", value.trim());
            }
            _ => {}
        }
    }
    finish(
        current.take(),
        folder_flag.take(),
        &attributes,
        &mut listing.entries,
    );

    listing
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "\
7-Zip (z) 24.09 (x64) : Copyright (c) 1999-2024 Igor Pavlov : 2024-11-29

Listing archive: t.7z

--
Path = t.7z
Type = 7z
Physical Size = 3000415
Headers Size = 220
Method = LZMA2:3m
Solid = +
Blocks = 1

----------
Path = src
Size = 0
Packed Size = 0
Modified = 2026-11-27 15:44:15.1309930
Attributes = D drwxr-xr-x
CRC =
Encrypted = -
Method =
Block =

Path = src/a.txt
Size = 6
Packed Size = 3000195
Modified = 2026-11-27 15:44:15.1309930
Attributes = A -rw-r--r--
CRC = 363A3020
Encrypted = +
Method = LZMA2:3m 7zAES
Block = 0

";

    #[test]
    fn parses_listing() {
        let listing = parse_listing(LISTING);
        assert_eq!(listing.info.kind, "7z");
        assert_eq!(listing.info.physical_size, Some(3_000_415));
        assert_eq!(listing.info.solid, Some(true));
        assert_eq!(listing.entries.len(), 2);
        assert!(listing.entries[0].is_dir);
        assert!(!listing.entries[1].is_dir);
        assert!(listing.entries[1].encrypted);
        assert_eq!(listing.entries[1].size, 6);
        assert_eq!(listing.entries[1].crc.as_deref(), Some("363A3020"));
        assert!(listing.is_writable());
    }

    #[test]
    fn parses_split_listing() {
        let output = "--\nPath = v.zip.001\nType = Split\nPhysical Size = 10\nVolumes = 3\nTotal Physical Size = 30\n----\nPath = v.zip\nSize = 30\n--\nPath = v.zip\nType = zip\nPhysical Size = 30\n\n----------\nPath = a\nFolder = -\nSize = 1\n\n";
        let listing = parse_listing(output);
        assert_eq!(listing.info.kind, "zip");
        assert_eq!(listing.info.volumes, Some(3));
        assert!(!listing.is_writable());
        assert_eq!(listing.entries.len(), 1);
    }

    #[test]
    fn parses_progress_tokens() {
        let controller = Controller::default();
        parse_progress(" 42% 7 + docs/report 1.pdf", &controller);
        assert!((controller.progress() - 0.42).abs() < 0.001);
        assert_eq!(controller.current(), "docs/report 1.pdf");
        parse_progress("garbage", &controller);
        assert!((controller.progress() - 0.42).abs() < 0.001);
    }

    #[test]
    fn classifies_errors() {
        assert_eq!(
            classify("ERROR: Wrong password : a.txt", Some(2), true),
            Error::WrongPassword
        );
        assert_eq!(
            classify(
                "Cannot open encrypted archive. Wrong password?",
                Some(2),
                false
            ),
            Error::PasswordRequired
        );
        assert_eq!(
            classify("\n\nBreak signaled\n", Some(255), false),
            Error::PasswordRequired
        );
        assert_eq!(
            classify("ERROR: x.7z\nIs not archive\n", Some(2), false),
            Error::Failed("ERROR: x.7z\nIs not archive".into())
        );
    }
}
