// SPDX-License-Identifier: GPL-3.0-only

//! One tab: a folder on disk or an open archive, the folder being browsed and the selection.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit, Wrapping};
use cosmic::iced::keyboard::Modifiers;
use cosmic::iced::widget::rule;
use cosmic::iced::widget::scrollable::Viewport;
use cosmic::iced::{Alignment, Color, Length, Size, mouse};
use cosmic::widget::menu::key_bind::KeyBind;
use cosmic::widget::{self, icon};
use cosmic::{Element, cosmic_theme, theme};
use serde::{Deserialize, Serialize};

use crate::app::Action;
use crate::archive::{ArchiveTree, Listing, file_name, join, parent};
use crate::config::{IconSizes, View};
use crate::folder::{self, FsEntry};
use crate::sevenzip;
use crate::{fl, format_size, menu, mime_icon};

/// Default column widths in pixels. Below their sum the list is condensed.
const NAME_MIN_WIDTH: f32 = 240.0;
const SIZE_WIDTH: f32 = 110.0;
const PACKED_WIDTH: f32 = 110.0;
const MODIFIED_WIDTH: f32 = 160.0;

/// Rows rendered above and below the visible part of the list.
const OVERSCAN_ROWS: usize = 8;
/// Rows of cells rendered above and below the visible part of the grid.
const OVERSCAN_GRID_ROWS: usize = 2;

/// A column of the item list, also what it can be sorted by.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum Heading {
    Name,
    Size,
    Packed,
    Modified,
}

/// Room between two columns. The header's resize handles sit in it.
const COLUMN_GAP: f32 = 8.0;
/// How far the pointer moves before a press on a heading becomes a drag.
const DRAG_THRESHOLD: f32 = 4.0;

/// A column of the item list, in the order and width the user chose.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Column {
    pub heading: Heading,
    /// Width in pixels. None takes the room the other columns leave.
    pub width: Option<u16>,
}

impl Column {
    /// Name, size, packed size and modified, in that order.
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                heading: Heading::Name,
                width: None,
            },
            Self {
                heading: Heading::Size,
                width: Some(SIZE_WIDTH as u16),
            },
            Self {
                heading: Heading::Packed,
                width: Some(PACKED_WIDTH as u16),
            },
            Self {
                heading: Heading::Modified,
                width: Some(MODIFIED_WIDTH as u16),
            },
        ]
    }

    const fn min_width(heading: Heading) -> f32 {
        match heading {
            Heading::Name => 120.0,
            _ => 60.0,
        }
    }

    /// Every column once, whatever an older or hand-edited config holds.
    pub fn validate(columns: &[Self]) -> Vec<Self> {
        let mut valid: Vec<Self> = Vec::with_capacity(4);
        for column in columns {
            if !valid.iter().any(|c| c.heading == column.heading) {
                valid.push(*column);
            }
        }
        for column in Self::defaults() {
            if !valid.iter().any(|c| c.heading == column.heading) {
                valid.push(column);
            }
        }
        valid
    }
}

/// What a press on the header started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColumnDragKind {
    /// Dragging the handle on the right of a column.
    Resize(Heading),
    /// Dragging a heading to another place. A press without a drag sorts.
    Move(Heading),
}

/// A press on the header that may become a resize or a move.
#[derive(Clone, Copy, Debug)]
pub struct ColumnDrag {
    pub kind: ColumnDragKind,
    /// Pointer position the drag is measured from. Set by the first move.
    origin: Option<f32>,
    start_width: f32,
    moved: bool,
}

/// What a tab shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// A folder on disk, see [`Tab::dir`].
    Folder,
    /// The inside of an archive, see [`Tab::path`] and [`Tab::cwd`].
    Archive,
}

/// An archive the user went into an inner archive from, kept so Up returns to it
/// without reading it again.
pub struct Layer {
    pub path: PathBuf,
    pub title: String,
    pub cwd: String,
    pub password: Option<String>,
    pub listing: Option<Arc<Listing>>,
    pub tree: Arc<ArchiveTree>,
    /// Normalized path of the inner archive inside this one.
    pub entered: String,
    /// Private folder the inner archive's volumes were extracted to.
    pub child_dir: PathBuf,
}

/// Whether a tab's contents can be shown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    /// The archive's names are encrypted; `wrong` when a password was refused.
    Locked {
        wrong: bool,
    },
    Error(String),
}

/// A row in the list: a file or folder in the current folder, or a search result.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    /// Normalized path inside the archive, or the file name in a folder.
    pub path: String,
    /// Location on disk when browsing a folder.
    pub fs_path: Option<PathBuf>,
    /// A file on disk that opens as an archive.
    pub is_archive: bool,
    pub is_dir: bool,
    pub size: u64,
    pub packed_size: Option<u64>,
    pub modified: Option<String>,
    /// Index into the listing's entries, if the archive stores this item.
    pub entry: Option<usize>,
    /// Number of direct children of a folder inside an archive.
    pub children: Option<usize>,
    pub encrypted: bool,
    pub icon: icon::Handle,
    pub selected: bool,
}

/// Input to a tab, from its widgets or forwarded by the app.
#[derive(Clone, Debug)]
pub enum Message {
    /// The left button went down on an item, or on empty space (`None`).
    Click(Option<usize>),
    /// The left button was released over an item.
    ClickRelease(usize),
    /// The left button was released elsewhere in the item area.
    PressEnded,
    DragStarted,
    DragEnded,
    DoubleClick(usize),
    RightClick(usize),
    Hover(usize),
    Unhover(usize),
    ContextAction(Action),
    EditLocation(Option<String>),
    EditLocationSubmit,
    GoTo(String),
    GoToFolder(PathBuf),
    /// Go back out to an outer archive, at the given depth and folder.
    GoToLayer(usize, String),
    GoUp,
    ItemDown,
    ItemUp,
    ItemLeft,
    ItemRight,
    Open,
    PasswordInput(String),
    PasswordSubmit,
    /// Remember the password for an archive whose names are readable but files are not.
    UnlockFiles,
    PasswordVisible,
    Retry,
    Scroll(Viewport),
    SelectAll,
    SetSort(Heading, bool),
    ToggleSort(Heading),
    ColumnPress(ColumnDragKind),
    /// The pointer moved during a column drag, to this x in the window.
    ColumnDragMove(f32),
    ColumnDragEnd,
    Surface(cosmic::surface::Action<Self>),
}

/// Requests a tab makes of the application.
#[derive(Clone, Debug)]
pub enum Command {
    Action(Action),
    /// Extract this item to a private folder and open it.
    OpenEntry(String),
    /// Open an archive stored inside this archive, in this tab.
    OpenNested(String),
    /// Open a file on disk with its default application.
    OpenFile(PathBuf),
    /// Open a file on disk as an archive in a new tab.
    OpenArchiveTab(PathBuf),
    /// Go to a typed location: a folder, an archive, or a folder inside an archive.
    Navigate(PathBuf),
    /// Load the archive or list the folder again.
    Reload,
    /// Focus the location bar and select its text.
    FocusLocation,
    /// Check a password against the archive's encrypted files.
    CheckPassword(String),
    ScrollTo(f32),
    /// The columns were resized or moved: remember them for all tabs.
    SaveColumns(Vec<Column>),
    Surface(cosmic::surface::Action<Message>),
}

