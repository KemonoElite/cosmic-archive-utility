// SPDX-License-Identifier: GPL-3.0-only

//! Archive Utility: an archive manager for the COSMIC desktop that drives the 7-Zip
//! command line program (`7zz`).
//!
//! The backend ([`sevenzip`], [`archive`], [`operation`], [`split`], [`checksum`],
//! [`benchmark`]) has no UI dependencies beyond localized strings, so it is exercised
//! directly by the integration tests. [`app`] is the libcosmic application around it.

use std::path::PathBuf;

use cosmic::app::Settings;
use cosmic::iced::{Limits, Size};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::app::{App, Flags};
use crate::config::{Config, State};

pub mod app;
pub mod archive;
pub mod benchmark;
pub mod checksum;
pub mod config;
mod dnd;
mod drag;
pub mod folder;
mod key_bind;
mod localize;
mod menu;
mod mime_icon;
pub mod operation;
pub mod sevenzip;
pub mod split;
mod tab;
mod toolkit;
mod trash;
mod watcher;

/// Formats a byte count with decimal (SI) units: `1.5 MB`, `512 B`.
pub fn format_size(size: u64) -> String {
    const UNITS: [(u64, &str); 4] = [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1_000, "KB"),
    ];
    UNITS.iter().find(|(unit, _)| size >= *unit).map_or_else(
        || format!("{size} B"),
        |(unit, label)| format!("{:.1} {label}", size as f64 / *unit as f64),
    )
}

fn usage() {
    println!(
        "Usage: cosmic-archive-utility [ARCHIVE|FOLDER...]
       cosmic-archive-utility --compress FILE...
       cosmic-archive-utility --extract-here ARCHIVE...

Options:
  --compress       Open the new archive dialog with FILE... as its contents
  --extract-here   Extract each ARCHIVE next to itself, then quit
  -h, --help       Show this help
  -V, --version    Show the version"
    );
}

/// Turns a command line argument, a path or a `file://` URI, into a path.
///
/// Only `scheme://…` is taken for a URI: a file name with a colon, such as
/// `backup:2024.zip`, also parses as one, with `backup` as its scheme.
fn arg_path(arg: &str) -> Option<PathBuf> {
    match url::Url::parse(arg) {
        Ok(url) if url.scheme() == "file" => url.to_file_path().ok(),
        Ok(url) if url.has_authority() => {
            log::warn!("unsupported URI {url}");
            None
        }
        _ => Some(PathBuf::from(arg)),
    }
}

/// What the paths on the command line are for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LaunchMode {
    Open,
    Compress,
    ExtractHere,
}

fn init_logging() {
    let log_format = tracing_subscriber::fmt::format()
        .pretty()
        .with_line_number(true)
        .with_file(true)
        .with_target(false)
        .with_thread_names(true);

    let log_layer = tracing_subscriber::fmt::Layer::default()
        .with_writer(std::io::stderr)
        .event_format(log_format);

    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::from_default_env())
        .with(log_layer)
        .init();
}

/// Parses the command line and runs the application.
///
/// # Errors
///
/// Returns the error libcosmic reports if the window could not be created.
pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Changes the environment, so it must run before any other thread starts
    trash::use_host_data_home();

    init_logging();
    localize::localize();
    folder::clean_cache();

    let mut mode = LaunchMode::Open;
    let mut paths = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                usage();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("cosmic-archive-utility {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--compress" => mode = LaunchMode::Compress,
            "--extract-here" => mode = LaunchMode::ExtractHere,
            _ => paths.extend(arg_path(&arg)),
        }
    }

    let (config_handler, config) = Config::load();
    let (state_handler, state) = State::load();

    let settings = Settings::default()
        .theme(config.app_theme.theme())
        .size(Size::new(1024.0, 720.0))
        .size_limits(Limits::NONE.min_width(360.0).min_height(240.0));

    let mut flags = Flags {
        config_handler,
        config,
        state_handler,
        state,
        archives: Vec::new(),
        compress: Vec::new(),
        extract_here: Vec::new(),
    };
    match mode {
        LaunchMode::Open => flags.archives = paths,
        LaunchMode::Compress => flags.compress = paths,
        LaunchMode::ExtractHere => flags.extract_here = paths,
    }
    cosmic::app::run::<App>(settings, flags)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_size_picks_the_largest_unit() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1_000), "1.0 KB");
        assert_eq!(format_size(1_500_000), "1.5 MB");
        assert_eq!(format_size(2_000_000_000_000), "2.0 TB");
    }

    #[test]
    fn arg_path_accepts_paths_and_file_uris() {
        assert_eq!(arg_path("/a b.zip"), Some(PathBuf::from("/a b.zip")));
        assert_eq!(
            arg_path("file:///a%20b.zip"),
            Some(PathBuf::from("/a b.zip"))
        );
        assert_eq!(arg_path("https://example.com/x.zip"), None);
    }

    #[test]
    fn arg_path_keeps_file_names_with_a_colon() {
        assert_eq!(
            arg_path("backup:2024.zip"),
            Some(PathBuf::from("backup:2024.zip"))
        );
        assert_eq!(
            arg_path("photos/2026-12-06 10:30.7z"),
            Some(PathBuf::from("photos/2026-12-06 10:30.7z"))
        );
    }
}
