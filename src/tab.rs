// SPDX-License-Identifier: GPL-3.0-only

//! One open archive: its listing, the folder being browsed and the selection.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use cosmic::iced::keyboard::Modifiers;
use cosmic::iced::widget::rule;
use cosmic::iced::widget::scrollable::Viewport;
use cosmic::iced::{Alignment, Color, Length, Size};
use cosmic::widget::menu::key_bind::KeyBind;
use cosmic::widget::{self, icon};
use cosmic::{Element, cosmic_theme, theme};

use crate::app::Action;
use crate::archive::{ArchiveTree, Listing, file_name, join, parent};
use crate::sevenzip;
use crate::{fl, format_size, menu, mime_icon};

pub const ICON_SIZE: u16 = 32;

const NAME_MIN_WIDTH: f32 = 240.0;
const SIZE_WIDTH: f32 = 110.0;
const PACKED_WIDTH: f32 = 110.0;
const MODIFIED_WIDTH: f32 = 160.0;

/// Rows rendered above and below the visible part of the list.
const OVERSCAN_ROWS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Heading {
    Name,
    Size,
    Packed,
    Modified,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    Locked { wrong: bool },
    Error(String),
}

/// A row in the list: a file or folder in the current folder, or a search result.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    /// Normalized path inside the archive.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub packed_size: Option<u64>,
    pub modified: Option<String>,
    /// Index into the listing's entries, if the archive stores this item.
    pub entry: Option<usize>,
    /// Number of direct children of a folder.
    pub children: usize,
    pub encrypted: bool,
    pub icon: icon::Handle,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Click(Option<usize>),
    DoubleClick(usize),
    RightClick(usize),
    Hover(usize),
    Unhover(usize),
    ContextAction(Action),
    GoTo(String),
    GoUp,
    ItemDown,
    ItemUp,
    Open,
    PasswordInput(String),
    PasswordSubmit,
    PasswordVisible,
    Retry,
    Scroll(Viewport),
    SelectAll,
    SetSort(Heading, bool),
    ToggleSort(Heading),
    Surface(cosmic::surface::Action<Message>),
}

/// Requests a tab makes of the application.
#[derive(Clone, Debug)]
pub enum Command {
    Action(Action),
    /// Extract this item to a private folder and open it.
    OpenEntry(String),
    Reload,
    ScrollTo(f32),
    Surface(cosmic::surface::Action<Message>),
}

pub struct Tab {
    pub path: PathBuf,
    pub title: String,
    pub password: Option<String>,
    pub status: Status,
    pub listing: Option<Arc<Listing>>,
    pub tree: Arc<ArchiveTree>,
    pub cwd: String,
    pub items: Vec<Item>,
    pub sort: (Heading, bool),
    pub folders_first: bool,
    pub single_click: bool,
    /// Recursive filter on item names; empty when not searching.
    pub search: String,
    pub password_input: String,
    pub password_hidden: bool,
    /// Private folder that files are extracted to so they can be opened.
    pub temp_dir: Option<Arc<tempfile::TempDir>>,
    pub scrollable_id: widget::Id,
    pub password_id: widget::Id,
    list_id: widget::Id,
    view_id: widget::Id,
    anchor: Option<usize>,
    hovered: Option<usize>,
    viewport: Option<(f32, f32)>,
}

impl Tab {
    pub fn new(path: PathBuf, folders_first: bool, single_click: bool) -> Self {
        let title = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        Self {
            path,
            title,
            password: None,
            status: Status::Loading,
            listing: None,
            tree: Arc::default(),
            cwd: String::new(),
            items: Vec::new(),
            sort: (Heading::Name, true),
            folders_first,
            single_click,
            search: String::new(),
            password_input: String::new(),
            password_hidden: true,
            temp_dir: None,
            scrollable_id: widget::Id::unique(),
            password_id: widget::Id::unique(),
            list_id: widget::Id::unique(),
            view_id: widget::Id::unique(),
            anchor: None,
            hovered: None,
            viewport: None,
        }
    }

    pub fn is_ready(&self) -> bool {
        self.status == Status::Ready && self.listing.is_some()
    }

