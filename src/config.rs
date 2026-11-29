// SPDX-License-Identifier: GPL-3.0-only

use std::any::TypeId;
use std::path::PathBuf;

use cosmic::cosmic_config::cosmic_config_derive::CosmicConfigEntry;
use cosmic::cosmic_config::{self, CosmicConfigEntry};
use cosmic::iced::Subscription;
use cosmic::{Application, theme};
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::archive::{ArchiveFormat, CompressionLevel};
use crate::fl;

pub const CONFIG_VERSION: u64 = 1;

/// How many archives are remembered on the welcome page.
pub const RECENT_ARCHIVES_MAX: usize = 8;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum AppTheme {
    Dark,
    Light,
    System,
}

impl AppTheme {
    pub fn theme(&self) -> theme::Theme {
        match self {
            Self::Dark => {
                let mut t = theme::system_dark();
                t.theme_type.prefer_dark(Some(true));
                t
            }
            Self::Light => {
                let mut t = theme::system_light();
                t.theme_type.prefer_dark(Some(false));
                t
            }
            Self::System => theme::system_preference(),
        }
    }
}

/// A place in the sidebar.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Favorite {
    Home,
    Desktop,
    Documents,
    Downloads,
    Music,
    Pictures,
    Videos,
    Root,
    Path(PathBuf),
}

impl Favorite {
    pub fn defaults() -> Vec<Self> {
        vec![
            Self::Home,
            Self::Desktop,
            Self::Documents,
            Self::Downloads,
            Self::Music,
            Self::Pictures,
            Self::Videos,
            Self::Root,
        ]
    }

    /// The well-known place for `path`, so adding ~/Music gives the Music entry.
    pub fn from_path(path: PathBuf) -> Self {
        Self::defaults()
            .into_iter()
            .find(|fav| fav.path().as_ref() == Some(&path))
            .unwrap_or(Self::Path(path))
    }

    pub fn path(&self) -> Option<PathBuf> {
        match self {
            Self::Home => dirs::home_dir(),
            Self::Desktop => dirs::desktop_dir(),
            Self::Documents => dirs::document_dir(),
            Self::Downloads => dirs::download_dir(),
            Self::Music => dirs::audio_dir(),
            Self::Pictures => dirs::picture_dir(),
            Self::Videos => dirs::video_dir(),
            Self::Root => Some(PathBuf::from("/")),
            Self::Path(path) => Some(path.clone()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Home => fl!("home"),
            Self::Desktop => fl!("desktop"),
            Self::Documents => fl!("documents"),
            Self::Downloads => fl!("downloads"),
            Self::Music => fl!("music"),
            Self::Pictures => fl!("pictures"),
            Self::Videos => fl!("videos"),
            Self::Root => fl!("filesystem"),
            Self::Path(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
        }
    }

    pub const fn icon_name(&self) -> &'static str {
        match self {
            Self::Home => "user-home-symbolic",
            Self::Desktop => "user-desktop-symbolic",
            Self::Documents => "folder-documents-symbolic",
            Self::Downloads => "folder-download-symbolic",
            Self::Music => "folder-music-symbolic",
            Self::Pictures => "folder-pictures-symbolic",
            Self::Videos => "folder-videos-symbolic",
            Self::Root => "drive-harddisk-system-symbolic",
            Self::Path(_) => "folder-symbolic",
        }
    }
}

/// Where the contents of a whole archive end up when it is extracted.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ExtractLayout {
    /// Use a folder named after the archive, unless the archive holds a single item.
    Smart,
    /// Always create a folder named after the archive.
    Folder,
    /// Put the contents straight into the destination.
    Direct,
}

impl ExtractLayout {
    pub const ALL: [Self; 3] = [Self::Smart, Self::Folder, Self::Direct];

    pub fn label(self) -> String {
        match self {
            Self::Smart => fl!("layout-smart"),
            Self::Folder => fl!("layout-folder"),
            Self::Direct => fl!("layout-direct"),
        }
    }
}

