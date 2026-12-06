// SPDX-License-Identifier: GPL-3.0-only

//! Files dropped on the window, from a file manager or the desktop.

use std::borrow::Cow;
use std::error::Error;
use std::path::PathBuf;

use cosmic::iced::clipboard::mime::AllowedMimeTypes;
use url::Url;

/// The local files of a `text/uri-list` drop; other URIs are ignored.
#[derive(Clone, Debug, Default)]
pub struct DroppedFiles(pub Vec<PathBuf>);

impl AllowedMimeTypes for DroppedFiles {
    fn allowed() -> Cow<'static, [String]> {
        Cow::from(vec!["text/uri-list".to_string()])
    }
}

impl TryFrom<(Vec<u8>, String)> for DroppedFiles {
    type Error = Box<dyn Error>;

    fn try_from((data, _mime): (Vec<u8>, String)) -> Result<Self, Self::Error> {
        let text = std::str::from_utf8(&data)?;
        let paths = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .filter_map(|line| Url::parse(line).ok()?.to_file_path().ok())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return Err("no local files dropped".into());
        }
        Ok(Self(paths))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uri_list() {
        let data = b"# comment\r\nfile:///home/me/a%20b.zip\r\nhttps://example.com/x\r\n".to_vec();
        let dropped = DroppedFiles::try_from((data, "text/uri-list".to_string())).unwrap();
        assert_eq!(dropped.0, vec![PathBuf::from("/home/me/a b.zip")]);
    }
}