    pub fn is_writable(&self) -> bool {
        self.is_ready() && self.listing.as_ref().is_some_and(|l| l.is_writable())
    }

    pub fn set_listing(&mut self, result: Result<Arc<Listing>, sevenzip::Error>) {
        match result {
            Ok(listing) => {
                self.tree = Arc::new(ArchiveTree::new(&listing.entries));
                self.listing = Some(listing);
                self.status = Status::Ready;
                if !self.tree.is_dir(&self.cwd) {
                    self.cwd.clear();
                }
                self.rebuild_items();
            }
            Err(sevenzip::Error::PasswordRequired) => {
                self.listing = None;
                self.status = Status::Locked { wrong: false };
            }
            Err(sevenzip::Error::WrongPassword) => {
                self.listing = None;
                self.password = None;
                self.status = Status::Locked { wrong: true };
            }
            Err(err) => {
                self.listing = None;
                self.status = Status::Error(err.to_string());
            }
        }
    }

    pub fn selected(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|item| item.selected)
    }

    pub fn selected_count(&self) -> usize {
        self.selected().count()
    }

    pub fn selected_paths(&self) -> Vec<String> {
        self.selected().map(|item| item.path.clone()).collect()
    }

    /// Paths to give 7-Zip so the selection, including folder contents, is matched.
    pub fn selected_command_paths(&self) -> Vec<String> {
        let Some(listing) = &self.listing else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        self.selected()
            .flat_map(|item| self.tree.command_paths(&listing.entries, &item.path))
            .filter(|path| seen.insert(path.clone()))
            .collect()
    }

    /// The deepest folder that holds every selected item.
    pub fn selection_parent(&self) -> String {
        let mut common: Option<String> = None;
        for item in self.selected() {
            let dir = parent(&item.path).to_string();
            common = Some(match common {
                None => dir,
                Some(current) => common_dir(&current, &dir),
            });
        }
        common.unwrap_or_else(|| self.cwd.clone())
    }

    /// Whether extracting the selection (or everything) needs a password first.
    pub fn needs_password_for_selection(&self) -> bool {
        if self.password.is_some() {
            return false;
        }
        let Some(listing) = &self.listing else {
            return false;
        };
        let selected: Vec<&Item> = self.selected().collect();
        if selected.is_empty() {
            return self.tree.any_encrypted(&listing.entries, "");
        }
        selected
            .iter()
            .any(|item| self.tree.any_encrypted(&listing.entries, &item.path))
    }

    pub fn temp_root(&mut self) -> std::io::Result<PathBuf> {
        if self.temp_dir.is_none() {
            let dir = tempfile::Builder::new()
                .prefix("archive-utility-open-")
                .tempdir()?;
            self.temp_dir = Some(Arc::new(dir));
        }
        Ok(self.temp_dir.as_ref().unwrap().path().to_path_buf())
    }

    pub fn change_dir(&mut self, path: String) {
        if self.tree.is_dir(&path) {
            self.cwd = path;
            self.search.clear();
            self.anchor = None;
            self.hovered = None;
            for item in &mut self.items {
                item.selected = false;
            }
            self.rebuild_items();
        }
    }

    pub fn set_search(&mut self, search: String) {
        if self.search != search {
            self.search = search;
            self.anchor = None;
            self.rebuild_items();
        }
    }

    pub fn set_options(&mut self, folders_first: bool, single_click: bool) {
        self.single_click = single_click;
        if self.folders_first != folders_first {
            self.folders_first = folders_first;
            self.sort_items();
        }
    }

    fn dir_item(&self, path: &str) -> Item {
        let node = self.tree.get(path);
        let entry = node.and_then(|n| n.entry);
        let listing_entry = entry.and_then(|i| self.listing.as_ref()?.entries.get(i));
        Item {
            name: file_name(path).to_string(),
            path: path.to_string(),
            is_dir: true,
            size: node.map_or(0, |n| n.size),
            packed_size: None,
            modified: listing_entry.and_then(|e| e.modified.clone()),
            entry,
            children: self.tree.child_count(path),
            encrypted: false,
            icon: mime_icon::folder_icon(ICON_SIZE),
            selected: false,
        }
    }

    fn file_item(&self, index: usize) -> Option<Item> {
        let entry = self.listing.as_ref()?.entries.get(index)?;
        let name = file_name(&entry.path).to_string();
        let icon = mime_icon::mime_icon(mime_icon::mime_for_name(&name), ICON_SIZE);
        Some(Item {
            name,
            path: entry.path.clone(),
            is_dir: false,
            size: entry.size,
            packed_size: entry.packed_size,
            modified: entry.modified.clone(),
            entry: Some(index),
            children: 0,
            encrypted: entry.encrypted,
            icon,
            selected: false,
        })
    }

    /// Recomputes the rows for the current folder or search, keeping the selection.
    pub fn rebuild_items(&mut self) {
        let selected: HashSet<String> = self.selected().map(|i| i.path.clone()).collect();
        let mut items = Vec::new();

        if let Some(listing) = self.listing.clone() {
            if self.search.is_empty() {
                if let Some(node) = self.tree.get(&self.cwd) {
                    for name in &node.subdirs {
                        items.push(self.dir_item(&join(&self.cwd, name)));
                    }
                    for &index in &node.files {
                        items.extend(self.file_item(index));
                    }
                }
            } else {
                let term = self.search.to_lowercase();
                for path in self.tree.dirs.keys() {
                    if !path.is_empty() && file_name(path).to_lowercase().contains(&term) {
                        items.push(self.dir_item(path));
                    }
                }
                for (index, entry) in listing.entries.iter().enumerate() {
                    if !entry.is_dir && file_name(&entry.path).to_lowercase().contains(&term) {
                        items.extend(self.file_item(index));
                    }
                }
            }
        }

        for item in &mut items {
            item.selected = selected.contains(&item.path);
        }
        self.items = items;
        self.hovered = None;
        self.sort_items();
    }

    fn sort_items(&mut self) {
        let (heading, ascending) = self.sort;
        let folders_first = self.folders_first;
        let selected_anchor = self
            .anchor
            .and_then(|i| self.items.get(i))
            .map(|i| i.path.clone());
        self.items.sort_by(|a, b| {
            if folders_first && a.is_dir != b.is_dir {
                return if a.is_dir {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            let ordering = match heading {
                Heading::Name => natural_cmp(&a.name, &b.name),
                Heading::Size => a.size.cmp(&b.size),
                Heading::Packed => a.packed_size.cmp(&b.packed_size),
                Heading::Modified => a.modified.cmp(&b.modified),
            }
            .then_with(|| natural_cmp(&a.name, &b.name))
            .then_with(|| a.path.cmp(&b.path));
            if ascending {
                ordering
            } else {
                ordering.reverse()
            }
        });
        self.anchor = selected_anchor.and_then(|p| self.items.iter().position(|i| i.path == p));
    }

    fn select_only(&mut self, index: usize) {
        for (i, item) in self.items.iter_mut().enumerate() {
            item.selected = i == index;
        }
        self.anchor = Some(index);
    }

    fn activate(&mut self, index: usize) -> Vec<Command> {
        let Some(item) = self.items.get(index) else {
            return Vec::new();
        };
        if item.is_dir {
            let path = item.path.clone();
            self.change_dir(path);
            vec![Command::ScrollTo(0.0)]
        } else {
            vec![Command::OpenEntry(item.path.clone())]
        }
    }

    fn row_height() -> f32 {
        let space_xxs = theme::spacing().space_xxs;
        f32::from(ICON_SIZE + 2 * space_xxs) + 1.0
    }

    /// Keeps the item at `index` inside the visible part of the list.
    fn scroll_to_item(&self, index: usize) -> Option<Command> {
        let (offset, height) = self.viewport?;
        let row_height = Self::row_height();
        let top = index as f32 * row_height;
        let bottom = top + row_height;
        if top < offset {
            Some(Command::ScrollTo(top))
        } else if bottom > offset + height {
            Some(Command::ScrollTo(bottom - height))
        } else {
            None
        }
    }

    fn move_selection(&mut self, down: bool, extend: bool) -> Vec<Command> {
        if self.items.is_empty() {
            return Vec::new();
        }
        let last_selected = if down {
            self.items.iter().rposition(|i| i.selected)
        } else {
            self.items.iter().position(|i| i.selected)
        };
        let next = match last_selected {
            None => 0,
            Some(i) if down => (i + 1).min(self.items.len() - 1),
            Some(i) => i.saturating_sub(1),
        };
        if extend {
            self.items[next].selected = true;
        } else {
            self.select_only(next);
        }
        self.scroll_to_item(next).into_iter().collect()
    }

    pub fn update(&mut self, message: Message, modifiers: Modifiers) -> Vec<Command> {
        let mut commands = Vec::new();
        match message {
            Message::Click(None) => {
                if !modifiers.control() && !modifiers.shift() {
                    for item in &mut self.items {
                        item.selected = false;
                    }
                    self.anchor = None;
                }
            }
            Message::Click(Some(index)) => {
                if index >= self.items.len() {
                    return commands;
                }
                if modifiers.shift() {
                    let anchor = self.anchor.unwrap_or(index);
                    let (start, end) = if anchor <= index {
                        (anchor, index)
                    } else {
                        (index, anchor)
                    };
                    for (i, item) in self.items.iter_mut().enumerate() {
                        let in_range = i >= start && i <= end;
                        item.selected = in_range || (modifiers.control() && item.selected);
                    }
                } else if modifiers.control() {
                    self.items[index].selected = !self.items[index].selected;
                    self.anchor = Some(index);
                } else {
                    self.select_only(index);
                    if self.single_click {
                        commands.extend(self.activate(index));
                    }
                }
            }
            Message::DoubleClick(index) => {
                if !self.single_click && !modifiers.control() && !modifiers.shift() {
                    commands.extend(self.activate(index));
                }
            }
            Message::RightClick(index) => {
                if self.items.get(index).is_some_and(|item| !item.selected) {
                    self.select_only(index);
                }
            }
            Message::Hover(index) => self.hovered = Some(index),
            Message::Unhover(index) => {
                if self.hovered == Some(index) {
                    self.hovered = None;
                }
            }
            Message::ContextAction(action) => commands.push(Command::Action(action)),
            Message::GoTo(path) => {
                self.change_dir(path);
                commands.push(Command::ScrollTo(0.0));
            }
            Message::GoUp => {
                if !self.search.is_empty() {
                    self.set_search(String::new());
                } else if !self.cwd.is_empty() {
                    let previous = self.cwd.clone();
                    self.change_dir(parent(&previous).to_string());
                    // Select the folder we came from
                    if let Some(index) = self.items.iter().position(|i| i.path == previous) {
                        self.select_only(index);
                        commands.extend(self.scroll_to_item(index));
                    }
                }
            }
            Message::ItemDown => commands.extend(self.move_selection(true, modifiers.shift())),
            Message::ItemUp => commands.extend(self.move_selection(false, modifiers.shift())),
            Message::Open => {
                let selected: Vec<usize> = self
                    .items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| item.selected.then_some(i))
                    .collect();
                if let [index] = selected[..] {
                    commands.extend(self.activate(index));
                } else {
                    for index in selected {
                        if !self.items[index].is_dir {
                            commands.push(Command::OpenEntry(self.items[index].path.clone()));
                        }
                    }
                }
            }
            Message::PasswordInput(input) => self.password_input = input,
            Message::PasswordVisible => self.password_hidden = !self.password_hidden,
            Message::PasswordSubmit => {
                if !self.password_input.is_empty() {
                    self.password = Some(std::mem::take(&mut self.password_input));
                    self.status = Status::Loading;
                    commands.push(Command::Reload);
                }
            }
            Message::Retry => {
                self.status = Status::Loading;
                commands.push(Command::Reload);
            }
            Message::Scroll(viewport) => {
                self.viewport = Some((viewport.absolute_offset().y, viewport.bounds().height));
            }
            Message::SelectAll => {
                for item in &mut self.items {
                    item.selected = true;
                }
            }
            Message::SetSort(heading, ascending) => {
                self.sort = (heading, ascending);
                self.sort_items();
            }
            Message::ToggleSort(heading) => {
                self.sort = if self.sort.0 == heading {
                    (heading, !self.sort.1)
                } else {
                    // Sizes and dates read best largest and newest first
                    (heading, heading == Heading::Name)
                };
                self.sort_items();
            }
            Message::Surface(action) => commands.push(Command::Surface(action)),
        }
        commands
    }

    /// Title shown for the current location.
    pub fn location_title(&self) -> String {
        if self.cwd.is_empty() {
            self.title.clone()
        } else {
            format!("{} — {}", file_name(&self.cwd), self.title)
        }
    }

    fn location_view(&self) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxs, space_s, ..
        } = theme::spacing();

        let mut row = widget::row::with_capacity(8)
            .align_y(Alignment::Center)
            .spacing(space_xxs)
            .padding([space_xxs, space_s]);

        let mut up =
            widget::button::icon(icon::from_name("go-up-symbolic").size(16)).padding(space_xxs);
        if !self.cwd.is_empty() || !self.search.is_empty() {
            up = up.on_press(Message::GoUp);
        }
        row = row.push(widget::tooltip(
            up,
            widget::text::body(fl!("go-up")),
            widget::tooltip::Position::Bottom,
        ));

        if self.search.is_empty() {
            let mut crumbs: Vec<(String, String)> = vec![(self.title.clone(), String::new())];
            let mut path = String::new();
            for part in self.cwd.split('/').filter(|p| !p.is_empty()) {
                path = join(&path, part);
                crumbs.push((part.to_string(), path.clone()));
            }
            let count = crumbs.len();
            for (i, (label, path)) in crumbs.into_iter().enumerate() {
                if i > 0 {
                    row = row.push(icon::from_name("go-next-symbolic").size(16).icon());
                }
                if i + 1 == count {
                    row = row.push(widget::text::heading(label));
                } else {
                    row = row.push(
                        widget::button::text(label)
                            .padding([0, space_xxs])
                            .on_press(Message::GoTo(path)),
                    );
                }
            }
        } else {
            row = row.push(widget::text::heading(fl!("search")));
        }

        row = row.push(widget::space::horizontal());

        if let Some(listing) = &self.listing
            && !listing.is_writable()
        {
            row = row.push(widget::tooltip(
                widget::row::with_children([
                    icon::from_name("changes-prevent-symbolic")
                        .size(16)
                        .icon()
                        .into(),
                    widget::text::caption(fl!("read-only")).into(),
                ])
                .spacing(space_xxs)
                .align_y(Alignment::Center),
                widget::text::body(fl!("read-only-tooltip")),
                widget::tooltip::Position::Bottom,
            ));
        }

        row.into()
    }

    fn heading_view(&self, condensed: bool) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxxs,
            space_xxs,
            space_m,
            space_s,
            ..
        } = theme::spacing();
        let (sort_heading, ascending) = self.sort;
        let heading_item =
            |name: String, width: Length, heading: Heading| -> Element<'_, Message> {
                let mut row = widget::row::with_capacity(2)
                    .align_y(Alignment::Center)
                    .spacing(space_xxxs)
                    .width(width);
                row = row.push(widget::text::heading(name));
                if sort_heading == heading {
                    row = row.push(
                        icon::from_name(if ascending {
                            "pan-down-symbolic"
                        } else {
                            "pan-up-symbolic"
                        })
                        .size(16)
                        .icon(),
                    );
                }
                widget::mouse_area(row)
                    .on_press(Message::ToggleSort(heading))
                    .into()
            };

        let mut row = widget::row::with_capacity(5)
            .align_y(Alignment::Center)
            .spacing(space_xxs)
            .height(Length::Fixed(f32::from(space_m + 4)))
            .padding([0, space_s + space_xxs]);
        // Leave room for the icon column
        row = row.push(widget::space::horizontal().width(Length::Fixed(f32::from(ICON_SIZE))));
        row = row.push(heading_item(fl!("name"), Length::Fill, Heading::Name));
        row = row.push(heading_item(
            fl!("size"),
            Length::Fixed(SIZE_WIDTH),
            Heading::Size,
        ));
        if !condensed {
            row = row.push(heading_item(
                fl!("packed"),
                Length::Fixed(PACKED_WIDTH),
                Heading::Packed,
            ));
            row = row.push(heading_item(
                fl!("modified"),
                Length::Fixed(MODIFIED_WIDTH),
                Heading::Modified,
            ));
        }
        row.into()
    }

    fn item_row(&self, index: usize, item: &Item, condensed: bool) -> Element<'_, Message> {
        let cosmic_theme::Spacing { space_xxs, .. } = theme::spacing();
        let row_height = f32::from(ICON_SIZE + 2 * space_xxs);

        let size_text = if item.is_dir {
            fl!("items", items = item.children)
        } else {
            format_size(item.size)
        };
        let packed_text = item.packed_size.map(format_size).unwrap_or_default();
        let modified_text = item.modified.as_deref().map(short_time).unwrap_or_default();

        let mut name_column = widget::column::with_capacity(2).width(Length::Fill);
        let mut name_row = widget::row::with_capacity(2)
            .spacing(space_xxs)
            .align_y(Alignment::Center);
        name_row = name_row.push(widget::text::body(item.name.clone()));
        if item.encrypted {
            name_row = name_row.push(
                icon::from_name("system-lock-screen-symbolic")
                    .size(12)
                    .icon(),
            );
        }
        name_column = name_column.push(name_row);
        if !self.search.is_empty() {
            let location = parent(&item.path);
            name_column = name_column.push(widget::text::caption(if location.is_empty() {
                self.title.clone()
            } else {
                location.to_string()
            }));
        } else if condensed && !modified_text.is_empty() {
            name_column = name_column.push(widget::text::caption(modified_text.clone()));
        }

        let mut row = widget::row::with_capacity(5)
            .height(Length::Fixed(row_height))
            .align_y(Alignment::Center)
            .spacing(space_xxs);
        row = row.push(
            widget::icon::icon(item.icon.clone())
                .content_fit(cosmic::iced::ContentFit::Contain)
                .size(ICON_SIZE),
        );
        row = row.push(name_column);
        row = row.push(widget::text::body(size_text).width(Length::Fixed(SIZE_WIDTH)));
        if !condensed {
            row = row.push(widget::text::body(packed_text).width(Length::Fixed(PACKED_WIDTH)));
            row = row.push(widget::text::body(modified_text).width(Length::Fixed(MODIFIED_WIDTH)));
        }

        let button = widget::button::custom(row)
            .width(Length::Fill)
            .padding([0, space_xxs])
            .class(button_style(item.selected, self.hovered == Some(index)));

        widget::mouse_area(button)
            .on_press(Message::Click(Some(index)))
            .on_double_click(Message::DoubleClick(index))
            .on_right_press(Message::RightClick(index))
            .on_enter(Message::Hover(index))
            .on_exit(Message::Unhover(index))
            .into()
    }

    fn list_view(&self, size: Size) -> Element<'_, Message> {
        let cosmic_theme::Spacing { space_s, .. } = theme::spacing();
        let condensed = size.width < NAME_MIN_WIDTH + SIZE_WIDTH + PACKED_WIDTH + MODIFIED_WIDTH;
        let row_height = Self::row_height();

        // Only build the rows that can be seen, the rest are replaced by space
        let (offset, height) = self.viewport.unwrap_or((0.0, size.height));
        let height = height.max(size.height);
        let first = ((offset / row_height) as usize).saturating_sub(OVERSCAN_ROWS);
        let last =
            (((offset + height) / row_height) as usize + OVERSCAN_ROWS).min(self.items.len());
        let first = first.min(last);

        let rule_padding = theme::active().cosmic().corner_radii.radius_xs[0] as u16;
        let mut column = widget::column::with_capacity(last - first + 2).padding([0, space_s]);
        if first > 0 {
            column = column
                .push(widget::space::vertical().height(Length::Fixed(first as f32 * row_height)));
        }
        for index in first..last {
            column = column.push(self.item_row(index, &self.items[index], condensed));
            column = column.push(widget::container(rule::horizontal(1)).padding([0, rule_padding]));
        }
        let remaining = self.items.len() - last;
        if remaining > 0 {
            column = column.push(
                widget::space::vertical().height(Length::Fixed(remaining as f32 * row_height)),
            );
        }

        let scrollable = widget::scrollable(column)
            .id(self.scrollable_id.clone())
            .on_scroll(Message::Scroll)
            .width(Length::Fill)
            .height(Length::Fill);

        // Rows capture their own clicks, a click anywhere else clears the selection.
        // The id container keeps widget state (scroll position, double clicks) across
        // the rebuilds done by the responsive container.
        widget::id_container(
            widget::mouse_area(scrollable).on_press(Message::Click(None)),
            self.list_id.clone(),
        )
        .into()
    }

    fn empty_view(&self) -> Element<'_, Message> {
        let cosmic_theme::Spacing { space_xxs, .. } = theme::spacing();
        let (icon_name, text) = if self.search.is_empty() {
            ("folder-symbolic", fl!("empty-folder"))
        } else {
            ("system-search-symbolic", fl!("no-results"))
        };
        widget::mouse_area(
            widget::container(
                widget::column::with_children([
                    icon::from_name(icon_name).size(64).icon().into(),
                    widget::text::body(text).into(),
                ])
                .align_x(Alignment::Center)
                .spacing(space_xxs),
            )
            .center(Length::Fill),
        )
        .on_press(Message::Click(None))
        .into()
    }

    fn status_view(&self) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxs, space_s, ..
        } = theme::spacing();

        let content: Element<_> = match &self.status {
            Status::Loading | Status::Ready => widget::column::with_children([
                icon::from_name("package-x-generic-symbolic")
                    .size(64)
                    .icon()
                    .into(),
                widget::text::body(fl!("loading-archive")).into(),
            ])
            .align_x(Alignment::Center)
            .spacing(space_xxs)
            .into(),
            Status::Locked { wrong } => {
                let mut column = widget::column::with_capacity(6)
                    .align_x(Alignment::Center)
                    .spacing(space_s)
                    .max_width(480.0);
                column = column.push(
                    icon::from_name("system-lock-screen-symbolic")
                        .size(64)
                        .icon(),
                );
                column = column.push(widget::text::title3(fl!("archive-locked")));
                column = column.push(widget::text::body(fl!("archive-locked-body")));
                column = column.push(
                    widget::secure_input(
                        fl!("password"),
                        self.password_input.as_str(),
                        Some(Message::PasswordVisible),
                        self.password_hidden,
                    )
                    .id(self.password_id.clone())
                    .on_input(Message::PasswordInput)
                    .on_submit(|_| Message::PasswordSubmit),
                );
                if *wrong {
                    column = column.push(widget::text::body(fl!("wrong-password")).class(
                        theme::Text::Color(Color::from(
                            theme::active().cosmic().destructive_color(),
                        )),
                    ));
                }
                column = column.push(widget::button::suggested(fl!("unlock")).on_press_maybe(
                    (!self.password_input.is_empty()).then_some(Message::PasswordSubmit),
                ));
                column.into()
            }
            Status::Error(error) => widget::column::with_children([
                icon::from_name("dialog-error-symbolic")
                    .size(64)
                    .icon()
                    .into(),
                widget::text::title3(fl!("archive-error")).into(),
                widget::text::body(error.clone()).into(),
                widget::button::standard(fl!("try-again"))
                    .on_press(Message::Retry)
                    .into(),
            ])
            .align_x(Alignment::Center)
            .spacing(space_s)
            .max_width(480.0)
            .into(),
        };

        widget::container(content).center(Length::Fill).into()
    }

    pub fn view<'a>(&'a self, key_binds: &'a HashMap<KeyBind, Action>) -> Element<'a, Message> {
        if !self.is_ready() {
            return self.status_view();
        }

        let content: Element<'a, Message> = if self.items.is_empty() {
            self.empty_view()
        } else {
            widget::responsive(move |size| {
                let condensed =
                    size.width < NAME_MIN_WIDTH + SIZE_WIDTH + PACKED_WIDTH + MODIFIED_WIDTH;
                widget::id_container(
                    widget::column::with_children([
                        self.heading_view(condensed),
                        widget::container(rule::horizontal(1))
                            .padding([0, theme::spacing().space_s])
                            .into(),
                        self.list_view(size),
                    ]),
                    self.view_id.clone(),
                )
                .into()
            })
            .into()
        };

        let context_menu = widget::context_menu(content, Some(menu::context_menu(self, key_binds)))
            .item_width(cosmic::widget::menu::ItemWidth::Uniform(280))
            .on_surface_action(Message::Surface);

        widget::column::with_children([self.location_view(), context_menu.into()]).into()
    }
}

