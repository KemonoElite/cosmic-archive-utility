// SPDX-License-Identifier: GPL-3.0-only

use cosmic::app::Settings;
use cosmic::iced::{Limits, Size};
use std::path::PathBuf;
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

//TODO: translate, add more levels?
pub fn format_size(size: u64) -> String {
    const KB: u64 = 1000;
    const MB: u64 = 1000 * KB;
    const GB: u64 = 1000 * MB;
    const TB: u64 = 1000 * GB;

    if size >= TB {
        format!("{:.1} TB", size as f64 / TB as f64)
    } else if size >= GB {
        format!("{:.1} GB", size as f64 / GB as f64)
    } else if size >= MB {
        format!("{:.1} MB", size as f64 / MB as f64)
    } else if size >= KB {
        format!("{:.1} KB", size as f64 / KB as f64)
    } else {
        format!("{size} B")
    }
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
fn arg_path(arg: &str) -> Option<PathBuf> {
    match url::Url::parse(arg) {
        Ok(url) if url.scheme() == "file" => url.to_file_path().ok(),
        Ok(url) if url.scheme().len() > 1 => {
            log::warn!("unsupported URI {url}");
            None
        }
        _ => Some(PathBuf::from(arg)),
    }
}

/// Runs application with these settings
#[rustfmt::skip]
pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    trash::use_host_data_home();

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

    localize::localize();
    folder::clean_cache();

    #[derive(PartialEq)]
    enum Mode { Open, Compress, ExtractHere }
    let mut mode = Mode::Open;
    let mut paths = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => { usage(); return Ok(()); }
            "-V" | "--version" => { println!("cosmic-archive-utility {}", env!("CARGO_PKG_VERSION")); return Ok(()); }
            "--compress" => mode = Mode::Compress,
            "--extract-here" => mode = Mode::ExtractHere,
            _ => paths.extend(arg_path(&arg)),
        }
    }

    let (config_handler, config) = Config::load();
    let (state_handler, state) = State::load();

    let mut settings = Settings::default();
    settings = settings.theme(config.app_theme.theme());
    settings = settings.size(Size::new(1024.0, 720.0));
    settings = settings.size_limits(Limits::NONE.min_width(360.0).min_height(240.0));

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
        Mode::Open => flags.archives = paths,
        Mode::Compress => flags.compress = paths,
        Mode::ExtractHere => flags.extract_here = paths,
    }
    cosmic::app::run::<App>(settings, flags)?;

    Ok(())
}