/// One tab: what it shows, where it is in it, the rows and the selection.
pub struct Tab {
    pub mode: Mode,
    /// The folder shown in folder mode.
    pub dir: PathBuf,
    /// The archive shown in archive mode. For an inner archive, its private copy.
    pub path: PathBuf,
    /// Outer archives, outermost first, when browsing an archive inside an archive.
    pub parents: Vec<Layer>,
    pub title: String,
    pub password: Option<String>,
    pub status: Status,
    pub listing: Option<Arc<Listing>>,
    pub tree: Arc<ArchiveTree>,
    pub cwd: String,
    pub fs_entries: Vec<FsEntry>,
    pub items: Vec<Item>,
    pub sort: (Heading, bool),
    pub folders_first: bool,
    pub single_click: bool,
    pub show_hidden: bool,
    /// Text of the location bar while it is being edited.
    pub location_input: Option<String>,
    /// Item to select once the folder has been listed, such as the archive we left.
    pub select_after_load: Option<PathBuf>,
    /// Recursive filter on item names; empty when not searching.
    pub search: String,
    pub password_input: String,
    pub password_hidden: bool,
    /// The password typed in the unlock bar was wrong.
    pub unlock_error: bool,
    /// A password typed in the unlock bar is being checked.
    pub checking_password: bool,
    /// Private folder that files are extracted to so they can be opened.
    pub temp_dir: Option<Arc<tempfile::TempDir>>,
    pub scrollable_id: widget::Id,
    pub password_id: widget::Id,
    pub location_id: widget::Id,
    list_id: widget::Id,
    view_id: widget::Id,
    anchor: Option<usize>,
    hovered: Option<usize>,
    viewport: Option<(f32, f32)>,
    /// The list columns, shared by all tabs through the config.
    pub columns: Vec<Column>,
    pub column_drag: Option<ColumnDrag>,
    /// Width of the header the last time it was drawn, to lay columns out in updates.
    list_width: std::cell::Cell<f32>,
    pub view: View,
    pub icon_sizes: IconSizes,
    /// Width of the item area the last time it was drawn.
    view_width: std::cell::Cell<f32>,
    /// The 7-Zip binary, to extract items dragged out of the archive.
    pub seven_zip: Option<PathBuf>,
    /// The left button went down on an item: moving now drags the selection.
    press_on_item: bool,
    /// A click on an item of a larger selection selects only it when released,
    /// unless the selection was dragged instead, as in COSMIC Files.
    pending_select_only: Option<usize>,
}

impl Tab {
    fn empty(folders_first: bool, single_click: bool, show_hidden: bool) -> Self {
        Self {
            mode: Mode::Folder,
            dir: PathBuf::from("/"),
            path: PathBuf::new(),
            parents: Vec::new(),
            title: String::new(),
            password: None,
            status: Status::Loading,
            listing: None,
            tree: Arc::default(),
            cwd: String::new(),
            fs_entries: Vec::new(),
            items: Vec::new(),
            sort: (Heading::Name, true),
            folders_first,
            single_click,
            show_hidden,
            location_input: None,
            select_after_load: None,
            search: String::new(),
            password_input: String::new(),
            password_hidden: true,
            unlock_error: false,
            checking_password: false,
            temp_dir: None,
            scrollable_id: widget::Id::unique(),
            password_id: widget::Id::unique(),
            location_id: widget::Id::unique(),
            list_id: widget::Id::unique(),
            view_id: widget::Id::unique(),
            anchor: None,
            hovered: None,
            viewport: None,
            columns: Column::defaults(),
            column_drag: None,
            list_width: std::cell::Cell::new(800.0),
            view: View::List,
            icon_sizes: IconSizes::default(),
            view_width: std::cell::Cell::new(800.0),
            seven_zip: None,
            press_on_item: false,
            pending_select_only: None,
        }
    }

    /// A tab browsing the folder `dir`. It shows nothing until [`Tab::set_folder_entries`].
    pub fn new_folder(
        dir: PathBuf,
        folders_first: bool,
        single_click: bool,
        show_hidden: bool,
    ) -> Self {
        let mut tab = Self::empty(folders_first, single_click, show_hidden);
        tab.set_folder(dir);
        tab
    }

    /// A tab showing the archive at `path`. It shows nothing until [`Tab::set_listing`].
    pub fn new_archive(
        path: PathBuf,
        folders_first: bool,
        single_click: bool,
        show_hidden: bool,
    ) -> Self {
        let mut tab = Self::empty(folders_first, single_click, show_hidden);
        tab.set_archive(path);
        tab
    }

    fn toggle_sort(&mut self, heading: Heading) {
        self.sort = if self.sort.0 == heading {
            (heading, !self.sort.1)
        } else {
            // Sizes and dates read best largest and newest first
            (heading, heading == Heading::Name)
        };
        self.sort_items();
    }

    /// The columns shown in a header `available` wide, with their widths, and
    /// whether the list is too narrow for more than the name and size.
    fn column_layout(&self, available: f32) -> (bool, Vec<(Heading, f32)>) {
        // Narrow windows show the name and size only, whatever the column widths
        let condensed = available < NAME_MIN_WIDTH + SIZE_WIDTH + PACKED_WIDTH + MODIFIED_WIDTH;
        let visible: Vec<Column> = self
            .columns
            .iter()
            .filter(|c| match c.heading {
                Heading::Name | Heading::Size => true,
                Heading::Packed => !condensed && self.is_archive(),
                Heading::Modified => !condensed,
            })
            .copied()
            .collect();
        let gaps = COLUMN_GAP * visible.len().saturating_sub(1) as f32;
        let fixed: f32 = visible.iter().filter_map(|c| c.width).map(f32::from).sum();
        let flexible = visible.iter().filter(|c| c.width.is_none()).count().max(1);
        let share = (available - gaps - fixed) / flexible as f32;
        let mut widths: Vec<(Heading, f32)> = visible
            .iter()
            .map(|c| {
                let width = c.width.map_or(share, f32::from);
                (c.heading, width.max(Column::min_width(c.heading)))
            })
            .collect();

        // Too wide for the window: shrink the last column, which fills the rest of
        // the row, then the name, then the others from the right, never below their
        // minimum
        let mut overflow = widths.iter().map(|(_, w)| w).sum::<f32>() + gaps - available;
        let order = widths
            .len()
            .checked_sub(1)
            .into_iter()
            .chain(widths.iter().position(|(h, _)| *h == Heading::Name))
            .chain((0..widths.len()).rev());
        for i in order {
            if overflow <= 0.0 {
                break;
            }
            let (heading, width) = &mut widths[i];
            let spare = (*width - Column::min_width(*heading)).max(0.0);
            let cut = spare.min(overflow);
            *width -= cut;
            overflow -= cut;
        }
        (condensed, widths)
    }

    fn column_drag_move(&mut self, x: f32) {
        let Some(drag) = &mut self.column_drag else {
            return;
        };
        let origin = *drag.origin.get_or_insert(x);
        let delta = x - origin;
        if !drag.moved && delta.abs() < DRAG_THRESHOLD {
            return;
        }
        drag.moved = true;
        let drag = *drag;
        match drag.kind {
            ColumnDragKind::Resize(heading) => {
                let width = (drag.start_width + delta).clamp(Column::min_width(heading), 2000.0);
                if let Some(column) = self.columns.iter_mut().find(|c| c.heading == heading) {
                    column.width = Some(width.round() as u16);
                }
            }
            ColumnDragKind::Move(heading) => {
                // Swap with a neighbour once the heading is dragged past its middle
                let (_, layout) = self.column_layout(self.list_width.get());
                let Some(pos) = layout.iter().position(|(h, _)| *h == heading) else {
                    return;
                };
                let neighbour = if delta > 0.0 {
                    layout.get(pos + 1)
                } else {
                    pos.checked_sub(1).and_then(|p| layout.get(p))
                };
                let Some(&(other, width)) = neighbour else {
                    return;
                };
                let step = width + COLUMN_GAP;
                if delta.abs() > step / 2.0 {
                    let a = self.columns.iter().position(|c| c.heading == heading);
                    let b = self.columns.iter().position(|c| c.heading == other);
                    if let (Some(a), Some(b)) = (a, b) {
                        self.columns.swap(a, b);
                    }
                    if let Some(drag) = &mut self.column_drag {
                        drag.origin = Some(origin + step.copysign(delta));
                    }
                }
            }
        }
    }