/// Deepest folder both `a` and `b` are in.
fn common_dir(a: &str, b: &str) -> String {
    let mut common = Vec::new();
    for (x, y) in a.split('/').zip(b.split('/')) {
        if x != y || x.is_empty() {
            break;
        }
        common.push(x);
    }
    common.join("/")
}

/// `2026-11-27 15:44:15.1309930` becomes `2026-11-27 15:44`.
fn short_time(time: &str) -> String {
    time.get(..16).unwrap_or(time).to_string()
}

/// Case-insensitive comparison that orders `file2` before `file10`.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a_chars = a.chars().peekable();
    let mut b_chars = b.chars().peekable();
    loop {
        match (a_chars.peek().copied(), b_chars.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut x_num = String::new();
                while let Some(c) = a_chars.peek().copied().filter(char::is_ascii_digit) {
                    x_num.push(c);
                    a_chars.next();
                }
                let mut y_num = String::new();
                while let Some(c) = b_chars.peek().copied().filter(char::is_ascii_digit) {
                    y_num.push(c);
                    b_chars.next();
                }
                let x_trim = x_num.trim_start_matches('0');
                let y_trim = y_num.trim_start_matches('0');
                let ordering = x_trim
                    .len()
                    .cmp(&y_trim.len())
                    .then_with(|| x_trim.cmp(y_trim));
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            (Some(x), Some(y)) => {
                let ordering = x.to_lowercase().cmp(y.to_lowercase());
                if ordering != Ordering::Equal {
                    return ordering;
                }
                a_chars.next();
                b_chars.next();
            }
        }
    }
}