/// What happens when an extracted item already exists at the destination.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum OverwriteMode {
    /// Keep both, giving the new item a unique name.
    Rename,
    /// Replace the existing item.
    Overwrite,
    /// Keep the existing item.
    Skip,
}

impl OverwriteMode {
    pub const ALL: [Self; 3] = [Self::Rename, Self::Overwrite, Self::Skip];

    pub fn label(self) -> String {
        match self {
            Self::Rename => fl!("overwrite-rename"),
            Self::Overwrite => fl!("overwrite-replace"),
            Self::Skip => fl!("overwrite-skip"),
        }
    }
}

#[derive(Clone, CosmicConfigEntry, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    pub app_theme: AppTheme,
    pub show_details: bool,
    pub folders_first: bool,
    pub single_click: bool,
    pub show_hidden: bool,
    pub extract_layout: ExtractLayout,
    pub overwrite: OverwriteMode,
    pub open_folder_after_extract: bool,
    pub default_format: ArchiveFormat,
    pub compression_level: CompressionLevel,
    /// Path or name of the 7-Zip binary. Empty means detect automatically.
    pub seven_zip_path: String,
    /// The places in the sidebar, in order.
    pub favorites: Vec<Favorite>,
    /// Order and widths of the item list's columns.
    pub columns: Vec<crate::tab::Column>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            app_theme: AppTheme::System,
            show_details: false,
            folders_first: true,
            single_click: false,
            show_hidden: false,
            extract_layout: ExtractLayout::Smart,
            overwrite: OverwriteMode::Rename,
            open_folder_after_extract: true,
            default_format: ArchiveFormat::Zip,
            compression_level: CompressionLevel::Normal,
            seven_zip_path: String::new(),
            favorites: Favorite::defaults(),
            columns: crate::tab::Column::defaults(),
        }
    }
}

impl Config {
    pub fn load() -> (Option<cosmic_config::Config>, Self) {
        match cosmic_config::Config::new(App::APP_ID, CONFIG_VERSION) {
            Ok(config_handler) => {
                let config = match Self::get_entry(&config_handler) {
                    Ok(ok) => ok,
                    Err((errs, config)) => {
                        log::info!("errors loading config: {errs:?}");
                        config
                    }
                };
                (Some(config_handler), config)
            }
            Err(err) => {
                log::error!("failed to create config handler: {err}");
                (None, Self::default())
            }
        }
    }

    pub fn subscription() -> Subscription<cosmic_config::Update<Self>> {
        struct ConfigSubscription;
        cosmic_config::config_subscription(
            TypeId::of::<ConfigSubscription>(),
            App::APP_ID.into(),
            CONFIG_VERSION,
        )
    }
}

#[derive(Clone, CosmicConfigEntry, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct State {
    pub recent_archives: Vec<PathBuf>,
    /// The folder browsed last, where the next start opens.
    pub last_folder: Option<PathBuf>,
}

impl State {
    pub fn load() -> (Option<cosmic_config::Config>, Self) {
        match cosmic_config::Config::new_state(App::APP_ID, CONFIG_VERSION) {
            Ok(config_handler) => {
                let state = match Self::get_entry(&config_handler) {
                    Ok(ok) => ok,
                    Err((errs, state)) => {
                        log::info!("errors loading state: {errs:?}");
                        state
                    }
                };
                (Some(config_handler), state)
            }
            Err(err) => {
                log::error!("failed to create state handler: {err}");
                (None, Self::default())
            }
        }
    }

    /// Moves `path` to the front of the recent archives list.
    pub fn with_recent(&self, path: PathBuf) -> Vec<PathBuf> {
        let mut recent = self.recent_archives.clone();
        recent.retain(|p| *p != path);
        recent.insert(0, path);
        recent.truncate(RECENT_ARCHIVES_MAX);
        recent
    }
}
