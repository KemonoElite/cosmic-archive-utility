// SPDX-License-Identifier: GPL-3.0-only

//! The icon theme and fonts chosen in COSMIC Settings.
//!
//! The libcosmic this app is built with reads them from the COSMIC theme
//! (`com.system76.CosmicTheme.Dark` / `.Light`). COSMIC releases before that change
//! keep them in `com.system76.CosmicTk` (`icon_theme`, `interface_font`,
//! `monospace_font`), where COSMIC Settings still writes them. This reads both, so the
//! app follows the desktop whichever COSMIC it runs on.

use std::any::TypeId;
use std::sync::Arc;

use cosmic::cosmic_config::cosmic_config_derive::CosmicConfigEntry;
use cosmic::cosmic_config::{self, CosmicConfigEntry};
use cosmic::cosmic_theme::{FontConfig, Theme as CosmicTheme};
use cosmic::iced::Subscription;
use cosmic::theme::{self, ThemeType};
use serde::{Deserialize, Serialize};

/// Where COSMIC releases before the theme change keep toolkit settings.
pub const LEGACY_ID: &str = "com.system76.CosmicTk";
const LEGACY_VERSION: u64 = 1;

/// The parts of `com.system76.CosmicTk` that this app follows.
#[derive(Clone, CosmicConfigEntry, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[version = 1]
#[serde(default)]
pub struct LegacyToolkit {
    pub icon_theme: String,
    pub interface_font: FontConfig,
    pub monospace_font: FontConfig,
}

impl LegacyToolkit {
    pub fn load() -> Option<Self> {
        let config = cosmic_config::Config::new(LEGACY_ID, LEGACY_VERSION).ok()?;
        // Keys that are not set keep their defaults
        Some(Self::get_entry(&config).unwrap_or_else(|(_errors, entry)| entry))
    }

    /// Changes in COSMIC Settings, while the app runs.
    pub fn subscription() -> Subscription<cosmic_config::Update<Self>> {
        struct LegacySubscription;
        cosmic_config::config_subscription(
            TypeId::of::<LegacySubscription>(),
            LEGACY_ID.into(),
            LEGACY_VERSION,
        )
    }
}

/// Fills in the icon theme and fonts from `com.system76.CosmicTk` where the theme
/// itself still has its defaults.
pub fn apply(theme: theme::Theme) -> theme::Theme {
    match LegacyToolkit::load() {
        Some(legacy) => apply_legacy(theme, &legacy),
        None => theme,
    }
}

fn apply_legacy(mut theme: theme::Theme, legacy: &LegacyToolkit) -> theme::Theme {
    let current = theme.cosmic();
    let defaults = if current.is_dark {
        CosmicTheme::dark_default()
    } else {
        CosmicTheme::light_default()
    };
    let unset_font = FontConfig::default();

    let mut patched = current.clone();
    // A value the theme set itself wins: that is where newer COSMIC Settings write
    if !legacy.icon_theme.is_empty()
        && (patched.icon_theme.is_empty() || patched.icon_theme == defaults.icon_theme)
    {
        patched.icon_theme.clone_from(&legacy.icon_theme);
    }
    if legacy.interface_font != unset_font && patched.font == defaults.font {
        patched.font = legacy.interface_font.clone();
    }
    if legacy.monospace_font != unset_font && patched.mono_font == defaults.mono_font {
        patched.mono_font = legacy.monospace_font.clone();
    }
    if &patched == current {
        return theme;
    }
    log::info!(
        "using icon theme {:?} and fonts {:?} / {:?} from {LEGACY_ID}",
        patched.icon_theme,
        patched.font.family,
        patched.mono_font.family,
    );

    let patched = Arc::new(patched);
    theme.theme_type = match theme.theme_type {
        ThemeType::System { prefer_dark, .. } => ThemeType::System {
            theme: patched,
            prefer_dark,
        },
        _ => ThemeType::Custom(patched),
    };
    theme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_fill_in_defaults() {
        let theme = theme::Theme::system(Arc::new(CosmicTheme::dark_default()));
        let legacy = LegacyToolkit {
            icon_theme: "Papirus-Dark".into(),
            interface_font: FontConfig {
                family: "Inter".into(),
                ..FontConfig::default()
            },
            monospace_font: FontConfig::default(),
        };
        let patched = apply_legacy(theme, &legacy);
        assert_eq!(patched.cosmic().icon_theme, "Papirus-Dark");
        assert_eq!(patched.cosmic().font.family, "Inter");
        // Not set in the legacy config: the theme's own stays
        assert_eq!(
            patched.cosmic().mono_font,
            CosmicTheme::dark_default().mono_font
        );
        assert!(matches!(patched.theme_type, ThemeType::System { .. }));
    }

    #[test]
    fn theme_settings_win() {
        let mut cosmic = CosmicTheme::dark_default();
        cosmic.icon_theme = "Tela".into();
        let theme = theme::Theme::system(Arc::new(cosmic));
        let legacy = LegacyToolkit {
            icon_theme: "Papirus-Dark".into(),
            ..LegacyToolkit::default()
        };
        let patched = apply_legacy(theme, &legacy);
        assert_eq!(patched.cosmic().icon_theme, "Tela");
    }
}
