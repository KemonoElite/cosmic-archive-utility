// SPDX-License-Identifier: GPL-3.0-only

//! The menu bar and the right-click menu of the item list.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;

use cosmic::app::Core;
use cosmic::widget::menu::action::MenuAction;
use cosmic::widget::menu::key_bind::KeyBind;
use cosmic::widget::menu::{self, ItemHeight, ItemWidth};
use cosmic::widget::responsive_menu_bar;
use cosmic::{Element, theme};

use crate::app::{Action, Message};
use crate::checksum::HashMethod;
use crate::config::{Config, View};
use crate::fl;
use crate::tab::{self, Heading, Tab};

static MENU_ID: LazyLock<cosmic::widget::Id> =
    LazyLock::new(|| cosmic::widget::Id::new("responsive-menu"));

/// A menu entry that is greyed out unless `enabled`.
pub const fn menu_button_optional<A: MenuAction>(
    label: String,
    action: A,
    enabled: bool,
) -> menu::Item<A, String> {
    if enabled {
        menu::Item::Button(label, None, action)
    } else {
        menu::Item::ButtonDisabled(label, None, action)
    }
}

/// A menu action dispatched to the tab the menu was opened on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TabAction(pub Action);

impl MenuAction for TabAction {
    type Message = tab::Message;

    fn message(&self) -> tab::Message {
        tab::Message::ContextAction(self.0)
    }
}

/// 7-Zip's CRC menu: one entry per hash function, and "*" for all of them.
fn checksum_menu<A: MenuAction>(wrap: impl Fn(Action) -> A) -> menu::Item<A, String> {
    menu::Item::Folder(
        fl!("checksum"),
        HashMethod::MENU
            .iter()
            .map(|&method| menu::Item::Button(method.label(), None, wrap(Action::Checksum(method))))
            .collect(),
    )
}

/// Right-click menu entries for a folder on disk.
fn folder_context_menu(tab: &Tab, children: &mut Vec<menu::Item<TabAction, String>>) {
    let item = |label: String, action: Action| menu::Item::Button(label, None, TabAction(action));
    let selected = tab.selected_count();
    let selected_dirs = tab.selected().filter(|i| i.is_dir).count();
    let selected_archives = tab.selected().filter(|i| i.is_archive).count();

    if selected == 0 {
        children.push(item(fl!("new-archive"), Action::NewArchive));
        children.push(item(fl!("add-current-to-sidebar"), Action::AddToSidebar));
        children.push(menu::Item::Divider);
        children.push(item(fl!("select-all"), Action::SelectAll));
        children.push(menu::Item::CheckBox(
            fl!("show-hidden"),
            None,
            tab.show_hidden,
            TabAction(Action::ToggleShowHidden),
        ));
        children.push(item(fl!("reload"), Action::Reload));
        return;
    }

    if selected == 1 && selected_dirs == 1 {
        children.push(item(fl!("open-folder"), Action::Open));
    } else {
        children.push(item(fl!("open-item"), Action::Open));
    }
    if selected == 1 && selected_dirs == 0 && selected_archives == 0 {
        children.push(item(fl!("open-as-archive"), Action::OpenAsArchive));
    }
    if selected_archives + selected_dirs > 0 {
        children.push(item(fl!("open-in-new-tab"), Action::OpenInNewTab));
        children.push(item(fl!("open-in-new-window"), Action::OpenInNewWindow));
    }
    if selected == 1 {
        children.push(menu::Item::Divider);
        children.push(item(fl!("rename"), Action::Rename));
    }
    if selected_dirs > 0 {
        children.push(item(fl!("add-to-sidebar"), Action::AddToSidebar));
    }
    children.push(menu::Item::Divider);
    if selected_archives > 0 {
        children.push(item(fl!("extract-to"), Action::ExtractTo));
        children.push(item(fl!("extract-here"), Action::ExtractHere));
        children.push(item(fl!("test-archive"), Action::TestArchive));
        children.push(menu::Item::Divider);
    }
    children.push(item(fl!("add-to-archive"), Action::AddFiles));
    children.push(checksum_menu(TabAction));
    children.push(menu::Item::Divider);
    children.push(item(fl!("move-to-trash"), Action::Delete));
    children.push(item(fl!("delete-permanently"), Action::DeletePermanently));
    // 7-Zip's Split File and Combine Files, after Delete as there, for one file
    if selected == 1 && selected_dirs == 0 {
        let first_piece = tab
            .selected()
            .next()
            .and_then(|i| i.fs_path.as_deref())
            .is_some_and(|p| crate::split::combined_name(p).is_some());
        children.push(menu::Item::Divider);
        children.push(item(fl!("split-file"), Action::SplitFile));
        if first_piece {
            children.push(item(fl!("combine-files"), Action::CombineFiles));
        }
    }
    children.push(menu::Item::Divider);
    children.push(item(fl!("show-details"), Action::ToggleDetails));
}

