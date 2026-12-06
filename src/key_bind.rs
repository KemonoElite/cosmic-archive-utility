// SPDX-License-Identifier: GPL-3.0-only

use std::collections::HashMap;

use cosmic::iced::keyboard::Key;
use cosmic::iced::keyboard::key::Named;
use cosmic::widget::menu::key_bind::{KeyBind, Modifier};

use crate::app::Action;

/// The keyboard shortcuts, shown in the menus and handled by the app.
pub fn key_binds() -> HashMap<KeyBind, Action> {
    let mut key_binds = HashMap::new();

    macro_rules! bind {
        ([$($modifier:ident),* $(,)?], $key:expr, $action:ident) => {{
            key_binds.insert(
                KeyBind {
                    modifiers: vec![$(Modifier::$modifier),*],
                    key: $key,
                },
                Action::$action,
            );
        }};
    }

    // Navigation
    bind!([], Key::Named(Named::ArrowDown), ItemDown);
    bind!([], Key::Named(Named::ArrowUp), ItemUp);
    bind!([Shift], Key::Named(Named::ArrowDown), ItemDown);
    bind!([Shift], Key::Named(Named::ArrowUp), ItemUp);
    bind!([], Key::Named(Named::ArrowLeft), ItemLeft);
    bind!([], Key::Named(Named::ArrowRight), ItemRight);
    bind!([Shift], Key::Named(Named::ArrowLeft), ItemLeft);
    bind!([Shift], Key::Named(Named::ArrowRight), ItemRight);
    bind!([], Key::Named(Named::Enter), Open);
    bind!([], Key::Named(Named::Backspace), GoUp);
    bind!([Alt], Key::Named(Named::ArrowUp), GoUp);
    bind!([Alt], Key::Named(Named::ArrowLeft), GoUp);
    bind!([Ctrl], Key::Named(Named::Enter), OpenInNewTab);
    bind!([Shift], Key::Named(Named::Enter), OpenInNewWindow);
    bind!([], Key::Named(Named::F5), Reload);
    bind!([Ctrl], Key::Character("r".into()), Reload);
    bind!([Ctrl], Key::Character("a".into()), SelectAll);
    bind!([Ctrl], Key::Character("f".into()), SearchActivate);

    // Archive
    bind!([Ctrl], Key::Character("o".into()), OpenArchive);
    bind!([Ctrl], Key::Character("n".into()), NewArchive);
    bind!([Ctrl], Key::Character("e".into()), ExtractTo);
    bind!([Ctrl, Shift], Key::Character("e".into()), ExtractHere);
    bind!([Ctrl, Shift], Key::Character("a".into()), AddFiles);
    bind!([], Key::Named(Named::F2), Rename);
    bind!([], Key::Named(Named::Delete), Delete);
    bind!([Shift], Key::Named(Named::Delete), DeletePermanently);
    bind!([Ctrl], Key::Character("h".into()), ToggleShowHidden);
    bind!([Ctrl], Key::Character("l".into()), EditLocation);
    bind!([Ctrl], Key::Character("i".into()), ToggleDetails);

    // View, as in COSMIC Files
    bind!([Ctrl], Key::Character("=".into()), ZoomIn);
    bind!([Ctrl], Key::Character("+".into()), ZoomIn);
    bind!([Ctrl, Shift], Key::Character("+".into()), ZoomIn);
    bind!([Ctrl], Key::Character("0".into()), ZoomDefault);
    bind!([Ctrl], Key::Character("-".into()), ZoomOut);
    bind!([Ctrl], Key::Character("1".into()), ViewList);
    bind!([Ctrl], Key::Character("2".into()), ViewGrid);

    // Window
    bind!([Ctrl], Key::Character(",".into()), Settings);
    bind!([Ctrl], Key::Character("t".into()), TabNew);
    bind!([Ctrl], Key::Character("w".into()), TabClose);
    bind!([Ctrl], Key::Named(Named::Tab), TabNext);
    bind!([Ctrl, Shift], Key::Named(Named::Tab), TabPrev);
    bind!([Ctrl], Key::Character("q".into()), Quit);

    key_binds
}