    /// Forgets the scroll position; the caller scrolls the list back to the top.
    fn reset_scroll(&mut self) {
        self.viewport = self.viewport.map(|(_, height)| (0.0, height));
    }

    /// Scrolls so the item at `index` is near the top third of the list.
    fn scroll_to_index(&mut self, index: usize) -> Command {
        let height = self.viewport.map_or(600.0, |(_, h)| h);
        let (top, _) = self.item_span(index);
        let y = (top - height / 3.0).max(0.0);
        self.viewport = Some((y, height));
        Command::ScrollTo(y)
    }

    fn reset_view(&mut self) {
        self.reset_scroll();
        self.unlock_error = false;
        self.status = Status::Loading;
        self.search.clear();
        self.items.clear();
        self.anchor = None;
        self.hovered = None;
        self.location_input = None;
    }

    /// Switches to browsing the folder `dir`; the app then lists it.
    pub fn set_folder(&mut self, dir: PathBuf) {
        self.parents.clear();
        self.title = folder_title(&dir);
        self.mode = Mode::Folder;
        self.dir = dir;
        self.fs_entries.clear();
        self.reset_view();
    }

    /// Switches to the archive at `path`; the app then lists it.
    pub fn set_archive(&mut self, path: PathBuf) {
        if self.path != path || !self.parents.is_empty() {
            self.parents.clear();
            self.password = None;
            self.password_input.clear();
            self.temp_dir = None;
            self.cwd.clear();
        }
        self.title = folder::display_name(&path);
        self.mode = Mode::Archive;
        self.path = path;
        self.listing = None;
        self.tree = Arc::default();
        self.reset_view();
    }

    /// Shows a folder listing. Returns where to scroll to show the item to select.
    pub fn set_folder_entries(&mut self, result: Result<Vec<FsEntry>, String>) -> Option<Command> {
        match result {
            Ok(entries) => {
                self.fs_entries = entries;
                self.status = Status::Ready;
                self.rebuild_items();
                if let Some(select) = self.select_after_load.take()
                    && let Some(index) = self
                        .items
                        .iter()
                        .position(|i| i.fs_path.as_deref() == Some(select.as_path()))
                {
                    self.select_only(index);
                    return Some(self.scroll_to_index(index));
                }
                None
            }
            Err(err) => {
                self.status = Status::Error(err);
                None
            }
        }
    }

    /// Whether the tab shows an archive rather than a folder on disk.
    pub fn is_archive(&self) -> bool {
        self.mode == Mode::Archive
    }

    /// Whether this is an archive inside another archive.
    pub fn is_nested(&self) -> bool {
        !self.parents.is_empty()
    }

    /// Goes into the inner archive at `file`, extracted from the item `entered` into the
    /// private folder `child_dir`. The app then lists it.
    pub fn enter_nested(&mut self, file: PathBuf, entered: String, child_dir: PathBuf) {
        let title = file_name(&entered).to_string();
        self.parents.push(Layer {
            path: std::mem::replace(&mut self.path, file),
            title: std::mem::replace(&mut self.title, title),
            cwd: std::mem::take(&mut self.cwd),
            password: self.password.take(),
            listing: self.listing.take(),
            tree: std::mem::take(&mut self.tree),
            entered,
            child_dir,
        });
        self.password_input.clear();
        self.reset_view();
    }

    /// Goes back out to the outer archive, selecting the inner archive in it.
    fn leave_nested(&mut self) -> bool {
        let Some(layer) = self.parents.pop() else {
            return false;
        };
        // The inner archive's copy is not needed any more
        let _ = std::fs::remove_dir_all(&layer.child_dir);
        self.path = layer.path;
        self.title = layer.title;
        self.cwd = layer.cwd;
        self.password = layer.password;
        self.listing = layer.listing;
        self.tree = layer.tree;
        self.reset_view();
        self.status = if self.listing.is_some() {
            Status::Ready
        } else {
            Status::Loading
        };
        self.rebuild_items();
        if let Some(index) = self.items.iter().position(|i| i.path == layer.entered) {
            self.select_only(index);
        }
        true
    }

    /// Whether the contents are loaded and can be acted on.
    pub fn is_ready(&self) -> bool {
        self.status == Status::Ready && (self.mode == Mode::Folder || self.listing.is_some())
    }

    /// Whether items can be added, renamed and deleted inside the archive.
    pub fn is_writable(&self) -> bool {
        // An inner archive is a private copy, changes to it would be lost
        self.is_archive()
            && !self.is_nested()
            && self.is_ready()
            && self.listing.as_ref().is_some_and(|l| l.is_writable())
    }

    /// Selected files and folders on disk, in folder mode.
    pub fn selected_fs_paths(&self) -> Vec<PathBuf> {
        self.selected().filter_map(|i| i.fs_path.clone()).collect()
    }

    /// Selected archives on disk, in folder mode.
    pub fn selected_archives(&self) -> Vec<PathBuf> {
        self.selected()
            .filter(|i| i.is_archive)
            .filter_map(|i| i.fs_path.clone())
            .collect()
    }

    /// The folder on disk that holds what this tab shows.
    pub fn containing_dir(&self) -> PathBuf {
        match self.mode {
            Mode::Folder => self.dir.clone(),
            Mode::Archive => self
                .parents
                .first()
                .map_or(&self.path, |outer| &outer.path)
                .parent()
                .map_or_else(|| PathBuf::from("/"), Path::to_path_buf),
        }
    }

    /// The full location as typed in the location bar.
    pub fn location_text(&self) -> String {
        match self.mode {
            Mode::Folder => self.dir.display().to_string(),
            Mode::Archive => {
                let mut text = match self.parents.first() {
                    Some(outer) => outer.path.display().to_string(),
                    None => self.path.display().to_string(),
                };
                for layer in &self.parents {
                    text.push('/');
                    text.push_str(&layer.entered);
                }
                if !self.cwd.is_empty() {
                    text.push('/');
                    text.push_str(&self.cwd);
                }
                text
            }
        }
    }

    /// Shows an archive listing, or why the archive could not be listed.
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