/// The right-click menu of the item list.
pub fn context_menu(
    tab: &Tab,
    key_binds: &HashMap<KeyBind, Action>,
) -> Vec<menu::Tree<tab::Message>> {
    let item = |label: String, action: Action| menu::Item::Button(label, None, TabAction(action));
    let item_optional = |label: String, action: Action, enabled: bool| {
        menu_button_optional(label, TabAction(action), enabled)
    };

    let selected = tab.selected_count();
    let selected_dirs = tab.selected().filter(|i| i.is_dir).count();
    let writable = tab.is_writable();

    let mut children: Vec<menu::Item<TabAction, String>> = Vec::new();
    if !tab.is_archive() {
        folder_context_menu(tab, &mut children);
    } else if selected > 0 {
        if selected == 1 && selected_dirs == 1 {
            children.push(item(fl!("open-folder"), Action::Open));
        } else if selected_dirs == 0 {
            children.push(item(fl!("open-item"), Action::Open));
        }
        if selected == 1 && selected_dirs == 0 {
            children.push(item(fl!("open-as-archive"), Action::OpenAsArchive));
        }
        children.push(menu::Item::Divider);
        children.push(item(fl!("extract-to"), Action::ExtractTo));
        children.push(item(fl!("extract-here"), Action::ExtractHere));
        children.push(checksum_menu(TabAction));
        children.push(menu::Item::Divider);
        children.push(item_optional(
            fl!("rename"),
            Action::Rename,
            writable && selected == 1,
        ));
        children.push(item_optional(fl!("delete"), Action::Delete, writable));
        children.push(menu::Item::Divider);
        children.push(item(fl!("show-details"), Action::ToggleDetails));
    } else {
        children.push(item(fl!("extract-to"), Action::ExtractTo));
        children.push(item(fl!("extract-here"), Action::ExtractHere));
        children.push(menu::Item::Divider);
        children.push(item_optional(fl!("add-files"), Action::AddFiles, writable));
        children.push(item_optional(
            fl!("add-folder"),
            Action::AddFolder,
            writable,
        ));
        children.push(menu::Item::Divider);
        children.push(item(fl!("select-all"), Action::SelectAll));
        children.push(item(fl!("reload"), Action::Reload));
    }

    let key_binds: HashMap<KeyBind, TabAction> = key_binds
        .iter()
        .map(|(key_bind, action)| (key_bind.clone(), TabAction(*action)))
        .collect();
    menu::items(&key_binds, children)
}