fn button_appearance(
    theme: &theme::Theme,
    selected: bool,
    hovered: bool,
    focused: bool,
) -> widget::button::Style {
    let cosmic = theme.cosmic();
    let mut appearance = widget::button::Style::new();
    if selected {
        appearance.background = Some(Color::from(cosmic.accent_color()).into());
        appearance.icon_color = Some(Color::from(cosmic.on_accent_color()));
        appearance.text_color = Some(Color::from(cosmic.on_accent_color()));
    } else if hovered {
        appearance.background = Some(Color::from(cosmic.bg_component_color()).into());
        appearance.icon_color = Some(Color::from(cosmic.on_bg_component_color()));
        appearance.text_color = Some(Color::from(cosmic.on_bg_component_color()));
    }
    if focused {
        appearance.outline_width = 1.0;
        appearance.outline_color = Color::from(cosmic.accent_color());
        appearance.border_width = 2.0;
        appearance.border_color = Color::TRANSPARENT;
    }
    appearance.border_radius = cosmic.radius_s().into();
    appearance
}

fn button_style(selected: bool, hovered: bool) -> theme::Button {
    //TODO: move to libcosmic?
    theme::Button::Custom {
        active: Box::new(move |focused, theme| {
            button_appearance(theme, selected, hovered, focused)
        }),
        disabled: Box::new(move |theme| button_appearance(theme, selected, hovered, false)),
        hovered: Box::new(move |focused, theme| {
            button_appearance(theme, selected, hovered, focused)
        }),
        pressed: Box::new(move |focused, theme| {
            button_appearance(theme, selected, hovered, focused)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut names = vec!["file10", "File2", "file1", "a"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["a", "file1", "File2", "file10"]);
    }

    #[test]
    fn common_dirs() {
        assert_eq!(common_dir("a/b/c", "a/b/d"), "a/b");
        assert_eq!(common_dir("a", "b"), "");
        assert_eq!(common_dir("", "a"), "");
    }
}