    /// The selected rows, in display order.
    pub fn selected(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|item| item.selected)
    }

    pub fn selected_count(&self) -> usize {
        self.selected().count()
    }

    /// Normalized archive paths of the selected items.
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

    /// Like [`Tab::selected_command_paths`], adding the other volumes of any selected
    /// split archive, so extracting one volume brings the whole set.
    pub fn selected_command_paths_with_volumes(&self) -> Vec<String> {
        let mut paths = self.selected_command_paths();
        let Some(listing) = &self.listing else {
            return paths;
        };
        for item in self.selected().filter(|i| !i.is_dir) {
            let dir = parent(&item.path);
            let Some(node) = self.tree.get(dir) else {
                continue;
            };
            let siblings: Vec<String> = node
                .files
                .iter()
                .map(|&i| file_name(&listing.entries[i].path).to_string())
                .collect();
            if let Some((_, members)) = crate::archive::volume_set(&siblings, &item.name) {
                for member in members {
                    let member_path = join(dir, &member);
                    if let Some(entry) = listing.entries.iter().find(|e| e.path == member_path)
                        && !paths.contains(&entry.raw_path)
                    {
                        paths.push(entry.raw_path.clone());
                    }
                }
            }
        }
        paths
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

    /// This tab's private folder for extracted files, created on first use.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the folder cannot be created.
    pub fn temp_root(&mut self) -> std::io::Result<PathBuf> {
        let dir = match &self.temp_dir {
            Some(dir) => dir,
            None => {
                // Inner archives can be gigabytes: keep them in the cache folder on
                // disk rather than /tmp, which is often in memory
                let dir = tempfile::Builder::new()
                    .prefix("open-")
                    .tempdir_in(folder::cache_dir()?)?;
                self.temp_dir.insert(Arc::new(dir))
            }
        };
        Ok(dir.path().to_path_buf())
    }

    /// Goes to the archive folder `path`, if it exists.
    pub fn change_dir(&mut self, path: String) {
        if self.tree.is_dir(&path) {
            self.reset_scroll();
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

    /// Filters the rows by `search`, through all folders; empty shows the folder.
    pub fn set_search(&mut self, search: String) {
        if self.search != search {
            self.reset_scroll();
            self.search = search;
            self.anchor = None;
            self.rebuild_items();
        }
    }

    /// Applies the browsing settings, rebuilding or resorting the rows as needed.
    pub fn set_options(&mut self, folders_first: bool, single_click: bool, show_hidden: bool) {
        self.single_click = single_click;
        let resort = self.folders_first != folders_first;
        self.folders_first = folders_first;
        if self.show_hidden != show_hidden {
            self.show_hidden = show_hidden;
            self.rebuild_items();
        } else if resort {
            self.sort_items();
        }
    }

    /// Size of the icons in the current view and zoom.
    pub fn icon_size(&self) -> u16 {
        self.icon_sizes.icon_size(self.view)
    }

    fn item_icon(name: &str, is_dir: bool, size: u16) -> icon::Handle {
        if is_dir {
            mime_icon::folder_icon(size)
        } else {
            mime_icon::mime_icon(mime_icon::mime_for_name(name), size)
        }
    }

    /// What dragging the selection out of the window hands over, if it can be
    /// dragged now: the press was on an item, and archive items can be extracted.
    pub fn drag_source(&self) -> Option<crate::drag::DragSource> {
        if !self.press_on_item || self.selected_count() == 0 {
            return None;
        }
        if !self.is_archive() {
            let paths = self.selected_fs_paths();
            return (!paths.is_empty()).then_some(crate::drag::DragSource::Files(paths));
        }
        let listing = self.listing.as_ref()?;
        if self.needs_password_for_selection() {
            // Nothing could be extracted for the drop
            return None;
        }
        let base = self.selection_parent();
        let names = self
            .selected()
            .map(|i| {
                let relative = i.path.strip_prefix(base.as_str()).unwrap_or(&i.path);
                relative.trim_start_matches('/').to_string()
            })
            .collect();
        Some(crate::drag::DragSource::Archive(
            crate::drag::ArchiveItems {
                bin: self.seven_zip.clone()?,
                archive: self.path.clone(),
                password: self.password.clone(),
                tarball: listing.is_tarball(),
                entries: self.selected_command_paths_with_volumes(),
                strip_prefix: base,
                names,
                temp_root: None,
            },
        ))
    }

    /// The item area, from which the selection can be dragged into other apps. It
    /// is always wrapped, so its widget state (scrolling) survives the selection.
    fn draggable<'a>(&'a self, content: Element<'a, Message>) -> Element<'a, Message> {
        let mut source = widget::DndSource::<Message, crate::drag::DragData>::with_id(
            content,
            widget::Id::new("item-drag"),
        )
        .action(cosmic::iced::clipboard::dnd::DndAction::Copy)
        .on_start(Some(Message::DragStarted))
        .on_finish(Some(Message::DragEnded))
        .on_cancel(Some(Message::DragEnded));
        if let Some(drag) = self.drag_source() {
            source = source.drag_content(move || crate::drag::DragData::start(&drag));
        }
        source.into()
    }

    /// Looks every icon up again, after the icon theme changed.
    pub fn refresh_icons(&mut self) {
        let size = self.icon_size();
        for item in &mut self.items {
            item.icon = Self::item_icon(&item.name, item.is_dir, size);
        }
    }

    /// Switches between list and grid, or zooms. Icons are looked up again at
    /// the new size, so they stay sharp.
    pub fn set_view(&mut self, view: View, icon_sizes: IconSizes) {
        if self.view == view && self.icon_sizes == icon_sizes {
            return;
        }
        let old_size = self.icon_size();
        self.view = view;
        self.icon_sizes = icon_sizes;
        let size = self.icon_size();
        if size != old_size {
            for item in &mut self.items {
                item.icon = Self::item_icon(&item.name, item.is_dir, size);
            }
        }
    }

    fn fs_item(entry: &FsEntry, icon_size: u16) -> Item {
        let is_archive = !entry.is_dir && folder::is_archive_name(&entry.name);
        let icon = Self::item_icon(&entry.name, entry.is_dir, icon_size);
        Item {
            name: entry.name.clone(),
            path: entry.name.clone(),
            fs_path: Some(entry.path.clone()),
            is_archive,
            is_dir: entry.is_dir,
            size: entry.size,
            packed_size: None,
            modified: entry.modified.clone(),
            entry: None,
            children: entry.children,
            encrypted: false,
            icon,
            selected: false,
        }
    }

    fn dir_item(&self, path: &str) -> Item {
        let node = self.tree.get(path);
        let entry = node.and_then(|n| n.entry);
        let listing_entry = entry.and_then(|i| self.listing.as_ref()?.entries.get(i));
        Item {
            name: file_name(path).to_string(),
            path: path.to_string(),
            fs_path: None,
            is_archive: false,
            is_dir: true,
            size: node.map_or(0, |n| n.size),
            packed_size: None,
            modified: listing_entry.and_then(|e| e.modified.clone()),
            entry,
            children: Some(self.tree.child_count(path)),
            encrypted: false,
            icon: mime_icon::folder_icon(self.icon_size()),
            selected: false,
        }
    }

    fn file_item(&self, index: usize) -> Option<Item> {
        let entry = self.listing.as_ref()?.entries.get(index)?;
        let name = file_name(&entry.path).to_string();
        let icon = mime_icon::mime_icon(mime_icon::mime_for_name(&name), self.icon_size());
        Some(Item {
            name,
            path: entry.path.clone(),
            fs_path: None,
            is_archive: false,
            is_dir: false,
            size: entry.size,
            packed_size: entry.packed_size,
            modified: entry.modified.clone(),
            entry: Some(index),
            children: None,
            encrypted: entry.encrypted,
            icon,
            selected: false,
        })
    }

    /// Recomputes the rows for the current folder or search, keeping the selection.
    pub fn rebuild_items(&mut self) {
        let selected: HashSet<String> = self.selected().map(|i| i.path.clone()).collect();
        let mut items = Vec::new();

        if self.mode == Mode::Folder {
            let term = self.search.to_lowercase();
            items.extend(
                self.fs_entries
                    .iter()
                    .filter(|e| self.show_hidden || !e.hidden)
                    .filter(|e| term.is_empty() || e.name.to_lowercase().contains(&term))
                    .map(|e| Self::fs_item(e, self.icon_size())),
            );
        } else if let Some(listing) = self.listing.clone() {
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
                // Folders show how many items they hold, and sort by it
                Heading::Size if a.is_dir && b.is_dir => a.children.cmp(&b.children),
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
        if let Some(fs_path) = item.fs_path.clone() {
            return if item.is_dir {
                self.set_folder(fs_path);
                vec![Command::Reload, Command::ScrollTo(0.0)]
            } else if item.is_archive {
                self.set_archive(fs_path);
                vec![Command::Reload, Command::ScrollTo(0.0)]
            } else {
                vec![Command::OpenFile(fs_path)]
            };
        }
        if item.is_dir {
            let path = item.path.clone();
            self.change_dir(path);
            vec![Command::ScrollTo(0.0)]
        } else if folder::is_archive_name(&item.name) {
            vec![Command::OpenNested(item.path.clone())]
        } else {
            vec![Command::OpenEntry(item.path.clone())]
        }
    }

    /// Height of a list row, its separator line included.
    fn row_height(&self) -> f32 {
        let space_xxs = theme::spacing().space_xxs;
        f32::from(self.icon_sizes.icon_size(View::List) + 2 * space_xxs) + 1.0
    }

    /// Width and height of a grid cell, and the room between rows.
    fn grid_cell(&self) -> (f32, f32, f32) {
        let cosmic_theme::Spacing {
            space_xxxs,
            space_xxs,
            ..
        } = theme::spacing();
        let icon = f32::from(self.grid_icon_size());
        // Two lines of name below the icon
        let text_height = 2.0 * 20.0;
        let width = (icon + 6.0 * f32::from(space_xxs)).max(128.0);
        let height = icon + text_height + 4.0 * f32::from(space_xxxs) + f32::from(space_xxs);
        (width, height, f32::from(space_xxs))
    }

    /// Grid cells per row in an item area `width` wide, and the room inside its padding.
    fn grid_columns_for(&self, width: f32) -> (usize, f32) {
        let (cell_width, _, spacing) = self.grid_cell();
        let available = (width - 2.0 * f32::from(theme::spacing().space_s)).max(cell_width);
        let columns = (((available + spacing) / (cell_width + spacing)) as usize).max(1);
        (columns, available)
    }

    fn grid_columns(&self) -> usize {
        self.grid_columns_for(self.view_width.get()).0
    }

    /// Scrolls to the first selected item, or the top, after the view or zoom changed.
    pub fn scroll_to_selection(&mut self) -> Command {
        match self.items.iter().position(|i| i.selected) {
            Some(index) => self.scroll_to_index(index),
            None => {
                self.reset_scroll();
                Command::ScrollTo(0.0)
            }
        }
    }

    fn grid_icon_size(&self) -> u16 {
        self.icon_sizes.icon_size(View::Grid)
    }

    /// Top and bottom of the item at `index` in the scrolled content.
    fn item_span(&self, index: usize) -> (f32, f32) {
        match self.view {
            View::List => {
                let row_height = self.row_height();
                let top = index as f32 * row_height;
                (top, top + row_height)
            }
            View::Grid => {
                let (_, cell_height, spacing) = self.grid_cell();
                let row = index / self.grid_columns();
                let top = row as f32 * (cell_height + spacing) + spacing;
                (top, top + cell_height)
            }
        }
    }

    /// Keeps the item at `index` inside the visible part of the list.
    fn scroll_to_item(&self, index: usize) -> Option<Command> {
        let (offset, height) = self.viewport?;
        let (top, bottom) = self.item_span(index);
        if top < offset {
            Some(Command::ScrollTo(top))
        } else if bottom > offset + height {
            Some(Command::ScrollTo(bottom - height))
        } else {
            None
        }
    }

    /// Moves the selection `step` items forward or back: one in the list, a row
    /// or one item in the grid.
    fn move_selection(&mut self, down: bool, step: usize, extend: bool) -> Vec<Command> {
        if self.items.is_empty() || step == 0 {
            return Vec::new();
        }
        let last_selected = if down {
            self.items.iter().rposition(|i| i.selected)
        } else {
            self.items.iter().position(|i| i.selected)
        };
        let next = match last_selected {
            None => 0,
            Some(i) if down => (i + step).min(self.items.len() - 1),
            Some(i) => i.saturating_sub(step),
        };
        if extend {
            self.items[next].selected = true;
        } else {
            self.select_only(next);
        }
        self.scroll_to_item(next).into_iter().collect()
    }

    /// Handles `message`; returns what the app has to do as a result.
    pub fn update(&mut self, message: Message, modifiers: Modifiers) -> Vec<Command> {
        let mut commands = Vec::new();
        match message {
            Message::Click(None) => {
                self.press_on_item = false;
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
                self.press_on_item = true;
                self.pending_select_only = None;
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
                } else if self.items[index].selected && self.selected_count() > 1 {
                    // Maybe the start of dragging the whole selection
                    self.pending_select_only = Some(index);
                    self.anchor = Some(index);
                } else {
                    self.select_only(index);
                    if self.single_click {
                        commands.extend(self.activate(index));
                    }
                }
            }
            Message::ClickRelease(index) => {
                self.press_on_item = false;
                if self.pending_select_only.take() == Some(index) && index < self.items.len() {
                    self.select_only(index);
                }
            }
            Message::PressEnded | Message::DragEnded => {
                self.press_on_item = false;
                self.pending_select_only = None;
            }
            Message::DragStarted => self.pending_select_only = None,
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
            Message::EditLocation(input) => {
                if self.location_input.is_none() && input.is_some() {
                    commands.push(Command::FocusLocation);
                }
                self.location_input = input;
            }
            Message::EditLocationSubmit => {
                if let Some(input) = self.location_input.take() {
                    let input = input.trim();
                    if !input.is_empty() {
                        commands.push(Command::Navigate(folder::expand_home(input)));
                    }
                }
            }
            Message::GoToLayer(depth, cwd) => {
                while self.parents.len() > depth && self.leave_nested() {}
                self.change_dir(cwd);
                commands.push(Command::ScrollTo(0.0));
            }
            Message::GoToFolder(dir) => {
                self.set_folder(dir);
                commands.push(Command::Reload);
                commands.push(Command::ScrollTo(0.0));
            }
            Message::GoUp => {
                if !self.search.is_empty() {
                    self.set_search(String::new());
                } else if self.mode == Mode::Folder {
                    if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
                        self.select_after_load = Some(self.dir.clone());
                        self.set_folder(parent);
                        commands.push(Command::Reload);
                        commands.push(Command::ScrollTo(0.0));
                    }
                } else if self.cwd.is_empty() && self.is_nested() {
                    self.leave_nested();
                    if let Some(index) = self.items.iter().position(|i| i.selected) {
                        commands.push(self.scroll_to_index(index));
                    }
                } else if self.cwd.is_empty() {
                    // Leave the archive for the folder it is in, like 7-Zip
                    let archive = self.path.clone();
                    self.select_after_load = Some(archive);
                    self.set_folder(self.containing_dir());
                    commands.push(Command::Reload);
                    commands.push(Command::ScrollTo(0.0));
                } else {
                    let previous = self.cwd.clone();
                    self.change_dir(parent(&previous).to_string());
                    // Select the folder we came from
                    if let Some(index) = self.items.iter().position(|i| i.path == previous) {
                        self.select_only(index);
                        commands.push(self.scroll_to_index(index));
                    }
                }
            }
            Message::ItemDown | Message::ItemUp => {
                let step = match self.view {
                    View::List => 1,
                    View::Grid => self.grid_columns(),
                };
                let down = matches!(message, Message::ItemDown);
                commands.extend(self.move_selection(down, step, modifiers.shift()));
            }
            Message::ItemLeft | Message::ItemRight if self.view == View::Grid => {
                let right = matches!(message, Message::ItemRight);
                commands.extend(self.move_selection(right, 1, modifiers.shift()));
            }
            Message::ItemLeft | Message::ItemRight => {}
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
                    // Several items: open the files, folders would replace each other
                    for index in selected {
                        let item = &self.items[index];
                        let command = match &item.fs_path {
                            Some(path) if item.is_archive => {
                                Some(Command::OpenArchiveTab(path.clone()))
                            }
                            Some(path) if !item.is_dir => Some(Command::OpenFile(path.clone())),
                            None if !item.is_dir => Some(Command::OpenEntry(item.path.clone())),
                            _ => None,
                        };
                        commands.extend(command);
                    }
                }
            }
            Message::PasswordInput(input) => self.password_input = input,
            Message::PasswordVisible => self.password_hidden = !self.password_hidden,
            Message::UnlockFiles => {
                if !self.password_input.is_empty() && !self.checking_password {
                    self.checking_password = true;
                    self.unlock_error = false;
                    commands.push(Command::CheckPassword(self.password_input.clone()));
                }
            }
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
            Message::ToggleSort(heading) => self.toggle_sort(heading),
            Message::ColumnPress(kind) => {
                let (_, layout) = self.column_layout(self.list_width.get());
                let start_width = match kind {
                    ColumnDragKind::Resize(heading) => {
                        // Keep the name as wide as it is now, so the handle follows
                        // the pointer and the last column gives up the room
                        for column in &mut self.columns {
                            if column.width.is_none()
                                && let Some((_, w)) =
                                    layout.iter().find(|(h, _)| *h == column.heading)
                            {
                                column.width = Some(w.round() as u16);
                            }
                        }
                        layout
                            .iter()
                            .find(|(h, _)| *h == heading)
                            .map_or(0.0, |(_, w)| *w)
                    }
                    ColumnDragKind::Move(_) => 0.0,
                };
                self.column_drag = Some(ColumnDrag {
                    kind,
                    origin: None,
                    start_width,
                    moved: false,
                });
            }
            Message::ColumnDragMove(x) => self.column_drag_move(x),
            Message::ColumnDragEnd => {
                if let Some(drag) = self.column_drag.take() {
                    if drag.moved {
                        commands.push(Command::SaveColumns(self.columns.clone()));
                    } else if let ColumnDragKind::Move(heading) = drag.kind {
                        // A click on a heading
                        self.toggle_sort(heading);
                    }
                }
            }
            Message::Surface(action) => commands.push(Command::Surface(action)),
        }
        commands
    }

    /// Title shown for the current location.
    pub fn location_title(&self) -> String {
        if self.mode == Mode::Folder || self.cwd.is_empty() {
            self.title.clone()
        } else {
            format!("{} — {}", file_name(&self.cwd), self.title)
        }
    }

    /// Breadcrumbs: the folders on disk, then the archive and the folders inside it.
    fn crumbs(&self) -> Vec<(String, Message)> {
        const MAX_FOLDER_CRUMBS: usize = 4;
        let mut crumbs = Vec::new();
        let dir = self.containing_dir();
        let home = dirs::home_dir();
        let mut folders: Vec<(String, PathBuf)> = Vec::new();
        for ancestor in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if home.as_deref() == Some(ancestor) {
                folders.clear();
                folders.push((fl!("home"), ancestor.to_path_buf()));
            } else if ancestor.parent().is_none() {
                folders.push((fl!("filesystem"), ancestor.to_path_buf()));
            } else {
                let name = ancestor.file_name().unwrap_or_default().to_string_lossy();
                folders.push((name.into_owned(), ancestor.to_path_buf()));
            }
        }
        // In an archive, show fewer folders so the archive's own path has room
        let max = match (self.is_archive(), self.is_nested()) {
            // Inside an inner archive the archive chain needs the room
            (_, true) => 0,
            (true, false) => 1,
            (false, false) => MAX_FOLDER_CRUMBS,
        };
        // Hiding a single folder behind "…" saves nothing: show it
        if folders.len() > max + 1 {
            let cut = folders.len() - max;
            // "…" opens the deepest folder that is hidden
            let before = folders[folders.len() - 1 - max].1.clone();
            folders.drain(..cut);
            crumbs.push(("…".to_string(), Message::GoToFolder(before)));
        }
        crumbs.extend(
            folders
                .into_iter()
                .map(|(label, path)| (label, Message::GoToFolder(path))),
        );

        if self.is_archive() {
            // Outer archives and the folders the inner archive sits in
            for (depth, layer) in self.parents.iter().enumerate() {
                crumbs.push((
                    layer.title.clone(),
                    Message::GoToLayer(depth, String::new()),
                ));
                let mut path = String::new();
                for part in parent(&layer.entered).split('/').filter(|p| !p.is_empty()) {
                    path = join(&path, part);
                    crumbs.push((part.to_string(), Message::GoToLayer(depth, path.clone())));
                }
            }
            crumbs.push((self.title.clone(), Message::GoTo(String::new())));
            let mut path = String::new();
            for part in self.cwd.split('/').filter(|p| !p.is_empty()) {
                path = join(&path, part);
                crumbs.push((part.to_string(), Message::GoTo(path.clone())));
            }
        }
        crumbs
    }

    /// Whether the archive's files are encrypted and no password is known yet.
    pub fn files_locked(&self) -> bool {
        self.is_archive()
            && self.password.is_none()
            && self
                .listing
                .as_ref()
                .is_some_and(|l| l.entries.iter().any(|e| e.encrypted))
    }

    /// Result of checking a password typed in the unlock bar.
    pub fn password_checked(&mut self, password: String, ok: bool) {
        self.checking_password = false;
        self.unlock_error = !ok;
        if ok {
            self.password = Some(password);
            self.password_input.clear();
        }
    }

    /// Bar above the list asking for the password of encrypted files.
    fn unlock_bar(&self) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxs, space_s, ..
        } = theme::spacing();
        let mut row = widget::row::with_capacity(5)
            .align_y(Alignment::Center)
            .spacing(space_s);
        row = row.push(
            icon::from_name("system-lock-screen-symbolic")
                .size(16)
                .icon(),
        );
        row = row.push(
            widget::text::body(if self.unlock_error {
                fl!("wrong-password")
            } else {
                fl!("files-locked")
            })
            .width(Length::Fill),
        );
        let mut input = widget::secure_input(
            fl!("password"),
            self.password_input.as_str(),
            Some(Message::PasswordVisible),
            self.password_hidden,
        )
        .id(self.password_id.clone())
        .width(Length::Fixed(240.0));
        if !self.checking_password {
            input = input
                .on_input(Message::PasswordInput)
                .on_submit(|_| Message::UnlockFiles);
        }
        row = row.push(input);
        row = row.push(
            widget::button::suggested(fl!("unlock")).on_press_maybe(
                (!self.password_input.is_empty() && !self.checking_password)
                    .then_some(Message::UnlockFiles),
            ),
        );
        widget::container(
            widget::layer_container(row)
                .layer(cosmic_theme::Layer::Primary)
                .padding([space_xxs, space_s])
                .class(theme::Container::Card),
        )
        .padding([0, space_s, space_xxs, space_s])
        .into()
    }

    fn location_view(&self) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxs, space_s, ..
        } = theme::spacing();

        let mut row = widget::row::with_capacity(16)
            .align_y(Alignment::Center)
            .spacing(space_xxs)
            .padding([space_xxs, space_s]);

        let can_go_up = !self.search.is_empty() || self.is_archive() || self.dir.parent().is_some();
        let mut up =
            widget::button::icon(icon::from_name("go-up-symbolic").size(16)).padding(space_xxs);
        if can_go_up {
            up = up.on_press(Message::GoUp);
        }
        row = row.push(widget::tooltip(
            up,
            widget::text::body(fl!("go-up")),
            widget::tooltip::Position::Bottom,
        ));

        if let Some(input) = &self.location_input {
            row = row.push(
                widget::text_input("", input.as_str())
                    .id(self.location_id.clone())
                    .on_input(|input| Message::EditLocation(Some(input)))
                    .on_submit(|_| Message::EditLocationSubmit)
                    .width(Length::Fill),
            );
            row = row.push(
                widget::button::icon(icon::from_name("window-close-symbolic").size(16))
                    .padding(space_xxs)
                    .on_press(Message::EditLocation(None)),
            );
            return row.into();
        }

        if self.search.is_empty() {
            let crumbs = self.crumbs();
            let count = crumbs.len();
            let mut path = widget::row::with_capacity(count * 2).align_y(Alignment::Center);
            for (i, (label, message)) in crumbs.into_iter().enumerate() {
                if i > 0 {
                    path = path.push(icon::from_name("go-next-symbolic").size(16).icon());
                }
                let label = short_label(&label);
                if i + 1 == count {
                    path = path.push(
                        widget::container(widget::text::heading(label).wrapping(Wrapping::None))
                            .padding([0, space_xxs]),
                    );
                } else {
                    path = path.push(
                        widget::button::custom(widget::text::body(label).wrapping(Wrapping::None))
                            .class(cosmic::theme::Button::Text)
                            .padding([0, space_xxs])
                            .on_press(message),
                    );
                }
            }
            // Never wrapped: when the path is too long it scrolls, showing its end,
            // where the current folder is
            row = row.push(
                widget::scrollable(path)
                    .direction(cosmic::iced::widget::scrollable::Direction::Horizontal(
                        cosmic::iced::widget::scrollable::Scrollbar::new()
                            .width(0)
                            .scroller_width(0),
                    ))
                    .anchor_right()
                    .width(Length::Fill),
            );
        } else {
            row = row.push(widget::text::heading(fl!("search")));
            row = row.push(widget::space::horizontal());
        }

        if self.is_archive() && self.listing.is_some() && !self.is_writable() {
            row = row.push(widget::tooltip(
                icon::from_name("changes-prevent-symbolic").size(16).icon(),
                widget::text::body(if self.is_nested() {
                    fl!("read-only-nested")
                } else {
                    fl!("read-only-tooltip")
                }),
                widget::tooltip::Position::Bottom,
            ));
        }

        row = row.push(widget::tooltip(
            widget::button::icon(icon::from_name("edit-symbolic").size(16))
                .padding(space_xxs)
                .on_press(Message::EditLocation(Some(self.location_text()))),
            widget::text::body(fl!("edit-location")),
            widget::tooltip::Position::Bottom,
        ));

        row.into()
    }

    /// The label of a column's heading.
    fn heading_label(heading: Heading) -> String {
        match heading {
            Heading::Name => fl!("name"),
            Heading::Size => fl!("size"),
            Heading::Packed => fl!("packed"),
            Heading::Modified => fl!("modified"),
        }
    }

    fn heading_view(&self, layout: &[(Heading, f32)]) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxxs,
            space_xxs,
            space_m,
            space_s,
            ..
        } = theme::spacing();
        let (sort_heading, ascending) = self.sort;
        let dragged = match self.column_drag {
            Some(ColumnDrag {
                kind: ColumnDragKind::Move(heading),
                moved: true,
                ..
            }) => Some(heading),
            _ => None,
        };
        let height = f32::from(space_m + 4);

        let mut row = widget::row::with_capacity(layout.len() * 2)
            .align_y(Alignment::Center)
            .height(Length::Fixed(height))
            .padding([0, space_s + space_xxs]);
        for (i, &(heading, width)) in layout.iter().enumerate() {
            let last = i + 1 == layout.len();
            let mut label = widget::row::with_capacity(3)
                .align_y(Alignment::Center)
                .spacing(space_xxxs);
            if heading == Heading::Name {
                // Over the icons
                label = label.push(widget::space::horizontal().width(Length::Fixed(f32::from(
                    self.icon_size() + space_xxs - space_xxxs,
                ))));
            }
            let mut text = widget::text::heading(Self::heading_label(heading))
                .wrapping(Wrapping::None)
                .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
            if dragged == Some(heading) {
                text = text.class(theme::Text::Accent);
            }
            label = label.push(text);
            if sort_heading == heading {
                label = label.push(
                    icon::from_name(if ascending {
                        "pan-down-symbolic"
                    } else {
                        "pan-up-symbolic"
                    })
                    .size(16)
                    .icon(),
                );
            }
            let cell = widget::container(label)
                .width(if last {
                    Length::Fill
                } else {
                    Length::Fixed(width)
                })
                .height(Length::Fill)
                .align_y(Alignment::Center)
                .clip(true);
            // Click to sort, drag to move the column
            row = row.push(
                widget::mouse_area(cell)
                    .on_press(Message::ColumnPress(ColumnDragKind::Move(heading)))
                    .on_release(Message::ColumnDragEnd)
                    .interaction(if dragged == Some(heading) {
                        mouse::Interaction::Grabbing
                    } else {
                        mouse::Interaction::Pointer
                    }),
            );
            if !last {
                // Drag the line between two headings to resize the left one
                let handle = widget::container(
                    widget::container(rule::vertical(1)).height(Length::Fixed(height / 2.0)),
                )
                .width(Length::Fixed(COLUMN_GAP))
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center);
                row = row.push(
                    widget::mouse_area(handle)
                        .on_press(Message::ColumnPress(ColumnDragKind::Resize(heading)))
                        .on_release(Message::ColumnDragEnd)
                        .interaction(mouse::Interaction::ResizingHorizontally),
                );
            }
        }
        row.into()
    }

    fn item_row(
        &self,
        index: usize,
        item: &Item,
        condensed: bool,
        layout: &[(Heading, f32)],
    ) -> Element<'_, Message> {
        let cosmic_theme::Spacing { space_xxs, .. } = theme::spacing();
        let row_height = f32::from(self.icon_size() + 2 * space_xxs);
        let single_line = |text: String| {
            widget::text::body(text)
                .wrapping(Wrapping::None)
                .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
        };

        let modified_text = item.modified.as_deref().map(short_time).unwrap_or_default();
        let mut row = widget::row::with_capacity(layout.len())
            .height(Length::Fixed(row_height))
            .align_y(Alignment::Center)
            .spacing(COLUMN_GAP);
        for (i, &(heading, width)) in layout.iter().enumerate() {
            let cell: Element<'_, Message> = match heading {
                Heading::Name => {
                    let mut name_column = widget::column::with_capacity(2).width(Length::Fill);
                    let mut name_row = widget::row::with_capacity(2)
                        .spacing(space_xxs)
                        .align_y(Alignment::Center);
                    name_row = name_row.push(single_line(item.name.clone()));
                    if item.encrypted {
                        name_row = name_row.push(
                            icon::from_name("system-lock-screen-symbolic")
                                .size(12)
                                .icon(),
                        );
                    }
                    name_column = name_column.push(name_row);
                    if !self.search.is_empty() && self.is_archive() {
                        let location = parent(&item.path);
                        name_column =
                            name_column.push(widget::text::caption(if location.is_empty() {
                                self.title.clone()
                            } else {
                                location.to_string()
                            }));
                    } else if condensed && !modified_text.is_empty() {
                        name_column =
                            name_column.push(widget::text::caption(modified_text.clone()));
                    }
                    widget::row::with_capacity(2)
                        .spacing(space_xxs)
                        .align_y(Alignment::Center)
                        .push(
                            widget::icon::icon(item.icon.clone())
                                .content_fit(cosmic::iced::ContentFit::Contain)
                                .size(self.icon_size()),
                        )
                        .push(name_column)
                        .into()
                }
                Heading::Size => single_line(if item.is_dir {
                    item.children
                        .map(|items| fl!("items", items = items))
                        .unwrap_or_default()
                } else {
                    format_size(item.size)
                })
                .into(),
                Heading::Packed => {
                    single_line(item.packed_size.map(format_size).unwrap_or_default()).into()
                }
                Heading::Modified => single_line(modified_text.clone()).into(),
            };
            let last = i + 1 == layout.len();
            row = row.push(
                widget::container(cell)
                    .width(if last {
                        Length::Fill
                    } else {
                        Length::Fixed(width)
                    })
                    .clip(true),
            );
        }

        let button = widget::button::custom(row)
            .width(Length::Fill)
            .padding([0, space_xxs])
            .class(button_style(item.selected, self.hovered == Some(index)));

        widget::mouse_area(button)
            .on_press(Message::Click(Some(index)))
            .on_release(Message::ClickRelease(index))
            .on_double_click(Message::DoubleClick(index))
            .on_right_press(Message::RightClick(index))
            .on_enter(Message::Hover(index))
            .on_exit(Message::Unhover(index))
            .into()
    }

    fn list_view(
        &self,
        size: Size,
        condensed: bool,
        layout: &[(Heading, f32)],
    ) -> Element<'_, Message> {
        let cosmic_theme::Spacing { space_s, .. } = theme::spacing();
        let row_height = self.row_height();

        // Only build the rows that can be seen, the rest are replaced by space
        let (offset, height) = self.viewport.unwrap_or((0.0, size.height));
        let height = height.max(size.height);
        // The list may have shrunk since the last scroll: never start past its end
        let max_offset = (self.items.len() as f32 * row_height - height).max(0.0);
        let offset = offset.clamp(0.0, max_offset);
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
            column = column.push(self.item_row(index, &self.items[index], condensed, layout));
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
            widget::mouse_area(scrollable)
                .on_press(Message::Click(None))
                .on_release(Message::PressEnded),
            self.list_id.clone(),
        )
        .into()
    }

    /// Items as icons with their names below, in rows that fill the width.
    fn grid_view(&self, size: Size) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxxs,
            space_xxs,
            space_s,
            ..
        } = theme::spacing();
        let (cell_width, cell_height, spacing) = self.grid_cell();
        let icon_size = self.icon_size();

        // As many cells as fit, the room left over spread between them
        self.view_width.set(size.width);
        let (columns, available) = self.grid_columns_for(size.width);
        let column_spacing = if columns > 1 {
            ((available - columns as f32 * cell_width) / (columns - 1) as f32).max(spacing)
        } else {
            spacing
        };
        let row_pitch = cell_height + spacing;
        let rows = self.items.len().div_ceil(columns);

        // Only build the rows that can be seen, as in the list
        let (offset, height) = self.viewport.unwrap_or((0.0, size.height));
        let height = height.max(size.height);
        let max_offset = (rows as f32 * row_pitch + spacing - height).max(0.0);
        let offset = offset.clamp(0.0, max_offset);
        let first = ((offset / row_pitch) as usize).saturating_sub(OVERSCAN_GRID_ROWS);
        let last = (((offset + height) / row_pitch) as usize + 1 + OVERSCAN_GRID_ROWS).min(rows);
        let first = first.min(last);

        let mut column = widget::column::with_capacity(last - first + 2)
            .spacing(spacing)
            .padding([spacing as u16, space_s]);
        if first > 0 {
            column = column.push(
                widget::space::vertical().height(Length::Fixed(first as f32 * row_pitch - spacing)),
            );
        }
        for row_index in first..last {
            let start = row_index * columns;
            let end = (start + columns).min(self.items.len());
            let mut row = widget::row::with_capacity(columns).spacing(column_spacing);
            for index in start..end {
                let item = &self.items[index];
                let mut name = widget::row::with_capacity(2)
                    .spacing(space_xxxs)
                    .align_y(Alignment::Center);
                if item.encrypted {
                    name = name.push(
                        icon::from_name("system-lock-screen-symbolic")
                            .size(12)
                            .icon(),
                    );
                }
                name = name.push(
                    widget::text::body(item.name.clone())
                        .align_x(Alignment::Center)
                        .wrapping(Wrapping::WordOrGlyph)
                        .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(2))),
                );
                let content = widget::column::with_capacity(2)
                    .spacing(space_xxxs)
                    .align_x(Alignment::Center)
                    .width(Length::Fill)
                    .push(
                        widget::icon::icon(item.icon.clone())
                            .content_fit(cosmic::iced::ContentFit::Contain)
                            .size(icon_size),
                    )
                    .push(name);
                let button = widget::button::custom(content)
                    .width(Length::Fixed(cell_width))
                    .height(Length::Fixed(cell_height))
                    .padding([space_xxxs, space_xxs])
                    .class(button_style(item.selected, self.hovered == Some(index)));
                let cell = widget::tooltip(
                    widget::mouse_area(button)
                        .on_press(Message::Click(Some(index)))
                        .on_release(Message::ClickRelease(index))
                        .on_double_click(Message::DoubleClick(index))
                        .on_right_press(Message::RightClick(index))
                        .on_enter(Message::Hover(index))
                        .on_exit(Message::Unhover(index)),
                    widget::text::body(item.name.clone()),
                    widget::tooltip::Position::Bottom,
                );
                row = row.push(cell);
            }
            column = column.push(row);
        }
        if last < rows {
            column = column.push(
                widget::space::vertical()
                    .height(Length::Fixed((rows - last) as f32 * row_pitch - spacing)),
            );
        }

        let scrollable = widget::scrollable(column)
            .id(self.scrollable_id.clone())
            .on_scroll(Message::Scroll)
            .width(Length::Fill)
            .height(Length::Fill);
        widget::id_container(
            widget::mouse_area(scrollable)
                .on_press(Message::Click(None))
                .on_release(Message::PressEnded),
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
                icon::from_name(if self.is_archive() {
                    "package-x-generic-symbolic"
                } else {
                    "folder-symbolic"
                })
                .size(64)
                .icon()
                .into(),
                widget::text::body(if self.is_archive() {
                    fl!("loading-archive")
                } else {
                    fl!("loading-folder")
                })
                .into(),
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
                widget::text::title3(if self.is_archive() {
                    fl!("archive-error")
                } else {
                    fl!("folder-error")
                })
                .into(),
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

    /// The location bar, an unlock bar when files are encrypted, and the items.
    pub fn view<'a>(&'a self, key_binds: &'a HashMap<KeyBind, Action>) -> Element<'a, Message> {
        if !self.is_ready() {
            return widget::column::with_children([self.location_view(), self.status_view()])
                .into();
        }

        let content: Element<'a, Message> = if self.items.is_empty() {
            self.empty_view()
        } else if self.view == View::Grid {
            widget::responsive(move |size| {
                widget::id_container(self.draggable(self.grid_view(size)), self.view_id.clone())
                    .into()
            })
            .into()
        } else {
            widget::responsive(move |size| {
                let spacing = theme::spacing();
                // The header's content width, inside its padding
                let available = size.width - 2.0 * f32::from(spacing.space_s + spacing.space_xxs);
                self.list_width.set(available);
                self.view_width.set(size.width);
                let (condensed, layout) = self.column_layout(available);
                widget::id_container(
                    widget::column::with_children([
                        self.heading_view(&layout),
                        widget::container(rule::horizontal(1))
                            .padding([0, spacing.space_s])
                            .into(),
                        self.draggable(self.list_view(size, condensed, &layout)),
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

        let mut column = widget::column::with_capacity(3).push(self.location_view());
        if self.files_locked() {
            column = column.push(self.unlock_bar());
        }
        column.push(context_menu).into()
    }
}

/// Keeps long path bar labels short: `the.lost.child-cusa.r54` stays, longer names
/// keep their start and end around an ellipsis.
fn short_label(label: &str) -> String {
    const MAX: usize = 24;
    let count = label.chars().count();
    if count <= MAX {
        return label.to_string();
    }
    let head: String = label.chars().take(MAX / 2).collect();
    let tail: String = label.chars().skip(count - (MAX / 2 - 1)).collect();
    format!("{head}…{tail}")
}

/// Tab title for a folder: its name, or Home and Filesystem for those.
fn folder_title(dir: &Path) -> String {
    if dirs::home_dir().as_deref() == Some(dir) {
        fl!("home")
    } else {
        dir.file_name()
            .map_or_else(|| fl!("filesystem"), |n| n.to_string_lossy().into_owned())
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

/// The look of an item: accent when selected, highlighted when hovered.
fn button_style(selected: bool, hovered: bool) -> theme::Button {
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