/// The menu bar, with entries enabled for what the active tab shows.
pub fn menu_bar<'a>(
    core: &Core,
    tab_opt: Option<&Tab>,
    config: &Config,
    key_binds: &HashMap<KeyBind, Action>,
    recents: &[PathBuf],
) -> Element<'a, Message> {
    let ready = tab_opt.is_some_and(Tab::is_ready);
    let in_archive = tab_opt.is_some_and(|t| t.is_ready() && t.is_archive());
    let writable = tab_opt.is_some_and(Tab::is_writable);
    let selected = tab_opt.map_or(0, Tab::selected_count);
    let selected_archives = tab_opt.map_or(0, |t| t.selected().filter(|i| i.is_archive).count());
    // Extracting works on the open archive, or on archives selected in a folder
    let can_extract = in_archive || selected_archives > 0;
    // In a folder, "Add" puts the selection in a new archive
    let can_add = writable || (ready && !in_archive && selected > 0);
    let sort = tab_opt.map(|tab| tab.sort);
    let sort_item = |label, heading, ascending| {
        menu::Item::CheckBox(
            label,
            None,
            sort == Some((heading, ascending)),
            Action::SetSort(heading, ascending),
        )
    };

    let mut file_menu = vec![
        menu::Item::Button(fl!("new-tab"), None, Action::TabNew),
        menu::Item::Button(fl!("go-to-location"), None, Action::EditLocation),
        menu::Item::Divider,
        menu::Item::Button(fl!("menu-open"), None, Action::OpenArchive),
        menu::Item::Button(fl!("menu-new"), None, Action::NewArchive),
    ];
    if !recents.is_empty() {
        file_menu.push(menu::Item::Folder(
            fl!("open-recent"),
            recents
                .iter()
                .enumerate()
                .map(|(i, path)| {
                    menu::Item::Button(
                        crate::folder::display_name(path),
                        None,
                        Action::OpenRecent(i),
                    )
                })
                .chain([
                    menu::Item::Divider,
                    menu::Item::Button(fl!("clear-recents"), None, Action::ClearRecents),
                ])
                .collect(),
        ));
    }
    file_menu.extend([
        menu::Item::Divider,
        menu_button_optional(fl!("extract-to"), Action::ExtractTo, can_extract),
        menu_button_optional(fl!("extract-here"), Action::ExtractHere, can_extract),
        menu::Item::Divider,
        menu_button_optional(fl!("test-archive"), Action::TestArchive, can_extract),
        if ready && selected > 0 {
            checksum_menu(|action| action)
        } else {
            menu::Item::ButtonDisabled(fl!("checksum"), None, Action::Checksum(HashMethod::Crc32))
        },
        menu_button_optional(fl!("reload"), Action::Reload, tab_opt.is_some()),
        menu::Item::Divider,
        menu_button_optional(fl!("close-tab"), Action::TabClose, tab_opt.is_some()),
        menu::Item::Button(fl!("quit"), None, Action::Quit),
    ]);

    responsive_menu_bar()
        .item_height(ItemHeight::Dynamic(40))
        .item_width(ItemWidth::Uniform(280))
        .spacing(theme::spacing().space_xxxs.into())
        .into_element(
            core,
            key_binds,
            MENU_ID.clone(),
            Message::Surface,
            vec![
                (fl!("file"), file_menu),
                (
                    fl!("edit"),
                    vec![
                        if in_archive {
                            menu_button_optional(fl!("add-files"), Action::AddFiles, writable)
                        } else {
                            menu_button_optional(fl!("add-to-archive"), Action::AddFiles, can_add)
                        },
                        menu_button_optional(fl!("add-folder"), Action::AddFolder, writable),
                        menu::Item::Divider,
                        menu_button_optional(
                            fl!("rename"),
                            Action::Rename,
                            // Inside an archive that can be changed, or a file on disk
                            selected == 1 && (writable || (ready && !in_archive)),
                        ),
                        if in_archive {
                            menu_button_optional(
                                fl!("delete"),
                                Action::Delete,
                                writable && selected > 0,
                            )
                        } else {
                            menu_button_optional(
                                fl!("move-to-trash"),
                                Action::Delete,
                                ready && selected > 0,
                            )
                        },
                        menu_button_optional(
                            fl!("delete-permanently"),
                            Action::DeletePermanently,
                            ready && !in_archive && selected > 0,
                        ),
                        menu::Item::Divider,
                        menu_button_optional(fl!("select-all"), Action::SelectAll, ready),
                        menu_button_optional(fl!("search"), Action::SearchActivate, ready),
                    ],
                ),
                (
                    fl!("view"),
                    vec![
                        menu_button_optional(
                            fl!("zoom-in"),
                            Action::ZoomIn,
                            config.icon_sizes.can_zoom_in(config.view),
                        ),
                        menu::Item::Button(fl!("default-size"), None, Action::ZoomDefault),
                        menu_button_optional(
                            fl!("zoom-out"),
                            Action::ZoomOut,
                            config.icon_sizes.can_zoom_out(config.view),
                        ),
                        menu::Item::Divider,
                        menu::Item::CheckBox(
                            fl!("grid-view"),
                            None,
                            config.view == View::Grid,
                            Action::ViewGrid,
                        ),
                        menu::Item::CheckBox(
                            fl!("list-view"),
                            None,
                            config.view == View::List,
                            Action::ViewList,
                        ),
                        menu::Item::Divider,
                        menu_button_optional(fl!("go-up"), Action::GoUp, ready),
                        menu::Item::Divider,
                        menu::Item::CheckBox(
                            fl!("show-hidden"),
                            None,
                            config.show_hidden,
                            Action::ToggleShowHidden,
                        ),
                        menu::Item::CheckBox(
                            fl!("folders-first"),
                            None,
                            config.folders_first,
                            Action::ToggleFoldersFirst,
                        ),
                        menu::Item::CheckBox(
                            fl!("show-details"),
                            None,
                            config.show_details,
                            Action::ToggleDetails,
                        ),
                        menu_button_optional(
                            fl!("reset-columns"),
                            Action::ResetColumns,
                            config.columns != tab::Column::defaults(),
                        ),
                        menu::Item::Divider,
                        menu::Item::Button(fl!("menu-settings"), None, Action::Settings),
                        menu::Item::Divider,
                        menu::Item::Button(fl!("menu-about"), None, Action::About),
                    ],
                ),
                // 7-Zip's Tools menu
                (
                    fl!("tools"),
                    vec![
                        menu::Item::Button(fl!("benchmark-menu"), None, Action::Benchmark),
                        menu::Item::Divider,
                        menu::Item::Button(
                            fl!("delete-temp-files-menu"),
                            None,
                            Action::DeleteTempFiles,
                        ),
                    ],
                ),
                // Its own menu, as in COSMIC Files
                (
                    fl!("sort"),
                    vec![
                        sort_item(fl!("sort-a-z"), Heading::Name, true),
                        sort_item(fl!("sort-z-a"), Heading::Name, false),
                        sort_item(fl!("sort-newest-first"), Heading::Modified, false),
                        sort_item(fl!("sort-oldest-first"), Heading::Modified, true),
                        sort_item(fl!("sort-smallest-to-largest"), Heading::Size, true),
                        sort_item(fl!("sort-largest-to-smallest"), Heading::Size, false),
                    ],
                ),
            ],
        )
}
