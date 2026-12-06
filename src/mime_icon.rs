// SPDX-License-Identifier: GPL-3.0-only

//! Icons for files by MIME type, looked up in the icon theme once per type and size.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use cosmic::widget::icon;
use mime_guess::Mime;

/// Shown for types the icon theme has no icon for.
pub const FALLBACK_MIME_ICON: &str = "text-x-generic";

#[derive(Debug, Eq, Hash, PartialEq)]
struct MimeIconKey {
    mime: Mime,
    size: u16,
}

#[derive(Default)]
struct MimeIconCache {
    cache: HashMap<MimeIconKey, Option<icon::Handle>>,
    shared_mime_info: xdg_mime::SharedMimeInfo,
}

impl MimeIconCache {
    fn get(&mut self, key: MimeIconKey) -> Option<icon::Handle> {
        self.cache
            .entry(key)
            .or_insert_with_key(|key| {
                let mut icon_names = self.shared_mime_info.lookup_icon_names(&key.mime);
                if icon_names.is_empty() {
                    return None;
                }
                let icon_name = icon_names.remove(0);
                let mut named = icon::from_name(icon_name).prefer_svg(true).size(key.size);
                if !icon_names.is_empty() {
                    let fallback_names =
                        icon_names.into_iter().map(std::borrow::Cow::from).collect();
                    named = named.fallback(Some(icon::IconFallback::Names(fallback_names)));
                }
                Some(named.handle())
            })
            .clone()
    }
}

static MIME_ICON_CACHE: LazyLock<Mutex<MimeIconCache>> =
    LazyLock::new(|| Mutex::new(MimeIconCache::default()));

/// The cache, also after a panic while it was held: a lookup either inserts a whole
/// entry or none, so the cache is never left inconsistent.
fn cache() -> MutexGuard<'static, MimeIconCache> {
    MIME_ICON_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Forgets the icons looked up so far, after the icon theme changed.
pub fn clear_cache() {
    cache().cache.clear();
}

/// Guesses the type of an archive item from its name alone, as its content is not on disk.
pub fn mime_for_name(name: &str) -> Mime {
    cache()
        .shared_mime_info
        .get_mime_types_from_file_name(name)
        .into_iter()
        .find(|mime| *mime != "application/octet-stream")
        .unwrap_or_else(|| mime_guess::from_path(name).first_or_octet_stream())
}

/// The icon for `mime` at `size` pixels.
pub fn mime_icon(mime: Mime, size: u16) -> icon::Handle {
    let handle = cache().get(MimeIconKey { mime, size });
    handle.unwrap_or_else(|| {
        icon::from_name(FALLBACK_MIME_ICON)
            .prefer_svg(true)
            .size(size)
            .handle()
    })
}

/// The folder icon at `size` pixels.
pub fn folder_icon(size: u16) -> icon::Handle {
    icon::from_name("folder")
        .prefer_svg(true)
        .size(size)
        .handle()
}
