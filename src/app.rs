// SPDX-License-Identifier: GPL-3.0-only

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cosmic::app::{Core, Task, context_drawer};
use cosmic::cosmic_config;
use cosmic::iced::keyboard::key::Physical;
use cosmic::iced::keyboard::{Event as KeyEvent, Key, Modifiers};
use cosmic::iced::widget::scrollable::{self, AbsoluteOffset};
use cosmic::iced::{Alignment, Event, Length, Subscription, event};
use cosmic::widget::about::About;
use cosmic::widget::menu::action::MenuAction;
use cosmic::widget::menu::key_bind::KeyBind;
use cosmic::widget::segmented_button::{self, Entity};
use cosmic::widget::{self, icon, settings};
use cosmic::{Application, ApplicationExt, Element, cosmic_theme, executor, theme};

use crate::archive::{
    ArchiveFormat, CompressionLevel, OPEN_GLOBS, file_name, join, parent, volume_set,
};
use crate::benchmark;
use crate::checksum::{self, HashMethod};
use crate::config::{AppTheme, Config, ExtractLayout, Favorite, OverwriteMode, State, View};
use crate::dnd::DroppedFiles;
use crate::folder::{self, FsEntry};
use crate::key_bind::key_binds;
use crate::operation::{OpenTarget, Operation, Outcome};
use crate::sevenzip::{self, Controller};
use crate::tab::{self, Column, Heading, Tab};
use crate::watcher::{self, Watcher, WatcherWrapper};
use crate::{fl, format_size, menu};

#[derive(Clone, Debug)]
pub struct Flags {
    pub config_handler: Option<cosmic_config::Config>,
    pub config: Config,
    pub state_handler: Option<cosmic_config::Config>,
    pub state: State,
    /// Archives to open in tabs.
    pub archives: Vec<PathBuf>,
    /// Files to put in a new archive (`--compress`).
    pub compress: Vec<PathBuf>,
    /// Archives to extract next to themselves (`--extract-here`).
    pub extract_here: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    About,
    AddFiles,
    AddFolder,
    AddToSidebar,
    Benchmark,
    Checksum(HashMethod),
    DeleteTempFiles,
    ClearRecents,
    Delete,
    DeletePermanently,
    EditLocation,
    ExtractHere,
    ExtractTo,
    GoUp,
    ItemDown,
    ItemLeft,
    ItemRight,
    ItemUp,
    NewArchive,
    Open,
    OpenArchive,
    OpenAsArchive,
    OpenInNewTab,
    OpenInNewWindow,
    OpenRecent(usize),
    Quit,
    Reload,
    Rename,
    ResetColumns,
    SearchActivate,
    SelectAll,
    SetSort(Heading, bool),
    SplitFile,
    CombineFiles,
    Settings,
    TabClose,
    TabNew,
    TabNext,
    TabPrev,
    TestArchive,
    ToggleDetails,
    ToggleFoldersFirst,
    ToggleShowHidden,
    ViewGrid,
    ViewList,
    ZoomDefault,
    ZoomIn,
    ZoomOut,
}

impl MenuAction for Action {
    type Message = Message;

    fn message(&self) -> Message {
        Message::Action(None, *self)
    }
}

/// Right-click menu actions of a sidebar entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NavMenuAction {
    OpenInNewTab(Entity),
    MoveUp(Entity),
    MoveDown(Entity),
    Remove(Entity),
    RestoreDefaults,
}

impl MenuAction for NavMenuAction {
    type Message = cosmic::Action<Message>;

    fn message(&self) -> Self::Message {
        cosmic::Action::App(Message::NavMenu(*self))
    }
}

/// The benchmark in the side panel: its settings and what 7-Zip reported.
#[derive(Debug)]
struct BenchmarkState {
    options: benchmark::Options,
    report: Option<benchmark::Report>,
    /// Aborts the running benchmark, which kills 7-Zip.
    handle: Option<cosmic::iced::task::Handle>,
    started: Option<std::time::Instant>,
    elapsed: std::time::Duration,
    error: Option<String>,
}

impl Default for BenchmarkState {
    fn default() -> Self {
        Self {
            options: benchmark::Options {
                dictionary: benchmark::DEFAULT_DICTIONARY,
                threads: benchmark::hardware_threads(),
                passes: benchmark::DEFAULT_PASSES,
            },
            report: None,
            handle: None,
            started: None,
            elapsed: std::time::Duration::ZERO,
            error: None,
        }
    }
}

/// Checksums shown in the side panel.
#[derive(Clone, Debug)]
pub struct ChecksumResult {
    /// The file, or the number of items, they were calculated for.
    pub title: String,
    pub method: HashMethod,
    pub report: checksum::Report,
}

/// Position of a sidebar entry in [`Config::favorites`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FavoriteIndex(usize);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextPage {
    Benchmark,
    Checksums,
    About,
    Details,
    Settings,
}

/// What a file chooser was opened for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Chooser {
    OpenArchives,
    AddTo(Entity),
    ExtractTo(Entity),
    CompressSources,
    CompressLocation,
    /// The folder of the open Split or Combine dialog.
    DialogFolder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewArchive {
    pub sources: Vec<PathBuf>,
    pub dest: PathBuf,
    pub name: String,
    pub format: ArchiveFormat,
    pub level: CompressionLevel,
    pub password: String,
    pub password_hidden: bool,
    pub encrypt_names: bool,
}

impl NewArchive {
    fn output(&self) -> PathBuf {
        self.dest
            .join(format!("{}{}", self.name.trim(), self.format.extension()))
    }

    /// A problem with the current values, if any.
    fn problem(&self) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Some(String::new());
        }
        if name == "." || name == ".." {
            return Some(fl!("name-invalid", filename = name));
        }
        if name.contains('/') {
            return Some(fl!("name-no-slashes"));
        }
        if self.output().exists() {
            return Some(fl!("file-already-exists"));
        }
        if self.sources.is_empty() {
            return Some(String::new());
        }
        None
    }
}

#[derive(Clone, Debug)]
pub enum DialogPage {
    NewArchive(NewArchive),
    Rename {
        entity: Entity,
        from: String,
        name: String,
    },
    Delete {
        entity: Entity,
        paths: Vec<String>,
    },
    /// A new name for a file or folder on disk.
    RenameFile {
        path: PathBuf,
        name: String,
    },
    /// Confirms deleting files on disk without the Trash.
    DeleteFiles {
        paths: Vec<PathBuf>,
    },
    /// Where to extract to, prefilled with the folder being browsed, like 7-Zip.
    Extract {
        entity: Entity,
        title: String,
        dest: String,
        layout: ExtractLayout,
        overwrite: OverwriteMode,
        /// Whole archives are extracted, so the folder layout applies.
        whole: bool,
    },
    Password {
        operation: Box<Operation>,
        password: String,
        hidden: bool,
        wrong: bool,
    },
    /// Where to put the pieces of a file and how large, like 7-Zip's Split File.
    Split {
        source: PathBuf,
        total: u64,
        dest: String,
        size: String,
    },
    /// Confirms deleting the app's temporary files that no open tab uses.
    DeleteTemp {
        paths: Vec<PathBuf>,
        size: u64,
    },
    /// Where to join `name.001` and the pieces after it, like 7-Zip's Combine Files.
    Combine {
        first: PathBuf,
        parts: usize,
        total: u64,
        dest: String,
    },
    Error {
        title: String,
        body: String,
    },
}

#[derive(Clone, Debug)]
pub enum Message {
    Action(Option<Entity>, Action),
    AppTheme(AppTheme),
    Chosen(Chooser, Vec<PathBuf>),
    ChooseFiles(Chooser, bool),
    ChooserFailed(String),
    CloseToast(widget::ToastId),
    Config(Config),
    DialogCancel,
    DialogComplete,
    DialogUpdate(DialogPage),
    Dropped(Vec<PathBuf>),
    Key(Modifiers, Key, Physical),
    LaunchUrl(String),
    NavMenu(NavMenuAction),
    ChecksumCompare(String),
    CopyText(String),
    BenchmarkOptions(benchmark::Options),
    BenchmarkStart,
    BenchmarkStop,
    BenchmarkEvent(benchmark::Event),
    BenchmarkTick,
    Listed(
        Entity,
        PathBuf,
        Result<Arc<crate::archive::Listing>, sevenzip::Error>,
    ),
    ModifiersChanged(Modifiers),
    /// The icon theme or fonts may have changed: apply them and look icons up again.
    ToolkitChanged,
    RefreshIcons,
    /// The mouse wheel turned: zooms when Ctrl is held.
    WheelScrolled(f32),
    Scanned(Entity, PathBuf, Result<Vec<FsEntry>, String>),
    /// Files changed on disk in a watched folder.
    FilesChanged(Vec<PathBuf>),
    /// Files were moved to the Trash at the given time, or failed to be.
    Trashed(Vec<PathBuf>, i64, Result<(), String>),
    /// Put files moved to the Trash at the given time back.
    UndoTrash(Vec<PathBuf>, i64),
    Restored(Result<usize, String>),
    DeletedPermanently(usize, Result<usize, String>),
    /// The file watcher, created by its subscription.
    Watcher(WatcherWrapper),
    PasswordChecked(Entity, PathBuf, String, Result<(), sevenzip::Error>),
    None,
    OpenPath(PathBuf),
    OperationCancelAll,
    OperationComplete(u64, Result<Outcome, sevenzip::Error>),
    OperationTick,
    SearchClear,
    SearchInput(String),
    SetCompressionLevel(CompressionLevel),
    SetDefaultFormat(ArchiveFormat),
    SetExtractLayout(ExtractLayout),
    SetOpenFolderAfterExtract(bool),
    SetOverwrite(OverwriteMode),
    SetSevenZipPath(String),
    SetSingleClick(bool),
    SevenZipDetected(Option<PathBuf>, Option<String>),
    Surface(cosmic::surface::Action<Message>),
    SystemThemeModeChange,
    TabActivate(Entity),
    TabClose(Option<Entity>),
    TabMessage(Option<Entity>, tab::Message),
    ToggleContextPage(ContextPage),
}

pub struct App {
    core: Core,
    about: About,
    config_handler: Option<cosmic_config::Config>,
    config: Config,
    state_handler: Option<cosmic_config::Config>,
    state: State,
    key_binds: HashMap<KeyBind, Action>,
    modifiers: Modifiers,
    tab_model: segmented_button::SingleSelectModel,
    nav_model: segmented_button::SingleSelectModel,
    context_page: ContextPage,
    checksums: Option<ChecksumResult>,
    checksum_compare: String,
    dialog_pages: VecDeque<DialogPage>,
    dialog_text_input: widget::Id,
    search_id: widget::Id,
    search_active: bool,
    toasts: widget::toaster::Toasts<Message>,
    seven_zip: Option<PathBuf>,
    seven_zip_version: Option<String>,
    pending: BTreeMap<u64, (Operation, Controller)>,
    next_operation: u64,
    /// Quit once the operations started from the command line are done.
    exit_when_idle: bool,
    watcher: Option<Watcher>,
    app_themes: Vec<String>,
    layout_labels: Vec<String>,
    benchmark: BenchmarkState,
    /// Dropdown labels of the benchmark: dictionary sizes, threads and passes.
    benchmark_labels: (Vec<String>, Vec<String>, Vec<String>),
    overwrite_labels: Vec<String>,
    level_labels: Vec<String>,
}

macro_rules! config_set {
    ($app:expr, $name:ident, $value:expr) => {
        match &$app.config_handler {
            Some(config_handler) => {
                if let Err(err) =
                    paste::paste! { $app.config.[<set_ $name>](config_handler, $value) }
                {
                    log::warn!("failed to save config {:?}: {}", stringify!($name), err);
                }
            }
            None => {
                $app.config.$name = $value;
                log::warn!(
                    "failed to save config {:?}: no config handler",
                    stringify!($name)
                );
            }
        }
    };
}

/// Asks the desktop's file chooser portal for files or folders.
///
/// The chooser opens in `start`, normally the folder the active tab is in. libcosmic's
/// own dialog does not pass a starting folder to the portal yet, so the request is made
/// with ashpd directly; COSMIC's portal honours it.
fn file_chooser(
    chooser: Chooser,
    folders: bool,
    multiple: bool,
    title: String,
    start: Option<PathBuf>,
) -> Task<Message> {
    cosmic::task::future(async move {
        use ashpd::desktop::ResponseError;
        use ashpd::desktop::file_chooser::{FileFilter, OpenFileRequest};
        use cosmic::dialog::ashpd;

        let accept_label = match chooser {
            Chooser::ExtractTo(_) => Some(fl!("extract")),
            Chooser::CompressLocation => Some(fl!("select")),
            _ => None,
        };
        let request = || {
            let mut request = OpenFileRequest::default()
                .title(Some(title.as_str()))
                .accept_label(accept_label.as_deref())
                .modal(true)
                .directory(folders)
                .multiple(multiple);
            if chooser == Chooser::OpenArchives {
                let mut archives = FileFilter::new(&fl!("archives"));
                for glob in OPEN_GLOBS {
                    archives = archives.glob(glob);
                }
                request = request
                    .filter(archives)
                    .filter(FileFilter::new(&fl!("all-files")).glob("*"));
            }
            request
        };
        let request = match start.filter(|dir| dir.is_dir()) {
            // Only fails for paths the portal can not carry; fall back to its default
            Some(dir) => request()
                .current_folder::<&Path>(Some(dir.as_path()))
                .unwrap_or_else(|_| request()),
            None => request(),
        };

        let result = match request.send().await {
            Ok(response) => response.response(),
            Err(err) => Err(err),
        };
        match result {
            Ok(selected) => Message::Chosen(
                chooser,
                selected
                    .uris()
                    .iter()
                    .filter_map(|uri| url::Url::parse(uri.as_str()).ok()?.to_file_path().ok())
                    .collect(),
            ),
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => Message::None,
            Err(err) => Message::ChooserFailed(err.to_string()),
        }
    })
}

/// The sidebar, built from the favorites in the config.
fn places_model(favorites: &[Favorite]) -> segmented_button::SingleSelectModel {
    let mut model = segmented_button::ModelBuilder::default().build();
    for (index, favorite) in favorites.iter().enumerate() {
        let Some(path) = favorite.path() else {
            // A special folder this system does not have
            continue;
        };
        model
            .insert()
            .text(favorite.label())
            .icon(icon::from_name(favorite.icon_name()).size(16).icon())
            .data(path)
            .data(FavoriteIndex(index));
    }
    model
}

/// A path as typed in the Extract dialog: the home folder is shown as `~`.
fn display_path(path: &Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The file name of a path, for checking its extension.
fn tab_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Opens a file or folder with its default application.
fn open_path(path: &Path) {
    if let Err(err) = open::that_detached(path) {
        log::warn!("failed to open {}: {err}", path.display());
    }
}

impl App {
    fn tab(&self, entity_opt: Option<Entity>) -> Option<(Entity, &Tab)> {
        let entity = entity_opt.unwrap_or_else(|| self.tab_model.active());
        self.tab_model.data::<Tab>(entity).map(|tab| (entity, tab))
    }

    /// Asks for a new name for a file or folder on disk. The name is selected
    /// without its extension, so typing keeps ".pdf", as in COSMIC Files.
    fn rename_file(&mut self, path: PathBuf) -> Task<Message> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem_chars = if path.is_dir() {
            name.chars().count()
        } else {
            crate::archive::split_extension(&name).0.chars().count()
        };
        self.dialog_pages
            .push_back(DialogPage::RenameFile { path, name });
        Task::batch([
            widget::text_input::focus(self.dialog_text_input.clone()),
            widget::text_input::select_range(self.dialog_text_input.clone(), 0, stem_chars),
        ])
    }

    fn push_dialog(&mut self, page: DialogPage) -> Task<Message> {
        self.dialog_pages.push_back(page);
        // Prefilled names are selected, so typing replaces them
        Task::batch([
            widget::text_input::focus(self.dialog_text_input.clone()),
            widget::text_input::select_all(self.dialog_text_input.clone()),
        ])
    }

    fn toast(&mut self, toast: widget::Toast<Message>) -> Task<Message> {
        self.toasts.push(toast).map(cosmic::Action::App)
    }

    fn error_dialog(&mut self, body: String) -> Task<Message> {
        self.push_dialog(DialogPage::Error {
            title: fl!("operation-failed"),
            body,
        })
    }

    fn update_title(&mut self) -> Task<Message> {
        let title = match self.tab(None) {
            Some((_, tab)) => format!("{} — {}", tab.location_title(), fl!("app-name")),
            None => fl!("app-name"),
        };
        self.set_header_title(String::new());
        match self.core.main_window_id() {
            Some(id) => self.set_window_title(title, id),
            None => Task::none(),
        }
    }

    fn detect_seven_zip(&self) -> Task<Message> {
        let configured = self.config.seven_zip_path.clone();
        cosmic::task::future(async move {
            let bin = sevenzip::find_binary(&configured);
            let version = match &bin {
                Some(bin) => sevenzip::version(bin).await,
                None => None,
            };
            Message::SevenZipDetected(bin, version)
        })
    }

    fn remember_recent(&mut self, path: &Path) {
        let recent = self.state.with_recent(path.to_path_buf());
        self.set_recents(recent);
    }

    fn set_recents(&mut self, recent: Vec<PathBuf>) {
        match &self.state_handler {
            Some(handler) => {
                if let Err(err) = self.state.set_recent_archives(handler, recent) {
                    log::warn!("failed to save recent archives: {err}");
                }
            }
            None => self.state.recent_archives = recent,
        }
    }

    fn open_archive(&mut self, path: PathBuf) -> Task<Message> {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        // Re-use a tab that already shows this archive
        let existing = self.tab_model.iter().find(|e| {
            self.tab_model
                .data::<Tab>(*e)
                .is_some_and(|t| t.is_archive() && t.path == path)
        });
        if let Some(entity) = existing {
            self.tab_model.activate(entity);
            return self.update_title();
        }

        let tab = Tab::new_archive(
            path,
            self.config.folders_first,
            self.config.single_click,
            self.config.show_hidden,
        );
        self.insert_tab(tab)
    }

    /// Opens a tab browsing `dir`.
    fn open_folder(&mut self, dir: PathBuf) -> Task<Message> {
        let tab = Tab::new_folder(
            dir,
            self.config.folders_first,
            self.config.single_click,
            self.config.show_hidden,
        );
        self.insert_tab(tab)
    }

    fn insert_tab(&mut self, mut tab: Tab) -> Task<Message> {
        tab.columns = Column::validate(&self.config.columns);
        tab.set_view(self.config.view, self.config.icon_sizes);
        tab.seven_zip.clone_from(&self.seven_zip);
        let entity = self.tab_model.insert().data(tab).closable().activate().id();
        self.sync_tab_header(entity);
        Task::batch([
            self.scroll_top(entity),
            self.load_tab(entity),
            self.update_title(),
        ])
    }

    /// Updates a tab's label and icon after it moved between folders and archives.
    fn sync_tab_header(&mut self, entity: Entity) {
        let Some(tab) = self.tab_model.data::<Tab>(entity) else {
            return;
        };
        let title = tab.title.clone();
        let icon_name = if tab.is_archive() {
            "package-x-generic-symbolic"
        } else {
            "folder-symbolic"
        };
        self.tab_model.text_set(entity, title);
        self.tab_model
            .icon_set(entity, icon::from_name(icon_name).size(16).icon());
        if self.tab_model.is_active(entity) {
            self.sync_nav();
        }
    }

    /// Highlights the place in the sidebar that the active tab is browsing.
    /// Rebuilds the sidebar after its favorites changed.
    fn rebuild_places(&mut self) {
        self.nav_model = places_model(&self.config.favorites);
        self.sync_nav();
    }

    /// Favorite indexes of a sidebar entry and the shown entry above or below it.
    fn nav_neighbor(&self, id: Entity, up: bool) -> Option<(usize, usize)> {
        let shown: Vec<(Entity, usize)> = self
            .nav_model
            .iter()
            .filter_map(|e| self.nav_model.data::<FavoriteIndex>(e).map(|i| (e, i.0)))
            .collect();
        let pos = shown.iter().position(|(e, _)| *e == id)?;
        let other = if up { pos.checked_sub(1)? } else { pos + 1 };
        Some((shown[pos].1, shown.get(other)?.1))
    }

    fn set_favorites(&mut self, favorites: Vec<Favorite>) {
        config_set!(self, favorites, favorites);
        self.rebuild_places();
    }

    fn sync_nav(&mut self) {
        let dir = self
            .tab_model
            .active_data::<Tab>()
            .filter(|t| !t.is_archive())
            .map(|t| t.dir.clone());
        let place = dir.and_then(|dir| {
            self.nav_model
                .iter()
                .find(|&id| self.nav_model.data::<PathBuf>(id) == Some(&dir))
        });
        match place {
            Some(id) => self.nav_model.activate(id),
            None => {
                let active = self.nav_model.active();
                segmented_button::Selectable::deactivate(&mut self.nav_model, active);
            }
        }
    }

    /// Goes to a typed location: a folder, an archive, or a folder inside an archive.
    fn navigate(&mut self, entity: Entity, path: PathBuf) -> Task<Message> {
        let path = if path.is_relative() {
            self.tab_model
                .data::<Tab>(entity)
                .map_or_else(|| path.clone(), |t| t.containing_dir().join(&path))
        } else {
            path
        };
        let Some((target, inner)) = folder::resolve(&path) else {
            let text = fl!("location-not-found", path = path.display().to_string());
            return self.toast(widget::Toast::new(text));
        };
        let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
            return Task::none();
        };
        if target.is_dir() {
            tab.set_folder(target);
        } else if inner.is_empty() && !folder::is_archive_name(&tab_name(&target)) {
            // An ordinary file: show it in its folder
            tab.select_after_load = Some(target.clone());
            tab.set_folder(
                target
                    .parent()
                    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf),
            );
        } else {
            tab.set_archive(target);
            tab.cwd = inner;
        }
        self.sync_tab_header(entity);
        Task::batch([
            self.scroll_top(entity),
            self.load_tab(entity),
            self.update_title(),
        ])
    }

    /// Watches the folders the tabs show: a folder tab's folder, or the folder an
    /// archive is in, so an archive changed by another program is read again.
    fn update_watcher(&mut self) {
        let paths = self
            .tab_model
            .iter()
            .filter_map(|e| self.tab_model.data::<Tab>(e))
            .map(Tab::containing_dir)
            .collect();
        if let Some(watcher) = &mut self.watcher {
            watcher.set_paths(paths);
        }
    }

    /// Refreshes the tabs that show something that changed on disk.
    fn files_changed(&mut self, paths: &[PathBuf]) -> Task<Message> {
        let mut tasks = Vec::new();
        let entities: Vec<Entity> = self.tab_model.iter().collect();
        for entity in entities {
            let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
                continue;
            };
            if tab.status == tab::Status::Loading {
                continue;
            }
            if !tab.is_archive() {
                let affected = paths
                    .iter()
                    .any(|p| *p == tab.dir || p.parent() == Some(tab.dir.as_path()));
                if !affected {
                    continue;
                }
                if !tab.dir.is_dir() {
                    // The folder itself was removed or renamed: go to what is left
                    let existing = tab
                        .dir
                        .ancestors()
                        .find(|a| a.is_dir())
                        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                    tab.set_folder(existing);
                    self.sync_tab_header(entity);
                    tasks.push(self.scroll_top(entity));
                }
                tasks.push(self.load_tab(entity));
            } else if !tab.is_nested() && paths.contains(&tab.path) {
                // Our own edits reload the archive when they finish
                let archive = tab.path.clone();
                let editing = self
                    .pending
                    .values()
                    .any(|(op, _)| op.modifies_archive() && op.archive() == archive);
                if !editing {
                    tasks.push(self.load_tab(entity));
                }
            }
        }
        if !tasks.is_empty() {
            tasks.push(self.update_title());
        }
        Task::batch(tasks)
    }

    fn load_tab(&mut self, entity: Entity) -> Task<Message> {
        self.update_watcher();
        let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
            return Task::none();
        };
        if !tab.is_archive() {
            // A folder being refreshed keeps showing its items until the new list arrives
            let dir = tab.dir.clone();
            return cosmic::task::future(async move {
                let scan_dir = dir.clone();
                let result = tokio::task::spawn_blocking(move || folder::scan(&scan_dir))
                    .await
                    .unwrap_or_else(|err| Err(err.to_string()));
                Message::Scanned(entity, dir, result)
            });
        }
        tab.status = tab::Status::Loading;
        let path = tab.path.clone();
        let password = tab.password.clone();
        let bin = self.seven_zip.clone();
        cosmic::task::future(async move {
            let result = match bin {
                Some(bin) => sevenzip::list(&bin, &path, password.as_deref())
                    .await
                    .map(Arc::new),
                None => Err(sevenzip::Error::NotFound),
            };
            Message::Listed(entity, path, result)
        })
    }

    fn reload_archive(&mut self, archive: &Path) -> Task<Message> {
        let entities: Vec<Entity> = self
            .tab_model
            .iter()
            .filter(|e| {
                self.tab_model
                    .data::<Tab>(*e)
                    .is_some_and(|t| t.is_archive() && t.path == archive)
            })
            .collect();
        Task::batch(entities.into_iter().map(|e| self.load_tab(e)))
    }

    /// Lists `dir` again in every tab browsing it, selecting `select` if given.
    /// Returns whether any tab shows that folder.
    fn refresh_folder(&mut self, dir: &Path, select: Option<PathBuf>) -> (Task<Message>, bool) {
        let entities: Vec<Entity> = self
            .tab_model
            .iter()
            .filter(|e| {
                self.tab_model
                    .data::<Tab>(*e)
                    .is_some_and(|t| !t.is_archive() && t.dir == dir)
            })
            .collect();
        let shown = !entities.is_empty();
        let mut tasks = Vec::new();
        for entity in entities {
            if let Some(tab) = self.tab_model.data_mut::<Tab>(entity) {
                tab.select_after_load.clone_from(&select);
                for item in &mut tab.items {
                    item.selected = false;
                }
            }
            tasks.push(self.load_tab(entity));
        }
        (Task::batch(tasks), shown)
    }

    fn operation(&mut self, operation: Operation) -> Task<Message> {
        let Some(bin) = self.seven_zip.clone() else {
            return self.error_dialog(fl!("seven-zip-missing-body"));
        };
        let id = self.next_operation;
        self.next_operation += 1;
        let controller = Controller::default();
        self.pending
            .insert(id, (operation.clone(), controller.clone()));
        cosmic::task::future(async move {
            let result = operation.perform(bin, controller).await;
            Message::OperationComplete(id, result)
        })
    }

    /// Starts `operation`, first asking for a password if it will need one.
    fn operation_with_password(
        &mut self,
        operation: Operation,
        needs_password: bool,
    ) -> Task<Message> {
        if needs_password {
            self.push_dialog(DialogPage::Password {
                operation: Box::new(operation),
                password: String::new(),
                hidden: true,
                wrong: false,
            })
        } else {
            self.operation(operation)
        }
    }

    fn extract(&mut self, entity: Entity, dest: PathBuf) -> Task<Message> {
        self.extract_with(
            entity,
            dest,
            self.config.extract_layout,
            self.config.overwrite,
        )
    }

    fn extract_with(
        &mut self,
        entity: Entity,
        dest: PathBuf,
        layout: ExtractLayout,
        overwrite: OverwriteMode,
    ) -> Task<Message> {
        let Some(tab) = self.tab_model.data::<Tab>(entity) else {
            return Task::none();
        };
        if !tab.is_archive() {
            // Archives selected in a folder, extracted whole
            let archives = tab.selected_archives();
            let tasks: Vec<_> = archives
                .into_iter()
                .map(|archive| {
                    let tarball = folder::is_tarball_name(&tab_name(&archive));
                    self.operation(Operation::Extract {
                        archive,
                        password: None,
                        tarball,
                        entries: Vec::new(),
                        strip_prefix: String::new(),
                        dest: dest.clone(),
                        layout,
                        overwrite,
                    })
                })
                .collect();
            return Task::batch(tasks);
        }
        let Some(listing) = &tab.listing else {
            return Task::none();
        };
        let entries = tab.selected_command_paths_with_volumes();
        let strip_prefix = if entries.is_empty() {
            String::new()
        } else {
            tab.selection_parent()
        };
        let needs_password = tab.needs_password_for_selection();
        let operation = Operation::Extract {
            archive: tab.path.clone(),
            password: tab.password.clone(),
            tarball: listing.is_tarball(),
            entries,
            strip_prefix,
            dest,
            layout,
            overwrite,
        };
        self.operation_with_password(operation, needs_password)
    }

    fn open_entry(&mut self, entity: Entity, path: &str) -> Task<Message> {
        let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
            return Task::none();
        };
        let temp_root = match tab.temp_root() {
            Ok(root) => root,
            Err(err) => return self.error_dialog(err.to_string()),
        };
        let Some(listing) = tab.listing.clone() else {
            return Task::none();
        };
        let Some(entry) = listing.entries.iter().find(|e| e.path == path) else {
            return Task::none();
        };
        let needs_password = entry.encrypted && tab.password.is_none();
        let operation = Operation::Open {
            archive: tab.path.clone(),
            password: tab.password.clone(),
            tarball: listing.is_tarball(),
            entries: vec![entry.raw_path.clone()],
            path: path.to_string(),
            temp_root,
            target: OpenTarget::DefaultApp,
        };
        self.operation_with_password(operation, needs_password)
    }

    /// Deletes the files extracted to open them, such as inner archives. They can be
    /// large, and the process may exit without dropping the tabs.
    fn remove_temp_files(&mut self) {
        let entities: Vec<Entity> = self.tab_model.iter().collect();
        for entity in entities {
            if let Some(tab) = self.tab_model.data_mut::<Tab>(entity)
                && let Some(dir) = tab.temp_dir.take()
            {
                let _ = std::fs::remove_dir_all(dir.path());
            }
        }
    }

    fn exit(&mut self) -> Task<Message> {
        self.remove_temp_files();
        cosmic::iced::exit()
    }

    /// Turns the typed extraction folder into a path: `~` is the home folder and a
    /// relative path is taken from the folder the archive is in.
    fn resolve_destination(&self, entity: Entity, dest: &str) -> Option<PathBuf> {
        let dest = dest.trim();
        if dest.is_empty() {
            return None;
        }
        let path = match dest.strip_prefix('~') {
            Some(rest) => dirs::home_dir()?.join(rest.trim_start_matches('/')),
            None => PathBuf::from(dest),
        };
        if path.is_absolute() {
            return Some(path);
        }
        let base = self.tab_model.data::<Tab>(entity)?.containing_dir();
        Some(base.join(path))
    }

    /// Scrolls a tab's list back to the top.
    /// Applies the theme with the icon theme and fonts from COSMIC Settings, then
    /// looks the file icons up again in the (maybe new) icon theme.
    fn apply_toolkit(&self) -> Task<Message> {
        cosmic::command::set_theme(self.config.app_theme.theme())
            .chain(Task::done(cosmic::Action::App(Message::RefreshIcons)))
    }

    /// Keeps the selection in sight in the active tab after the view or zoom changed.
    fn scroll_to_selection(&mut self) -> Task<Message> {
        let entity = self.tab_model.active();
        let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
            return Task::none();
        };
        match tab.scroll_to_selection() {
            tab::Command::ScrollTo(y) => scrollable::scroll_to(
                tab.scrollable_id.clone(),
                AbsoluteOffset {
                    x: None,
                    y: Some(y),
                },
            ),
            _ => Task::none(),
        }
    }

    fn scroll_top(&self, entity: Entity) -> Task<Message> {
        match self.tab_model.data::<Tab>(entity) {
            Some(tab) => scrollable::scroll_to(
                tab.scrollable_id.clone(),
                AbsoluteOffset {
                    x: None,
                    y: Some(0.0),
                },
            ),
            None => Task::none(),
        }
    }

    /// Checks a password typed in the unlock bar on the smallest encrypted file.
    fn check_password(&mut self, entity: Entity, password: String) -> Task<Message> {
        let Some(tab) = self.tab_model.data::<Tab>(entity) else {
            return Task::none();
        };
        let Some(listing) = tab.listing.clone() else {
            return Task::none();
        };
        let Some(entry) = listing
            .entries
            .iter()
            .filter(|e| e.encrypted && !e.is_dir)
            .min_by_key(|e| e.size)
            .map(|e| e.raw_path.clone())
        else {
            return Task::none();
        };
        let Some(bin) = self.seven_zip.clone() else {
            return self.error_dialog(fl!("seven-zip-missing-body"));
        };
        let archive = tab.path.clone();
        cosmic::task::future(async move {
            let result = sevenzip::check_password(&bin, &archive, &password, &entry).await;
            Message::PasswordChecked(entity, archive, password, result)
        })
    }

    /// Opens the archive at `path` inside the open archive, in the same tab.
    ///
    /// 7-Zip can only read an archive from a file, so the inner archive, with every
    /// volume of a split set, is extracted to the tab's private folder first. The
    /// outer archive itself is never extracted.
    fn open_nested(&mut self, entity: Entity, path: &str) -> Task<Message> {
        let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
            return Task::none();
        };
        let temp_root = match tab.temp_root() {
            Ok(root) => root.join(format!("nested-{}", tab.parents.len() + 1)),
            Err(err) => return self.error_dialog(err.to_string()),
        };
        let Some(listing) = tab.listing.clone() else {
            return Task::none();
        };
        let dir = parent(path);
        let siblings: Vec<String> = tab
            .tree
            .get(dir)
            .map(|node| {
                node.files
                    .iter()
                    .map(|&i| file_name(&listing.entries[i].path).to_string())
                    .collect()
            })
            .unwrap_or_default();
        let name = file_name(path).to_string();
        let (open_name, members) =
            volume_set(&siblings, &name).unwrap_or_else(|| (name.clone(), vec![name]));
        let members: Vec<&crate::archive::Entry> = members
            .iter()
            .filter_map(|m| {
                let member_path = join(dir, m);
                listing.entries.iter().find(|e| e.path == member_path)
            })
            .collect();
        if members.is_empty() {
            return Task::none();
        }
        let needs_password = tab.password.is_none() && members.iter().any(|e| e.encrypted);
        // Start from a clean folder, an earlier visit may have left other volumes
        let _ = std::fs::remove_dir_all(&temp_root);
        let operation = Operation::Open {
            archive: tab.path.clone(),
            password: tab.password.clone(),
            tarball: listing.is_tarball(),
            entries: members.iter().map(|e| e.raw_path.clone()).collect(),
            path: join(dir, &open_name),
            temp_root,
            target: OpenTarget::Tab(entity),
        };
        self.operation_with_password(operation, needs_password)
    }

    fn new_archive_dialog(
        &mut self,
        sources: Vec<PathBuf>,
        dest: Option<PathBuf>,
    ) -> Task<Message> {
        let dest = dest
            .or_else(|| {
                sources
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
            })
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let name = match &sources[..] {
            [single] => single
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            _ => fl!("untitled-archive"),
        };
        let name = if sources.len() > 1 {
            dest.file_name()
                .map_or(name.clone(), |n| n.to_string_lossy().into_owned())
        } else {
            name
        };
        self.push_dialog(DialogPage::NewArchive(NewArchive {
            sources,
            dest,
            name,
            format: self.config.default_format,
            level: self.config.compression_level,
            password: String::new(),
            password_hidden: true,
            encrypt_names: true,
        }))
    }

    fn handle_action(&mut self, entity_opt: Option<Entity>, action: Action) -> Task<Message> {
        let entity = entity_opt.unwrap_or_else(|| self.tab_model.active());
        match action {
            Action::About => return self.update(Message::ToggleContextPage(ContextPage::About)),
            Action::AddFiles | Action::AddFolder => {
                // In a folder, "Add" puts the selection into a new archive, like 7-Zip
                if let Some((_, tab)) = self.tab(Some(entity))
                    && !tab.is_archive()
                    && tab.is_ready()
                {
                    let sources = tab.selected_fs_paths();
                    let dest = Some(tab.dir.clone());
                    return self.new_archive_dialog(sources, dest);
                }
                if self.tab(Some(entity)).is_some_and(|(_, t)| t.is_writable()) {
                    let folders = action == Action::AddFolder;
                    let title = if folders {
                        fl!("choose-folders-to-add")
                    } else {
                        fl!("choose-files-to-add")
                    };
                    let start = self.tab(Some(entity)).map(|(_, t)| t.containing_dir());
                    return file_chooser(Chooser::AddTo(entity), folders, true, title, start);
                }
            }
            Action::ClearRecents => self.set_recents(Vec::new()),
            Action::Benchmark => {
                self.context_page = ContextPage::Benchmark;
                self.core.window.show_context = true;
                // Like 7-Zip, it starts right away the first time
                if self.benchmark.report.is_none() && self.benchmark.handle.is_none() {
                    return self.update(Message::BenchmarkStart);
                }
            }
            Action::DeleteTempFiles => {
                let in_use: Vec<PathBuf> = self
                    .tab_model
                    .iter()
                    .filter_map(|e| self.tab_model.data::<Tab>(e))
                    .filter_map(|t| t.temp_dir.as_ref().map(|d| d.path().to_path_buf()))
                    .collect();
                let (paths, size) = crate::folder::temporary_files(&in_use);
                if paths.is_empty() {
                    return self.toast(widget::Toast::new(fl!("no-temp-files")));
                }
                return self.push_dialog(DialogPage::DeleteTemp { paths, size });
            }
            Action::SplitFile => {
                if let Some((_, tab)) = self.tab(Some(entity))
                    && !tab.is_archive()
                    && let Some(source) = single_selected_file(tab)
                {
                    let total = std::fs::metadata(&source).map_or(0, |m| m.len());
                    let dest = display_path(&tab.dir);
                    return self.push_dialog(DialogPage::Split {
                        source,
                        total,
                        dest,
                        size: crate::split::PRESETS[0].to_string(),
                    });
                }
            }
            Action::CombineFiles => {
                if let Some((_, tab)) = self.tab(Some(entity))
                    && !tab.is_archive()
                    && let Some(first) = single_selected_file(tab)
                {
                    let parts = crate::split::parts(&first);
                    if parts.is_empty() {
                        return self.error_dialog(fl!("combine-not-first"));
                    }
                    let total = parts
                        .iter()
                        .filter_map(|p| std::fs::metadata(p).ok())
                        .map(|m| m.len())
                        .sum();
                    let dest = display_path(&tab.dir);
                    return self.push_dialog(DialogPage::Combine {
                        first,
                        parts: parts.len(),
                        total,
                        dest,
                    });
                }
            }
            Action::ResetColumns => {
                config_set!(self, columns, Column::defaults());
                self.apply_tab_options();
            }
            Action::Checksum(method) => return self.checksum(entity, method),
            Action::AddToSidebar => {
                if let Some((_, tab)) = self.tab(Some(entity))
                    && !tab.is_archive()
                {
                    // The selected folders, or the folder being browsed
                    let mut dirs: Vec<PathBuf> = tab
                        .selected()
                        .filter(|i| i.is_dir)
                        .filter_map(|i| i.fs_path.clone())
                        .collect();
                    if dirs.is_empty() && tab.selected_count() == 0 {
                        dirs.push(tab.dir.clone());
                    }
                    let mut favorites = self.config.favorites.clone();
                    for dir in dirs {
                        let favorite = Favorite::from_path(dir);
                        if !favorites.contains(&favorite) {
                            favorites.push(favorite);
                        }
                    }
                    if favorites != self.config.favorites {
                        self.set_favorites(favorites);
                    }
                }
            }
            Action::Delete | Action::DeletePermanently => {
                // Files in a folder: to the Trash, or for good after confirming
                if let Some((_, tab)) = self.tab(Some(entity))
                    && !tab.is_archive()
                    && tab.is_ready()
                {
                    let paths = tab.selected_fs_paths();
                    if paths.is_empty() {
                        return Task::none();
                    }
                    if action == Action::DeletePermanently {
                        return self.push_dialog(DialogPage::DeleteFiles { paths });
                    }
                    let since = crate::trash::now();
                    return cosmic::task::future(async move {
                        let moved = paths.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            crate::trash::move_to_trash(&moved)
                        })
                        .await
                        .unwrap_or_else(|err| Err(err.to_string()));
                        Message::Trashed(paths, since, result)
                    });
                }
                // Items in an archive: always removed for good, so always confirmed
                if let Some((_, tab)) = self.tab(Some(entity))
                    && tab.is_writable()
                {
                    let paths = tab.selected_paths();
                    if !paths.is_empty() {
                        return self.push_dialog(DialogPage::Delete { entity, paths });
                    }
                }
            }
            Action::ExtractHere => {
                if let Some((_, tab)) = self.tab(Some(entity))
                    && tab.is_ready()
                    && (tab.is_archive() || tab.selected().any(|i| i.is_archive))
                {
                    let dest = tab.containing_dir();
                    return self.extract(entity, dest);
                }
            }
            Action::ExtractTo => {
                if let Some((_, tab)) = self.tab(Some(entity))
                    && tab.is_ready()
                    && (tab.is_archive() || tab.selected().any(|i| i.is_archive))
                {
                    // Ask where, starting with the folder being browsed or the one the
                    // archive is in
                    let (title, whole) = if tab.is_archive() {
                        match tab.selected_count() {
                            0 => (fl!("extract-title", name = tab.title.clone()), true),
                            items => (
                                fl!(
                                    "extract-items-title",
                                    items = items,
                                    name = tab.title.clone()
                                ),
                                false,
                            ),
                        }
                    } else {
                        let archives = tab.selected_archives();
                        let title = match &archives[..] {
                            [archive] => fl!("extract-title", name = tab_name(archive)),
                            _ => fl!("extract-archives-title", items = archives.len()),
                        };
                        (title, true)
                    };
                    let dest = display_path(&tab.containing_dir());
                    return self.push_dialog(DialogPage::Extract {
                        entity,
                        title,
                        dest,
                        layout: self.config.extract_layout,
                        overwrite: self.config.overwrite,
                        whole,
                    });
                }
            }
            Action::GoUp => return self.tab_message(Some(entity), tab::Message::GoUp),
            Action::ItemDown => return self.tab_message(Some(entity), tab::Message::ItemDown),
            Action::ItemLeft => return self.tab_message(Some(entity), tab::Message::ItemLeft),
            Action::ItemRight => return self.tab_message(Some(entity), tab::Message::ItemRight),
            Action::ViewGrid | Action::ViewList => {
                let view = if action == Action::ViewGrid {
                    View::Grid
                } else {
                    View::List
                };
                if view != self.config.view {
                    config_set!(self, view, view);
                    self.apply_tab_options();
                    return self.scroll_to_selection();
                }
            }
            Action::ZoomIn | Action::ZoomOut | Action::ZoomDefault => {
                let view = self.config.view;
                let mut sizes = self.config.icon_sizes;
                match action {
                    Action::ZoomIn => sizes.zoom_in(view),
                    Action::ZoomOut => sizes.zoom_out(view),
                    _ => sizes.zoom_default(view),
                }
                if sizes != self.config.icon_sizes {
                    config_set!(self, icon_sizes, sizes);
                    self.apply_tab_options();
                    return self.scroll_to_selection();
                }
            }
            Action::ItemUp => return self.tab_message(Some(entity), tab::Message::ItemUp),
            Action::NewArchive => {
                let dest = self.tab(Some(entity)).map(|(_, t)| t.containing_dir());
                return self.new_archive_dialog(Vec::new(), dest);
            }
            Action::Open => return self.tab_message(Some(entity), tab::Message::Open),
            Action::OpenArchive => {
                let start = self.tab(Some(entity)).map(|(_, t)| t.containing_dir());
                return file_chooser(
                    Chooser::OpenArchives,
                    false,
                    true,
                    fl!("choose-archive"),
                    start,
                );
            }
            Action::OpenRecent(index) => {
                if let Some(path) = self.state.recent_archives.get(index).cloned() {
                    return self.open_archive(path);
                }
            }
            Action::Quit => return self.exit(),
            Action::Reload => return self.load_tab(entity),
            Action::Rename => {
                // A file or folder on disk
                if let Some((_, tab)) = self.tab(Some(entity))
                    && !tab.is_archive()
                {
                    let selected: Vec<PathBuf> =
                        tab.selected().filter_map(|i| i.fs_path.clone()).collect();
                    if let [path] = &selected[..] {
                        return self.rename_file(path.clone());
                    }
                    return Task::none();
                }
                if let Some((_, tab)) = self.tab(Some(entity))
                    && tab.is_writable()
                    && let [path] = &tab.selected_paths()[..]
                {
                    let name = file_name(path).to_string();
                    return self.push_dialog(DialogPage::Rename {
                        entity,
                        from: path.clone(),
                        name,
                    });
                }
            }
            Action::SearchActivate => {
                if self.tab(Some(entity)).is_some_and(|(_, t)| t.is_ready()) {
                    self.search_active = true;
                    return widget::text_input::focus(self.search_id.clone());
                }
            }
            Action::SelectAll => return self.tab_message(Some(entity), tab::Message::SelectAll),
            Action::SetSort(heading, ascending) => {
                return self.tab_message(Some(entity), tab::Message::SetSort(heading, ascending));
            }
            Action::Settings => {
                return self.update(Message::ToggleContextPage(ContextPage::Settings));
            }
            Action::TabClose => return self.update(Message::TabClose(Some(entity))),
            Action::TabNext | Action::TabPrev => {
                let len = self.tab_model.len();
                if len > 1
                    && let Some(position) = self.tab_model.position(self.tab_model.active())
                {
                    let position = usize::from(position);
                    let next = if action == Action::TabNext {
                        (position + 1) % len
                    } else {
                        (position + len - 1) % len
                    };
                    if let Some(next) = self.tab_model.entity_at(next as u16) {
                        return self.update(Message::TabActivate(next));
                    }
                }
            }
            Action::TestArchive => {
                if let Some((_, tab)) = self.tab(Some(entity))
                    && tab.is_ready()
                    && !tab.is_archive()
                {
                    let archives = tab.selected_archives();
                    let tasks: Vec<_> = archives
                        .into_iter()
                        .map(|archive| {
                            self.operation(Operation::Test {
                                archive,
                                password: None,
                            })
                        })
                        .collect();
                    return Task::batch(tasks);
                }
                if let Some((_, tab)) = self.tab(Some(entity))
                    && tab.is_ready()
                {
                    let needs_password = tab.needs_password_for_selection();
                    let operation = Operation::Test {
                        archive: tab.path.clone(),
                        password: tab.password.clone(),
                    };
                    return self.operation_with_password(operation, needs_password);
                }
            }
            Action::ToggleDetails => {
                let show =
                    !(self.core.window.show_context && self.context_page == ContextPage::Details);
                config_set!(self, show_details, show);
                self.context_page = ContextPage::Details;
                self.core.window.show_context = show;
            }
            Action::ToggleFoldersFirst => {
                config_set!(self, folders_first, !self.config.folders_first);
                self.apply_tab_options();
            }
            Action::ToggleShowHidden => {
                config_set!(self, show_hidden, !self.config.show_hidden);
                self.apply_tab_options();
            }
            Action::EditLocation => {
                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity) {
                    tab.location_input = Some(tab.location_text());
                    let id = tab.location_id.clone();
                    return Task::batch([
                        widget::text_input::focus(id.clone()),
                        widget::text_input::select_all(id),
                    ]);
                }
                let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
                return self.open_folder(home);
            }
            Action::OpenAsArchive => {
                // A file inside the open archive
                if let Some((_, tab)) = self.tab(Some(entity))
                    && tab.is_archive()
                    && let [item] = &tab.selected().collect::<Vec<_>>()[..]
                    && !item.is_dir
                {
                    let path = item.path.clone();
                    return self.open_nested(entity, &path);
                }
                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity)
                    && !tab.is_archive()
                    && let [path] = &tab.selected_fs_paths()[..]
                {
                    tab.set_archive(path.clone());
                    self.sync_tab_header(entity);
                    return Task::batch([self.load_tab(entity), self.update_title()]);
                }
            }
            Action::OpenInNewTab => {
                let Some((_, tab)) = self.tab(Some(entity)) else {
                    return Task::none();
                };
                let targets: Vec<(PathBuf, bool)> = tab
                    .selected()
                    .filter(|i| i.is_dir || i.is_archive)
                    .filter_map(|i| Some((i.fs_path.clone()?, i.is_dir)))
                    .collect();
                let tasks: Vec<_> = targets
                    .into_iter()
                    .map(|(path, is_dir)| {
                        if is_dir {
                            self.open_folder(path)
                        } else {
                            self.open_archive(path)
                        }
                    })
                    .collect();
                return Task::batch(tasks);
            }
            Action::OpenInNewWindow => {
                let Some((_, tab)) = self.tab(Some(entity)) else {
                    return Task::none();
                };
                let paths: Vec<PathBuf> = tab
                    .selected()
                    .filter(|i| i.is_dir || i.is_archive)
                    .filter_map(|i| i.fs_path.clone())
                    .collect();
                for path in paths {
                    if let Err(err) = open_in_new_window(&path) {
                        return self.error_dialog(err);
                    }
                }
            }
            Action::TabNew => {
                let dir = self
                    .tab(Some(entity))
                    .map(|(_, t)| t.containing_dir())
                    .or_else(dirs::home_dir)
                    .unwrap_or_else(|| PathBuf::from("/"));
                return self.open_folder(dir);
            }
        }
        Task::none()
    }

    fn apply_tab_options(&mut self) {
        let entities: Vec<Entity> = self.tab_model.iter().collect();
        for entity in entities {
            if let Some(tab) = self.tab_model.data_mut::<Tab>(entity) {
                tab.set_options(
                    self.config.folders_first,
                    self.config.single_click,
                    self.config.show_hidden,
                );
                tab.set_view(self.config.view, self.config.icon_sizes);
                tab.seven_zip.clone_from(&self.seven_zip);
                // A tab whose columns are being dragged has the newest ones
                if tab.column_drag.is_none() {
                    tab.columns = Column::validate(&self.config.columns);
                }
            }
        }
    }

    fn tab_message(&mut self, entity_opt: Option<Entity>, message: tab::Message) -> Task<Message> {
        let entity = entity_opt.unwrap_or_else(|| self.tab_model.active());
        let modifiers = self.modifiers;
        let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
            return Task::none();
        };
        let was_archive = (tab.is_archive(), tab.title.clone());
        let commands = tab.update(message, modifiers);
        let scrollable_id = tab.scrollable_id.clone();
        let location_id = tab.location_id.clone();
        if was_archive != (tab.is_archive(), tab.title.clone()) {
            self.sync_tab_header(entity);
        }
        let mut tasks = Vec::with_capacity(commands.len() + 1);
        for command in commands {
            match command {
                tab::Command::Action(action) => {
                    tasks.push(self.handle_action(Some(entity), action))
                }
                tab::Command::OpenEntry(path) => tasks.push(self.open_entry(entity, &path)),
                tab::Command::SaveColumns(columns) => {
                    config_set!(self, columns, columns);
                    self.apply_tab_options();
                }
                tab::Command::Reload => tasks.push(self.load_tab(entity)),
                tab::Command::OpenNested(path) => tasks.push(self.open_nested(entity, &path)),
                tab::Command::OpenFile(path) => open_path(&path),
                tab::Command::OpenArchiveTab(path) => tasks.push(self.open_archive(path)),
                tab::Command::Navigate(path) => tasks.push(self.navigate(entity, path)),
                tab::Command::CheckPassword(password) => {
                    tasks.push(self.check_password(entity, password));
                }
                tab::Command::FocusLocation => {
                    tasks.push(widget::text_input::focus(location_id.clone()));
                    tasks.push(widget::text_input::select_all(location_id.clone()));
                }
                tab::Command::ScrollTo(y) => tasks.push(scrollable::scroll_to(
                    scrollable_id.clone(),
                    AbsoluteOffset {
                        x: None,
                        y: Some(y),
                    },
                )),
                tab::Command::Surface(action) => {
                    // re-type the tab's surface action the way its messages are re-typed
                    let action =
                        action.map(move |message| Message::TabMessage(Some(entity), message));
                    tasks.push(self.update(Message::Surface(action)));
                }
            }
        }
        tasks.push(self.update_title());
        Task::batch(tasks)
    }

    fn operation_complete(
        &mut self,
        id: u64,
        result: Result<Outcome, sevenzip::Error>,
    ) -> Task<Message> {
        let Some((operation, _controller)) = self.pending.remove(&id) else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        match result {
            Ok(outcome) => {
                if operation.modifies_archive() {
                    let archive = operation.archive().to_path_buf();
                    tasks.push(self.reload_archive(&archive));
                }
                match &operation {
                    Operation::Open {
                        target: OpenTarget::DefaultApp,
                        ..
                    } => {
                        if let Some(path) = &outcome.path {
                            open_path(path);
                        }
                    }
                    Operation::Open {
                        target: OpenTarget::Tab(entity),
                        path: entered,
                        temp_root,
                        ..
                    } => {
                        let entity = *entity;
                        if let Some(file) = outcome.path.clone()
                            && let Some(tab) = self.tab_model.data_mut::<Tab>(entity)
                            && tab.is_archive()
                        {
                            tab.enter_nested(file, entered.clone(), temp_root.clone());
                            self.sync_tab_header(entity);
                            tasks.push(self.scroll_top(entity));
                            tasks.push(self.load_tab(entity));
                            tasks.push(self.update_title());
                        }
                    }
                    Operation::Extract { dest, .. } => {
                        let folder = match &outcome.path {
                            Some(path) if path.is_dir() => path.clone(),
                            _ => dest.clone(),
                        };
                        if self.config.open_folder_after_extract && !self.exit_when_idle {
                            open_path(&folder);
                        }
                        let (refresh, _) = self.refresh_folder(dest, outcome.path.clone());
                        tasks.push(refresh);
                        let toast = widget::Toast::new(operation.completed_text())
                            .action(fl!("show-in-folder"), move |_| {
                                Message::OpenPath(folder.clone())
                            });
                        tasks.push(self.toast(toast));
                    }
                    Operation::Split { dest_dir, .. } | Operation::Combine { dest_dir, .. } => {
                        let (refresh, _) = self.refresh_folder(dest_dir, outcome.path.clone());
                        tasks.push(refresh);
                        let folder = dest_dir.clone();
                        let toast = widget::Toast::new(operation.completed_text())
                            .action(fl!("show-in-folder"), move |_| {
                                Message::OpenPath(folder.clone())
                            });
                        tasks.push(self.toast(toast));
                    }
                    Operation::Checksum { method, names, .. } => {
                        if let Some(report) = outcome.checksums {
                            let title = match &names[..] {
                                [name] => name.file_name().map_or_else(
                                    || name.display().to_string(),
                                    |n| n.to_string_lossy().into_owned(),
                                ),
                                names => fl!("items", items = names.len()),
                            };
                            self.checksums = Some(ChecksumResult {
                                title,
                                method: *method,
                                report,
                            });
                            self.context_page = ContextPage::Checksums;
                            self.core.window.show_context = true;
                        }
                    }
                    Operation::Create { output, .. } => {
                        tasks.push(self.toast(widget::Toast::new(operation.completed_text())));
                        // Show the new archive in the folder it was made in, or open it
                        let dir = output.parent().map(Path::to_path_buf).unwrap_or_default();
                        let (refresh, shown) = self.refresh_folder(&dir, Some(output.clone()));
                        tasks.push(refresh);
                        if !shown {
                            tasks.push(self.open_archive(output.clone()));
                        }
                    }
                    _ => {
                        tasks.push(self.toast(widget::Toast::new(operation.completed_text())));
                    }
                }
            }
            Err(sevenzip::Error::PasswordRequired | sevenzip::Error::WrongPassword)
                if !matches!(operation, Operation::Create { .. }) =>
            {
                let wrong = operation_has_password(&operation);
                tasks.push(self.push_dialog(DialogPage::Password {
                    operation: Box::new(operation),
                    password: String::new(),
                    hidden: true,
                    wrong,
                }));
            }
            Err(sevenzip::Error::Cancelled) => {
                tasks.push(self.toast(widget::Toast::new(fl!("cancelled"))));
            }
            Err(err) => {
                let body = format!(
                    "{}\n\n{err}",
                    operation.pending_text().trim_end_matches('…')
                );
                tasks.push(self.error_dialog(body));
            }
        }

        if self.exit_when_idle && self.pending.is_empty() && self.dialog_pages.is_empty() {
            return self.exit();
        }
        Task::batch(tasks)
    }

    fn welcome_view(&self) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxs,
            space_s,
            space_m,
            space_l,
            ..
        } = theme::spacing();

        let mut column = widget::column::with_capacity(6)
            .align_x(Alignment::Center)
            .spacing(space_s)
            .max_width(520.0);
        column = column.push(icon::from_name(Self::APP_ID).size(128).icon());
        column = column.push(widget::text::title1(fl!("welcome-title")));

        if self.seven_zip.is_none() {
            column = column.push(
                widget::warning(fl!("seven-zip-missing-body"))
                    .on_close(Message::ToggleContextPage(ContextPage::Settings)),
            );
        } else {
            column = column.push(widget::text::body(fl!("welcome-body")));
        }

        column = column.push(
            widget::row::with_children([
                widget::button::suggested(fl!("open-archive"))
                    .leading_icon(icon::from_name("folder-open-symbolic").size(16))
                    .on_press(Message::Action(None, Action::OpenArchive))
                    .into(),
                widget::button::standard(fl!("new-archive"))
                    .leading_icon(icon::from_name("list-add-symbolic").size(16))
                    .on_press(Message::Action(None, Action::NewArchive))
                    .into(),
            ])
            .spacing(space_s),
        );

        if !self.state.recent_archives.is_empty() {
            let mut list = widget::list_column();
            for (i, path) in self.state.recent_archives.iter().enumerate() {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                let location = path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                list = list.add(
                    widget::button::custom(
                        widget::row::with_children([
                            widget::icon::icon(crate::mime_icon::mime_icon(
                                crate::mime_icon::mime_for_name(&name),
                                32,
                            ))
                            .size(32)
                            .into(),
                            widget::column::with_children([
                                widget::text::body(name).into(),
                                widget::text::caption(location).into(),
                            ])
                            .width(Length::Fill)
                            .into(),
                        ])
                        .spacing(space_s)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([space_xxs, space_s])
                    .class(theme::Button::MenuItem)
                    .on_press(Message::Action(None, Action::OpenRecent(i))),
                );
            }
            column =
                column.push(widget::space::vertical().height(Length::Fixed(f32::from(space_m))));
            column = column.push(
                widget::row::with_children([
                    widget::text::heading(fl!("recent-archives")).into(),
                    widget::space::horizontal().into(),
                    widget::button::link(fl!("clear-recents"))
                        .on_press(Message::Action(None, Action::ClearRecents))
                        .into(),
                ])
                .align_y(Alignment::Center),
            );
            column = column.push(list);
        }

        widget::scrollable(
            widget::container(column)
                .width(Length::Fill)
                .padding(space_l)
                .align_x(Alignment::Center),
        )
        .height(Length::Fill)
        .into()
    }

    /// Details of the selected files and folders on disk.
    fn folder_details(tab: &Tab) -> Element<'_, Message> {
        let selected: Vec<&tab::Item> = tab.selected().collect();
        let mut sections: Vec<Element<'_, Message>> = Vec::new();
        match &selected[..] {
            [] => {
                let files = tab.items.iter().filter(|i| !i.is_dir).count();
                let folders = tab.items.len() - files;
                sections.push(
                    settings::section()
                        .title(tab.title.clone())
                        .add(settings::item(
                            fl!("path"),
                            widget::text::body(display_path(&tab.dir)),
                        ))
                        .add(settings::item(
                            fl!("files"),
                            widget::text::body(files.to_string()),
                        ))
                        .add(settings::item(
                            fl!("folders"),
                            widget::text::body(folders.to_string()),
                        ))
                        .into(),
                );
            }
            [item] => {
                let mut section = settings::section().title(item.name.clone());
                if let Some(path) = &item.fs_path {
                    section = section.add(settings::item(
                        fl!("path"),
                        widget::text::body(display_path(path)),
                    ));
                }
                if !item.is_dir {
                    section = section.add(settings::item(
                        fl!("size"),
                        widget::text::body(format_size(item.size)),
                    ));
                } else if let Some(children) = item.children {
                    section = section.add(settings::item(
                        fl!("contents"),
                        widget::text::body(fl!("items", items = children)),
                    ));
                }
                if let Some(modified) = &item.modified {
                    section = section.add(settings::item(
                        fl!("modified"),
                        widget::text::body(whole_seconds(modified)),
                    ));
                }
                if item.is_archive {
                    section = section.add(settings::item(
                        fl!("type"),
                        widget::text::body(fl!("archive")),
                    ));
                }
                sections.push(section.into());
            }
            items => {
                let size: u64 = items.iter().filter(|i| !i.is_dir).map(|i| i.size).sum();
                sections.push(
                    settings::section()
                        .title(fl!("selection"))
                        .add(settings::item(
                            fl!("contents"),
                            widget::text::body(fl!("items", items = items.len())),
                        ))
                        .add(settings::item(
                            fl!("size"),
                            widget::text::body(format_size(size)),
                        ))
                        .into(),
                );
            }
        }
        settings::view_column(sections).into()
    }

    /// 7-Zip's Benchmark window, in the side panel.
    fn benchmark_view(&self) -> Element<'_, Message> {
        let cosmic_theme::Spacing {
            space_xxs, space_m, ..
        } = theme::spacing();
        let state = &self.benchmark;
        let options = state.options;
        let running = state.handle.is_some();
        let gips = |mips: f64| format!("{:.3} GIPS", mips / 1000.0);
        let speed = |kib: f64| format!("{:.1} MB/s", kib / 1024.0);
        let usage = |percent: f64| format!("{percent:.0}%");
        let dash = || "…".to_string();

        // The settings, which take effect on the next start
        let selected = |list: &[u32], value: u32| list.iter().position(|&v| v == value);
        let set = move |f: &dyn Fn(&mut benchmark::Options)| {
            let mut options = options;
            f(&mut options);
            Message::BenchmarkOptions(options)
        };
        let dictionary = Element::from(widget::dropdown(
            &self.benchmark_labels.0,
            selected(&benchmark::DICTIONARY_SIZES, options.dictionary),
            |i| i,
        ))
        .map(move |i| set(&|o| o.dictionary = benchmark::DICTIONARY_SIZES[i]));
        let threads = Element::from(widget::dropdown(
            &self.benchmark_labels.1,
            Some(options.threads.saturating_sub(1) as usize),
            |i| i,
        ))
        .map(move |i| set(&|o| o.threads = i as u32 + 1));
        let passes = Element::from(widget::dropdown(
            &self.benchmark_labels.2,
            selected(&benchmark::PASSES, options.passes),
            |i| i,
        ))
        .map(move |i| set(&|o| o.passes = benchmark::PASSES[i]));
        let memory = state
            .report
            .as_ref()
            .and_then(|r| r.ram_usage_mb.map(|used| (used, r.ram_size_mb)))
            .map_or_else(dash, |(used, size)| match size {
                Some(size) => format!("{used} MB / {size} MB"),
                None => format!("{used} MB"),
            });
        let mut settings_section = settings::section()
            .add(settings::item(fl!("benchmark-dictionary"), dictionary))
            .add(settings::item(
                fl!("benchmark-threads"),
                widget::row::with_children([
                    threads,
                    widget::text::body(format!("/ {}", benchmark::hardware_threads())).into(),
                ])
                .align_y(Alignment::Center)
                .spacing(space_xxs),
            ))
            .add(settings::item(fl!("benchmark-passes"), passes))
            .add(settings::item(
                fl!("benchmark-memory"),
                widget::text::body(memory),
            ));
        if running || state.report.is_some() {
            settings_section = settings_section.add(settings::item(
                fl!("benchmark-elapsed"),
                widget::text::body(format!("{:.1} s", state.elapsed.as_secs_f64())),
            ));
        }
        let done = state
            .report
            .as_ref()
            .map_or(0, |r| r.passes_done(options.dictionary));
        settings_section = settings_section.add(settings::item(
            fl!("benchmark-passes-done"),
            widget::text::body(format!("{done} / {}", options.passes)),
        ));

        let button = if running {
            widget::button::destructive(fl!("benchmark-stop")).on_press(Message::BenchmarkStop)
        } else {
            widget::button::suggested(if state.report.is_some() {
                fl!("benchmark-restart")
            } else {
                fl!("benchmark-start")
            })
            .on_press_maybe(self.seven_zip.is_some().then_some(Message::BenchmarkStart))
        };

        let mut column = widget::column::with_capacity(8)
            .spacing(space_m)
            .push(widget::text::body(fl!("benchmark-description")))
            .push(settings_section)
            .push(widget::row::with_children([
                widget::space::horizontal().into(),
                button.into(),
            ]));

        if let Some(error) = &state.error {
            column = column.push(widget::text::body(error.clone()).class(theme::Text::Accent));
        }

        // Current pass and the average so far, for each direction
        let report = state.report.clone().unwrap_or_default();
        let current = report.current();
        let resulting = report.resulting();
        let table =
            |title: String, pick: fn((benchmark::Stat, benchmark::Stat)) -> benchmark::Stat| {
                let current = current.map(pick);
                let resulting = resulting.map(pick);
                let row = |label: String, value: &dyn Fn(benchmark::Stat) -> String| {
                    widget::row::with_children([
                        widget::text::body(label).width(Length::Fill).into(),
                        widget::text::body(current.map_or_else(dash, value))
                            .width(Length::Fixed(110.0))
                            .into(),
                        widget::text::body(resulting.map_or_else(dash, value))
                            .width(Length::Fixed(110.0))
                            .into(),
                    ])
                    .spacing(space_xxs)
                };
                settings::section()
                    .title(title)
                    .add(
                        widget::row::with_children([
                            widget::space::horizontal().width(Length::Fill).into(),
                            widget::text::caption_heading(fl!("benchmark-current"))
                                .width(Length::Fixed(110.0))
                                .into(),
                            widget::text::caption_heading(fl!("benchmark-resulting"))
                                .width(Length::Fixed(110.0))
                                .into(),
                        ])
                        .spacing(space_xxs),
                    )
                    .add(row(fl!("benchmark-speed"), &|s| speed(s.speed)))
                    .add(row(fl!("benchmark-usage"), &|s| usage(s.usage)))
                    .add(row(fl!("benchmark-rating-usage"), &|s| {
                        gips(s.rating_per_usage)
                    }))
                    .add(row(fl!("benchmark-rating"), &|s| gips(s.rating)))
            };
        column = column
            .push(table(fl!("benchmark-compressing"), |p| p.0))
            .push(table(fl!("benchmark-decompressing"), |p| p.1));

        let total = report.total_rating();
        column = column.push(
            settings::section()
                .title(fl!("benchmark-total"))
                .add(settings::item(
                    fl!("benchmark-usage"),
                    widget::text::body(total.map_or_else(dash, |t| usage(t.usage))),
                ))
                .add(settings::item(
                    fl!("benchmark-rating-usage"),
                    widget::text::body(total.map_or_else(dash, |t| gips(t.rating_per_usage))),
                ))
                .add(settings::item(
                    fl!("benchmark-rating"),
                    widget::text::body(total.map_or_else(dash, |t| gips(t.rating))),
                )),
        );

        // The computer, as 7-Zip describes it
        if !report.cpu.is_empty() || !report.frequencies.is_empty() {
            let mut info = widget::column::with_capacity(4).spacing(space_xxs);
            if !report.cpu.is_empty() {
                info = info.push(widget::text::body(report.cpu.clone()));
            }
            for line in &report.frequencies {
                info = info.push(widget::text::caption(line.clone()));
            }
            if !report.version.is_empty() {
                info = info.push(widget::text::caption(report.version.clone()));
            }
            column = column.push(info);
        }
        column.into()
    }

    /// Calculates checksums of the selection, like 7-Zip's CRC menu.
    fn checksum(&mut self, entity: Entity, method: HashMethod) -> Task<Message> {
        let Some(tab) = self.tab_model.data_mut::<Tab>(entity) else {
            return Task::none();
        };
        if !tab.is_archive() {
            let names: Vec<PathBuf> = tab
                .selected()
                .filter_map(|i| i.fs_path.as_deref()?.strip_prefix(&tab.dir).ok())
                .map(Path::to_path_buf)
                .collect();
            if names.is_empty() {
                return Task::none();
            }
            let dir = tab.dir.clone();
            return self.operation(Operation::Checksum {
                method,
                dir,
                names,
                archive: None,
                password: None,
                tarball: false,
                entries: Vec::new(),
                temp_root: PathBuf::new(),
            });
        }

        // Entries of an archive are extracted to a private folder first
        let Some(listing) = tab.listing.clone() else {
            return Task::none();
        };
        let base = tab.selection_parent();
        let names: Vec<PathBuf> = tab
            .selected()
            .map(|i| {
                let relative = i.path.strip_prefix(base.as_str()).unwrap_or(&i.path);
                PathBuf::from(relative.trim_start_matches('/'))
            })
            .collect();
        if names.is_empty() {
            return Task::none();
        }
        let entries = tab.selected_command_paths();
        let needs_password = tab.needs_password_for_selection();
        let temp_root = match tab.temp_root() {
            Ok(root) => root,
            Err(err) => return self.error_dialog(err.to_string()),
        };
        let operation = Operation::Checksum {
            method,
            dir: PathBuf::from(base),
            names,
            archive: Some(tab.path.clone()),
            password: tab.password.clone(),
            tarball: listing.is_tarball(),
            entries,
            temp_root,
        };
        self.operation_with_password(operation, needs_password)
    }

    /// The results of the last checksum calculation.
    fn checksums_view(&self) -> Element<'_, Message> {
        /// Folders can hold thousands of files: list the first ones, the sums cover all
        const MAX_FILES: usize = 200;
        let cosmic_theme::Spacing {
            space_xxs, space_m, ..
        } = theme::spacing();

        let Some(result) = &self.checksums else {
            return widget::text::body(fl!("no-checksums")).into();
        };
        let report = &result.report;
        let compare = self.checksum_compare.trim();
        let matches = |value: &str| !compare.is_empty() && value.eq_ignore_ascii_case(compare);

        let hash_row = |label: String, value: &str| -> Element<'_, Message> {
            let matched = matches(value);
            // Long hashes have no spaces: break them anywhere
            let mut text = widget::text::monotext(value.to_string())
                .wrapping(cosmic::iced::widget::text::Wrapping::Glyph)
                .width(Length::Fill);
            if matched {
                text = text.class(theme::Text::Accent);
            }
            let mut heading = widget::row::with_capacity(2)
                .spacing(space_xxs)
                .align_y(Alignment::Center)
                .push(widget::text::caption_heading(label));
            if matched {
                heading = heading.push(
                    widget::text::caption_heading(fl!("checksum-matches"))
                        .class(theme::Text::Accent),
                );
            }
            let copy = widget::tooltip(
                widget::button::icon(icon::from_name("edit-copy-symbolic"))
                    .on_press(Message::CopyText(value.to_string())),
                widget::text::body(fl!("copy")),
                widget::tooltip::Position::Left,
            );
            widget::row::with_capacity(2)
                .spacing(space_xxs)
                .align_y(Alignment::Center)
                .push(
                    widget::column::with_capacity(2)
                        .spacing(space_xxs)
                        .width(Length::Fill)
                        .push(heading)
                        .push(text),
                )
                .push(copy)
                .into()
        };

        let mut column = widget::column::with_capacity(4).spacing(space_m);

        // Paste a published checksum to see whether one of these is the same
        let any_match = report
            .files
            .iter()
            .flat_map(|f| f.values.iter())
            .any(|v| matches(v))
            || report.totals.iter().any(|t| matches(&t.value));
        let mut compare_column = widget::column::with_capacity(3)
            .spacing(space_xxs)
            .push(widget::text::heading(fl!("checksum-compare")))
            .push(
                widget::text_input(fl!("checksum-compare-placeholder"), &self.checksum_compare)
                    .on_input(Message::ChecksumCompare)
                    .on_clear(Message::ChecksumCompare(String::new())),
            );
        if !compare.is_empty() {
            compare_column = compare_column.push(if any_match {
                widget::text::body(fl!("checksum-match")).class(theme::Text::Accent)
            } else {
                widget::text::body(fl!("checksum-no-match"))
            });
        }
        column = column.push(compare_column);

        for file in report.files.iter().take(MAX_FILES) {
            let mut section = settings::section().title(file.name.clone());
            if let Some(size) = file.size {
                section = section.add(settings::item(
                    fl!("size"),
                    widget::text::body(format_size(size)),
                ));
            }
            for (method, value) in report.methods.iter().zip(&file.values) {
                if !value.is_empty() {
                    section = section.add(hash_row(checksum::display_name(method), value));
                }
            }
            column = column.push(section);
        }
        if report.files.len() > MAX_FILES {
            let more = report.files.len() - MAX_FILES;
            column = column.push(widget::text::body(fl!("checksum-more-files", items = more)));
        }

        if report.has_totals() {
            let mut section = settings::section()
                .title(fl!("checksum-totals", name = result.title.clone()))
                .add(settings::item(
                    fl!("checksum-files"),
                    widget::text::body(report.files.len().to_string()),
                ))
                .add(settings::item(
                    fl!("checksum-folders"),
                    widget::text::body(report.folders.to_string()),
                ))
                .add(settings::item(
                    fl!("size"),
                    widget::text::body(format_size(report.size)),
                ));
            for total in &report.totals {
                let method = checksum::display_name(&total.method);
                let label = if total.with_names {
                    fl!("checksum-data-and-names", method = method)
                } else {
                    fl!("checksum-data", method = method)
                };
                section = section.add(hash_row(label, &total.value));
            }
            column = column.push(section);
        }

        column.into()
    }

    fn details(&self) -> Element<'_, Message> {
        let yes_no = |value: bool| if value { fl!("yes") } else { fl!("no") };
        let mut sections = Vec::new();

        let Some((_, tab)) = self.tab(None) else {
            return widget::text::body(fl!("no-files-selected")).into();
        };
        if !tab.is_archive() {
            return Self::folder_details(tab);
        }
        let Some(listing) = &tab.listing else {
            return widget::text::body(fl!("loading-archive")).into();
        };

        let selected: Vec<&tab::Item> = tab.selected().collect();
        match &selected[..] {
            [] => {}
            [item] => {
                let mut section = settings::section().title(item.name.clone());
                section = section.add(settings::item(
                    fl!("path"),
                    widget::text::body(item.path.clone()),
                ));
                if item.is_dir {
                    section = section.add(settings::item(
                        fl!("contents"),
                        widget::text::body(fl!("items", items = item.children)),
                    ));
                }
                section = section.add(settings::item(
                    fl!("size"),
                    widget::text::body(format_size(item.size)),
                ));
                if let Some(entry) = item.entry.and_then(|i| listing.entries.get(i)) {
                    if let Some(packed) = entry.packed_size.filter(|_| !item.is_dir) {
                        section = section.add(settings::item(
                            fl!("packed"),
                            widget::text::body(format_size(packed)),
                        ));
                    }
                    if let Some(modified) = &entry.modified {
                        section = section.add(settings::item(
                            fl!("modified"),
                            widget::text::body(whole_seconds(modified)),
                        ));
                    }
                    if let Some(method) = &entry.method {
                        section = section.add(settings::item(
                            fl!("method"),
                            widget::text::body(method.clone()),
                        ));
                    }
                    if let Some(crc) = &entry.crc {
                        section = section
                            .add(settings::item(fl!("crc"), widget::text::body(crc.clone())));
                    }
                    if !item.is_dir {
                        section = section.add(settings::item(
                            fl!("encrypted"),
                            widget::text::body(yes_no(entry.encrypted)),
                        ));
                    }
                    if let Some(comment) = &entry.comment {
                        section = section.add(settings::item(
                            fl!("item-comment"),
                            widget::text::body(comment.clone()),
                        ));
                    }
                }
                sections.push(section.into());
            }
            items => {
                let size: u64 = items.iter().map(|i| i.size).sum();
                sections.push(
                    settings::section()
                        .title(fl!("selection"))
                        .add(settings::item(
                            fl!("contents"),
                            widget::text::body(fl!("items", items = items.len())),
                        ))
                        .add(settings::item(
                            fl!("size"),
                            widget::text::body(format_size(size)),
                        ))
                        .into(),
                );
            }
        }

        let info = &listing.info;
        let root = tab.tree.get("");
        let unpacked = root.map_or(0, |r| r.size);
        let files = root.map_or(0, |r| r.file_count);
        let folders = tab.tree.dirs.len().saturating_sub(1);
        let mut section = settings::section().title(fl!("archive"));
        section = section.add(settings::item(
            fl!("name"),
            widget::text::body(tab.title.clone()),
        ));
        section = section.add(settings::item(
            fl!("type"),
            widget::text::body(listing.display_kind()),
        ));
        section = section.add(settings::item(
            fl!("location"),
            widget::text::body(tab.path.parent().map(display_path).unwrap_or_default()),
        ));
        if let Some(physical) = info.physical_size {
            section = section.add(settings::item(
                fl!("archive-size"),
                widget::text::body(format_size(physical)),
            ));
            if unpacked > 0 {
                let ratio = physical as f64 / unpacked as f64 * 100.0;
                section = section.add(settings::item(
                    fl!("ratio"),
                    widget::text::body(format!("{ratio:.1}%")),
                ));
            }
        }
        section = section.add(settings::item(
            fl!("contents-size"),
            widget::text::body(format_size(unpacked)),
        ));
        section = section.add(settings::item(
            fl!("files"),
            widget::text::body(files.to_string()),
        ));
        section = section.add(settings::item(
            fl!("folders"),
            widget::text::body(folders.to_string()),
        ));
        if let Some(method) = &info.method {
            section = section.add(settings::item(
                fl!("method"),
                widget::text::body(method.clone()),
            ));
        }
        if let Some(solid) = info.solid {
            section = section.add(settings::item(
                fl!("solid"),
                widget::text::body(yes_no(solid)),
            ));
        }
        if let Some(volumes) = info.volumes {
            section = section.add(settings::item(
                fl!("volumes"),
                widget::text::body(volumes.to_string()),
            ));
        }
        let encrypted = tab.password.is_some() || listing.entries.iter().any(|e| e.encrypted);
        section = section.add(settings::item(
            fl!("encrypted"),
            widget::text::body(yes_no(encrypted)),
        ));
        if let Some(comment) = &info.comment {
            section = section.add(settings::item(
                fl!("item-comment"),
                widget::text::body(comment.clone()),
            ));
        }
        if !listing.is_writable() {
            section = section.add(settings::item(
                fl!("read-only"),
                widget::text::body(fl!("read-only-tooltip")),
            ));
        }
        sections.push(section.into());

        settings::view_column(sections).into()
    }

    fn settings(&self) -> Element<'_, Message> {
        let theme_selected = match self.config.app_theme {
            AppTheme::Dark => 1,
            AppTheme::Light => 2,
            AppTheme::System => 0,
        };
        let layout_selected = ExtractLayout::ALL
            .iter()
            .position(|l| *l == self.config.extract_layout);
        let overwrite_selected = OverwriteMode::ALL
            .iter()
            .position(|o| *o == self.config.overwrite);
        let format_selected = ArchiveFormat::ALL
            .iter()
            .position(|f| *f == self.config.default_format);
        let level_selected = CompressionLevel::ALL
            .iter()
            .position(|l| *l == self.config.compression_level);

        let backend_status = match (&self.seven_zip, &self.seven_zip_version) {
            (Some(bin), Some(version)) => format!("{version}\n{}", bin.display()),
            (Some(bin), None) => bin.display().to_string(),
            (None, _) => fl!("backend-not-found"),
        };

        settings::view_column(vec![
            settings::section()
                .title(fl!("appearance"))
                .add(
                    settings::item::builder(fl!("theme")).control(widget::dropdown(
                        &self.app_themes,
                        Some(theme_selected),
                        |index| {
                            Message::AppTheme(match index {
                                1 => AppTheme::Dark,
                                2 => AppTheme::Light,
                                _ => AppTheme::System,
                            })
                        },
                    )),
                )
                .into(),
            settings::section()
                .title(fl!("browsing"))
                .add(
                    settings::item::builder(fl!("single-click"))
                        .toggler(self.config.single_click, Message::SetSingleClick),
                )
                .add(
                    settings::item::builder(fl!("folders-first"))
                        .toggler(self.config.folders_first, |_| {
                            Message::Action(None, Action::ToggleFoldersFirst)
                        }),
                )
                .into(),
            settings::section()
                .title(fl!("extraction"))
                .add(
                    settings::item::builder(fl!("extract-layout")).control(widget::dropdown(
                        &self.layout_labels,
                        layout_selected,
                        |index| Message::SetExtractLayout(ExtractLayout::ALL[index]),
                    )),
                )
                .add(
                    settings::item::builder(fl!("existing-items")).control(widget::dropdown(
                        &self.overwrite_labels,
                        overwrite_selected,
                        |index| Message::SetOverwrite(OverwriteMode::ALL[index]),
                    )),
                )
                .add(settings::item::builder(fl!("open-folder-after")).toggler(
                    self.config.open_folder_after_extract,
                    Message::SetOpenFolderAfterExtract,
                ))
                .into(),
            settings::section()
                .title(fl!("new-archives"))
                .add(
                    settings::item::builder(fl!("default-format")).control(widget::dropdown(
                        &ArchiveFormat::ALL,
                        format_selected,
                        |index| Message::SetDefaultFormat(ArchiveFormat::ALL[index]),
                    )),
                )
                .add(
                    settings::item::builder(fl!("default-level")).control(widget::dropdown(
                        &self.level_labels,
                        level_selected,
                        |index| Message::SetCompressionLevel(CompressionLevel::ALL[index]),
                    )),
                )
                .into(),
            settings::section()
                .title(fl!("backend"))
                .add(
                    widget::column::with_children([
                        widget::text::body(fl!("backend-binary")).into(),
                        widget::text_input(
                            fl!("backend-binary-placeholder"),
                            &self.config.seven_zip_path,
                        )
                        .on_input(Message::SetSevenZipPath)
                        .into(),
                        widget::text::caption(backend_status).into(),
                    ])
                    .spacing(theme::spacing().space_xxs),
                )
                .into(),
        ])
        .into()
    }

    fn new_archive_dialog_view<'a>(&'a self, page: &'a NewArchive) -> widget::Dialog<'a, Message> {
        let cosmic_theme::Spacing {
            space_xxs, space_s, ..
        } = theme::spacing();

        let problem = page.problem();
        let complete = problem.is_none().then_some(Message::DialogComplete);
        let update = move |f: &dyn Fn(&mut NewArchive)| {
            let mut page = page.clone();
            f(&mut page);
            Message::DialogUpdate(DialogPage::NewArchive(page))
        };

        let mut dialog = widget::dialog()
            .title(fl!("create-archive"))
            .icon(icon::from_name(Self::APP_ID).size(64))
            .primary_action(
                widget::button::suggested(fl!("create")).on_press_maybe(complete.clone()),
            )
            .secondary_action(
                widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
            );
        if let Some(problem) = problem.filter(|p| !p.is_empty()) {
            dialog = dialog.tertiary_action(widget::text::body(problem));
        }

        // Contents
        let contents_text = match &page.sources[..] {
            [] => fl!("no-files-selected"),
            sources => {
                let names: Vec<String> = sources
                    .iter()
                    .take(3)
                    .map(|p| {
                        p.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    })
                    .collect();
                let mut text = format!(
                    "{} — {}",
                    fl!("items", items = sources.len()),
                    names.join(", ")
                );
                if sources.len() > 3 {
                    text.push('…');
                }
                text
            }
        };
        dialog = dialog.control(
            widget::column::with_children([
                widget::text::heading(fl!("contents")).into(),
                widget::text::body(contents_text).into(),
                widget::row::with_children([
                    widget::button::standard(fl!("add-more"))
                        .leading_icon(icon::from_name("list-add-symbolic").size(16))
                        .on_press(Message::ChooseFiles(Chooser::CompressSources, false))
                        .into(),
                    widget::button::standard(fl!("add-folders"))
                        .leading_icon(icon::from_name("folder-new-symbolic").size(16))
                        .on_press(Message::ChooseFiles(Chooser::CompressSources, true))
                        .into(),
                ])
                .spacing(space_xxs)
                .into(),
            ])
            .spacing(space_xxs),
        );

        // Name and format
        let format_selected = ArchiveFormat::ALL.iter().position(|f| *f == page.format);
        dialog = dialog.control(
            widget::column::with_children([
                widget::text::heading(fl!("file-name")).into(),
                widget::row::with_children([
                    widget::text_input("", page.name.as_str())
                        .id(self.dialog_text_input.clone())
                        .on_input(move |name| {
                            update(&|p: &mut NewArchive| p.name.clone_from(&name))
                        })
                        .on_submit_maybe(complete.clone().map(|m| move |_| m.clone()))
                        .into(),
                    Element::from(widget::dropdown(
                        &ArchiveFormat::ALL,
                        format_selected,
                        |i| i,
                    ))
                    .map(move |index| {
                        update(&|p: &mut NewArchive| p.format = ArchiveFormat::ALL[index])
                    }),
                ])
                .align_y(Alignment::Center)
                .spacing(space_xxs)
                .into(),
            ])
            .spacing(space_xxs),
        );

        // Location
        dialog = dialog.control(
            widget::column::with_children([
                widget::text::heading(fl!("location")).into(),
                widget::row::with_children([
                    widget::text::body(display_path(&page.dest))
                        .width(Length::Fill)
                        .into(),
                    widget::button::standard(fl!("change"))
                        .on_press(Message::ChooseFiles(Chooser::CompressLocation, true))
                        .into(),
                ])
                .align_y(Alignment::Center)
                .spacing(space_xxs)
                .into(),
            ])
            .spacing(space_xxs),
        );

        // Compression
        if page.format.supports_level() {
            let level_selected = CompressionLevel::ALL.iter().position(|l| *l == page.level);
            dialog = dialog.control(
                widget::column::with_children([
                    widget::text::heading(fl!("compression")).into(),
                    Element::from(widget::dropdown(&self.level_labels, level_selected, |i| i)).map(
                        move |index| {
                            update(&|p: &mut NewArchive| p.level = CompressionLevel::ALL[index])
                        },
                    ),
                ])
                .spacing(space_xxs),
            );
        }

        // Password
        if page.format.supports_password() {
            let mut column = widget::column::with_capacity(3).spacing(space_xxs);
            column = column.push(widget::text::heading(fl!("password-optional")));
            column = column.push(
                widget::secure_input(
                    "",
                    page.password.as_str(),
                    Some(update(&|p: &mut NewArchive| {
                        p.password_hidden = !p.password_hidden
                    })),
                    page.password_hidden,
                )
                .on_input(move |password| {
                    update(&|p: &mut NewArchive| p.password.clone_from(&password))
                }),
            );
            if page.format.supports_encrypted_names() && !page.password.is_empty() {
                column = column.push(
                    widget::checkbox(page.encrypt_names)
                        .label(fl!("encrypt-names"))
                        .on_toggle(move |checked| {
                            update(&|p: &mut NewArchive| p.encrypt_names = checked)
                        }),
                );
            }
            dialog = dialog.control(column);
        }

        dialog.control(widget::space::vertical().height(Length::Fixed(f32::from(space_s))))
    }
}

/// A time as 7-Zip lists it ("2026-07-12 07:15:00.0000000") without the fractions
/// of a second.
fn whole_seconds(time: &str) -> String {
    time.split_once('.')
        .map_or(time, |(whole, _)| whole)
        .to_string()
}

/// Starts another window of this app at `path`, as COSMIC Files does: a new process,
/// so each window stands on its own.
fn open_in_new_window(path: &Path) -> Result<(), String> {
    // The command this app was started with: on NixOS that is the wrapper that sets
    // up its environment, which the binary itself (`current_exe`) would skip
    let started_as = std::env::args_os()
        .next()
        .map(PathBuf::from)
        .and_then(|arg0| {
            if arg0.components().count() > 1 {
                Some(arg0)
            } else {
                which::which(&arg0).ok()
            }
        })
        .filter(|path| path.is_file());
    let exe = match started_as {
        Some(exe) => exe,
        None => std::env::current_exe().map_err(|err| err.to_string())?,
    };
    std::process::Command::new(&exe)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map(|_child| ())
        .map_err(|err| format!("{}: {err}", exe.display()))
}

/// The one file selected in a folder tab, if exactly one regular file is.
fn single_selected_file(tab: &Tab) -> Option<PathBuf> {
    let mut selected = tab.selected();
    let item = selected.next()?;
    if selected.next().is_some() || item.is_dir {
        return None;
    }
    item.fs_path.clone().filter(|p| p.is_file())
}

/// A typed folder: `~` stands for the home folder.
fn expand_home(text: &str) -> PathBuf {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => dirs::home_dir().map_or_else(
            || PathBuf::from(text),
            |home| home.join(rest.trim_start_matches('/')),
        ),
        _ => PathBuf::from(text),
    }
}

fn operation_has_password(operation: &Operation) -> bool {
    match operation {
        Operation::Extract { password, .. }
        | Operation::Open { password, .. }
        | Operation::Add { password, .. }
        | Operation::Delete { password, .. }
        | Operation::Rename { password, .. }
        | Operation::Test { password, .. }
        | Operation::Checksum { password, .. }
        | Operation::Create { password, .. } => password.is_some(),
        Operation::Split { .. } | Operation::Combine { .. } => false,
    }
}

/// Implement [`Application`] to integrate with COSMIC.
impl Application for App {
    /// Default async executor to use with the app.
    type Executor = executor::Default;

    /// Argument received
    type Flags = Flags;

    /// Message type specific to our [`App`].
    type Message = Message;

    /// The unique application ID to supply to the window manager.
    const APP_ID: &'static str = "io.github.KemonoElite.ArchiveUtility";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    /// Creates the application, and optionally emits command on initialize.
    fn init(mut core: Core, flags: Self::Flags) -> (Self, Task<Self::Message>) {
        core.window.context_is_overlay = false;
        core.window.show_context = flags.config.show_details;

        let about = About::default()
            .name(fl!("app-name"))
            .icon(icon::from_name(Self::APP_ID))
            .version(env!("CARGO_PKG_VERSION"))
            .comments(fl!("comment"))
            .license("GPL-3.0-only")
            .license_url("https://spdx.org/licenses/GPL-3.0-only")
            .links([
                (fl!("repository"), env!("CARGO_PKG_REPOSITORY")),
                (
                    fl!("support"),
                    concat!(env!("CARGO_PKG_REPOSITORY"), "/issues"),
                ),
            ]);

        let seven_zip = sevenzip::find_binary(&flags.config.seven_zip_path);
        let nav_model = places_model(&flags.config.favorites);
        let mut app = Self {
            core,
            about,
            config_handler: flags.config_handler,
            config: flags.config,
            state_handler: flags.state_handler,
            state: flags.state,
            key_binds: key_binds(),
            modifiers: Modifiers::empty(),
            tab_model: segmented_button::ModelBuilder::default().build(),
            nav_model,
            context_page: ContextPage::Details,
            checksums: None,
            checksum_compare: String::new(),
            dialog_pages: VecDeque::new(),
            dialog_text_input: widget::Id::new("Dialog Text Input"),
            search_id: widget::Id::new("Archive Search"),
            search_active: false,
            toasts: widget::toaster::Toasts::new(Message::CloseToast),
            seven_zip,
            seven_zip_version: None,
            pending: BTreeMap::new(),
            next_operation: 0,
            exit_when_idle: false,
            watcher: None,
            app_themes: vec![fl!("match-desktop"), fl!("dark"), fl!("light")],
            layout_labels: ExtractLayout::ALL.iter().map(|l| l.label()).collect(),
            benchmark: BenchmarkState::default(),
            benchmark_labels: (
                benchmark::DICTIONARY_SIZES
                    .iter()
                    .map(|mb| format!("{mb} MB"))
                    .collect(),
                (1..=benchmark::hardware_threads())
                    .map(|n| n.to_string())
                    .collect(),
                benchmark::PASSES.iter().map(u32::to_string).collect(),
            ),
            overwrite_labels: OverwriteMode::ALL.iter().map(|o| o.label()).collect(),
            level_labels: CompressionLevel::ALL.iter().map(|l| l.label()).collect(),
        };

        let mut tasks = vec![app.detect_seven_zip(), app.update_title()];
        let start_browsing =
            flags.archives.is_empty() && flags.compress.is_empty() && flags.extract_here.is_empty();
        for path in flags.archives {
            if path.is_dir() {
                tasks.push(app.open_folder(std::fs::canonicalize(&path).unwrap_or(path)));
            } else {
                tasks.push(app.open_archive(path));
            }
        }
        if start_browsing {
            // Start where the last session left off, like 7-Zip
            let dir = app
                .state
                .last_folder
                .clone()
                .filter(|d| d.is_dir())
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("/"));
            tasks.push(app.open_folder(dir));
        }
        if !flags.extract_here.is_empty() {
            app.exit_when_idle = true;
            for archive in flags.extract_here {
                let archive = std::fs::canonicalize(&archive).unwrap_or(archive);
                let dest = archive
                    .parent()
                    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                let tarball = folder::is_tarball_name(&tab_name(&archive));
                let operation = Operation::Extract {
                    archive,
                    password: None,
                    tarball,
                    entries: Vec::new(),
                    strip_prefix: String::new(),
                    dest,
                    layout: app.config.extract_layout,
                    overwrite: app.config.overwrite,
                };
                tasks.push(app.operation(operation));
            }
        }
        if !flags.compress.is_empty() {
            let sources = flags
                .compress
                .into_iter()
                .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
                .collect();
            tasks.push(app.new_archive_dialog(sources, None));
        }

        (app, Task::batch(tasks))
    }

    /// Dark and light switched: libcosmic applies the system theme as it is, so add
    /// the icon theme and fonts again.
    fn system_theme_mode_update(
        &mut self,
        _keys: &[&'static str],
        _new_theme: &cosmic::cosmic_theme::ThemeMode,
    ) -> Task<Message> {
        self.apply_toolkit()
    }

    fn nav_context_menu(&self) -> Option<Vec<widget::menu::Tree<cosmic::Action<Message>>>> {
        let menus = self
            .nav_model
            .iter()
            .map(|id| {
                let item = |label: String, action: NavMenuAction, enabled: bool| {
                    if enabled {
                        widget::menu::Item::Button(label, None, action)
                    } else {
                        widget::menu::Item::ButtonDisabled(label, None, action)
                    }
                };
                vec![
                    item(
                        fl!("open-in-new-tab"),
                        NavMenuAction::OpenInNewTab(id),
                        true,
                    ),
                    widget::menu::Item::Divider,
                    item(
                        fl!("move-up"),
                        NavMenuAction::MoveUp(id),
                        self.nav_neighbor(id, true).is_some(),
                    ),
                    item(
                        fl!("move-down"),
                        NavMenuAction::MoveDown(id),
                        self.nav_neighbor(id, false).is_some(),
                    ),
                    widget::menu::Item::Divider,
                    item(fl!("remove-from-sidebar"), NavMenuAction::Remove(id), true),
                    item(
                        fl!("restore-default-places"),
                        NavMenuAction::RestoreDefaults,
                        self.config.favorites != Favorite::defaults(),
                    ),
                ]
            })
            .collect();
        Some(widget::menu::nav_context(&HashMap::new(), menus))
    }

    fn nav_model(&self) -> Option<&segmented_button::SingleSelectModel> {
        Some(&self.nav_model)
    }

    fn on_nav_select(&mut self, id: Entity) -> Task<Self::Message> {
        let Some(dir) = self.nav_model.data::<PathBuf>(id).cloned() else {
            return Task::none();
        };
        if self.core.is_condensed() {
            self.core.nav_bar_set_toggled(false);
        }
        let entity = self.tab_model.active();
        if self.tab_model.data::<Tab>(entity).is_none() {
            return self.open_folder(dir);
        }
        self.tab_message(Some(entity), tab::Message::GoToFolder(dir))
    }

    fn on_app_exit(&mut self) -> Option<Message> {
        for (_, controller) in self.pending.values() {
            controller.cancel();
        }
        self.remove_temp_files();
        None
    }

    fn on_context_drawer(&mut self) -> Task<Self::Message> {
        if self.context_page == ContextPage::Details {
            config_set!(self, show_details, self.core.window.show_context);
        }
        Task::none()
    }

    fn on_escape(&mut self) -> Task<Self::Message> {
        if !self.dialog_pages.is_empty() {
            return self.update(Message::DialogCancel);
        }
        if self.core.window.show_context && self.context_page != ContextPage::Details {
            self.core.window.show_context = false;
            return Task::none();
        }
        if self.search_active {
            return self.update(Message::SearchClear);
        }
        self.tab_message(None, tab::Message::Click(None))
    }

    fn update(&mut self, message: Self::Message) -> Task<Self::Message> {
        match message {
            Message::Action(entity_opt, action) => return self.handle_action(entity_opt, action),
            Message::AppTheme(app_theme) => {
                config_set!(self, app_theme, app_theme);
                return cosmic::command::set_theme(self.config.app_theme.theme());
            }
            Message::ChooseFiles(chooser, folders) => {
                let title = match (chooser, folders) {
                    (Chooser::ExtractTo(_), _) => fl!("choose-destination"),
                    (Chooser::CompressLocation, _) => fl!("choose-location"),
                    (_, true) => fl!("choose-folders-to-compress"),
                    (_, false) => fl!("choose-files-to-compress"),
                };
                let multiple = !matches!(
                    chooser,
                    Chooser::CompressLocation | Chooser::ExtractTo(_) | Chooser::DialogFolder
                );
                // Start where the new archive will be saved, or the extraction would go
                let start = match self.dialog_pages.front() {
                    Some(DialogPage::NewArchive(page)) => Some(page.dest.clone()),
                    Some(DialogPage::Extract { dest, .. })
                    | Some(DialogPage::Split { dest, .. })
                    | Some(DialogPage::Combine { dest, .. }) => Some(PathBuf::from(dest)),
                    _ => self.tab(None).map(|(_, t)| t.containing_dir()),
                };
                return file_chooser(chooser, folders, multiple, title, start);
            }
            Message::Chosen(chooser, paths) => match chooser {
                Chooser::OpenArchives => {
                    return Task::batch(
                        paths
                            .into_iter()
                            .map(|p| self.open_archive(p))
                            .collect::<Vec<_>>(),
                    );
                }
                Chooser::AddTo(entity) => {
                    if let Some(tab) = self.tab_model.data::<Tab>(entity)
                        && !paths.is_empty()
                    {
                        let operation = Operation::Add {
                            archive: tab.path.clone(),
                            password: tab.password.clone(),
                            sources: paths,
                            target_dir: tab.cwd.clone(),
                        };
                        return self.operation(operation);
                    }
                }
                Chooser::ExtractTo(entity) => {
                    if let Some(chosen) = paths.into_iter().next() {
                        // Browsing from the Extract dialog fills in its destination
                        if let Some(DialogPage::Extract { dest, .. }) =
                            self.dialog_pages.front_mut()
                        {
                            *dest = display_path(&chosen);
                        } else {
                            return self.extract(entity, chosen);
                        }
                    }
                }
                Chooser::DialogFolder => {
                    if let Some(chosen) = paths.into_iter().next()
                        && let Some(
                            DialogPage::Split { dest, .. } | DialogPage::Combine { dest, .. },
                        ) = self.dialog_pages.front_mut()
                    {
                        *dest = display_path(&chosen);
                    }
                }
                Chooser::CompressSources => {
                    if let Some(DialogPage::NewArchive(page)) = self.dialog_pages.front_mut() {
                        for path in paths {
                            if !page.sources.contains(&path) {
                                page.sources.push(path);
                            }
                        }
                        if page.name.is_empty()
                            && let [single] = &page.sources[..]
                        {
                            page.name = single
                                .file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_default();
                        }
                    }
                }
                Chooser::CompressLocation => {
                    if let Some(DialogPage::NewArchive(page)) = self.dialog_pages.front_mut()
                        && let Some(dest) = paths.into_iter().next()
                    {
                        page.dest = dest;
                    }
                }
            },
            Message::ChooserFailed(err) => {
                log::warn!("file chooser failed: {err}");
                return self.error_dialog(err);
            }
            Message::CloseToast(id) => self.toasts.remove(id),
            Message::Config(config) => {
                if config != self.config {
                    log::info!("update config");
                    let seven_zip_changed = config.seven_zip_path != self.config.seven_zip_path;
                    let favorites_changed = config.favorites != self.config.favorites;
                    self.config = config;
                    if favorites_changed {
                        self.rebuild_places();
                    }
                    self.apply_tab_options();
                    let mut tasks = vec![cosmic::command::set_theme(self.config.app_theme.theme())];
                    if seven_zip_changed {
                        tasks.push(self.detect_seven_zip());
                    }
                    return Task::batch(tasks);
                }
            }
            Message::DialogCancel => {
                self.dialog_pages.pop_front();
                if self.exit_when_idle && self.pending.is_empty() && self.dialog_pages.is_empty() {
                    return self.exit();
                }
            }
            Message::DialogComplete => {
                let Some(page) = self.dialog_pages.pop_front() else {
                    return Task::none();
                };
                match page {
                    DialogPage::NewArchive(page) => {
                        if page.problem().is_none() {
                            let password = Some(page.password.clone())
                                .filter(|p| !p.is_empty() && page.format.supports_password());
                            let operation = Operation::Create {
                                output: page.output(),
                                sources: page.sources,
                                format: page.format,
                                level: page.level,
                                password,
                                encrypt_names: page.encrypt_names,
                            };
                            return self.operation(operation);
                        }
                    }
                    DialogPage::Rename { entity, from, name } => {
                        if let Some(tab) = self.tab_model.data::<Tab>(entity)
                            && let Some(listing) = &tab.listing
                        {
                            let to = join(parent(&from), name.trim());
                            let pairs = tab.tree.rename_pairs(&listing.entries, &from, &to);
                            if !pairs.is_empty() {
                                let operation = Operation::Rename {
                                    archive: tab.path.clone(),
                                    password: tab.password.clone(),
                                    pairs,
                                };
                                return self.operation(operation);
                            }
                        }
                    }
                    DialogPage::DeleteFiles { paths } => {
                        let count = paths.len();
                        return cosmic::task::future(async move {
                            let result = tokio::task::spawn_blocking(move || {
                                crate::trash::delete_permanently(&paths)
                            })
                            .await
                            .unwrap_or_else(|err| Err(err.to_string()));
                            Message::DeletedPermanently(count, result)
                        });
                    }
                    DialogPage::Delete { entity, .. } => {
                        if let Some(tab) = self.tab_model.data::<Tab>(entity) {
                            let entries = tab.selected_command_paths();
                            if !entries.is_empty() {
                                let operation = Operation::Delete {
                                    archive: tab.path.clone(),
                                    password: tab.password.clone(),
                                    entries,
                                };
                                return self.operation(operation);
                            }
                        }
                    }
                    DialogPage::Password {
                        operation,
                        password,
                        ..
                    } => {
                        if !password.is_empty() {
                            // Remember the password for every tab showing this archive
                            let archive = operation.archive().to_path_buf();
                            let entities: Vec<Entity> = self.tab_model.iter().collect();
                            for entity in entities {
                                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity)
                                    && tab.path == archive
                                {
                                    tab.password = Some(password.clone());
                                }
                            }
                            return self.operation(operation.with_password(password));
                        }
                    }
                    DialogPage::Extract {
                        entity,
                        dest,
                        layout,
                        overwrite,
                        ..
                    } => {
                        if let Some(dest) = self.resolve_destination(entity, &dest) {
                            return self.extract_with(entity, dest, layout, overwrite);
                        }
                    }
                    DialogPage::Split {
                        source, dest, size, ..
                    } => {
                        if let Some(volume_size) = crate::split::parse_size(&size) {
                            return self.operation(Operation::Split {
                                source,
                                dest_dir: expand_home(dest.trim()),
                                volume_size,
                            });
                        }
                    }
                    DialogPage::DeleteTemp { paths, .. } => {
                        let count = paths.len() as u64;
                        let mut failed = 0u64;
                        for path in &paths {
                            let removed = if path.is_dir() {
                                std::fs::remove_dir_all(path)
                            } else {
                                std::fs::remove_file(path)
                            };
                            if removed.is_err() {
                                failed += 1;
                            }
                        }
                        return self.toast(widget::Toast::new(if failed == 0 {
                            fl!("temp-files-deleted", items = count)
                        } else {
                            fl!("temp-files-failed", items = failed)
                        }));
                    }
                    DialogPage::RenameFile { path, name } => {
                        let to = path.with_file_name(name.trim());
                        if to.symlink_metadata().is_ok() {
                            return self.error_dialog(fl!("item-already-exists"));
                        }
                        if let Err(err) = std::fs::rename(&path, &to) {
                            return self.error_dialog(format!("{}: {err}", display_path(&path)));
                        }
                        // Show the new name, selected
                        let dir = to.parent().map(Path::to_path_buf).unwrap_or_default();
                        let (refresh, _) = self.refresh_folder(&dir, Some(to));
                        return refresh;
                    }
                    DialogPage::Combine { first, dest, .. } => {
                        return self.operation(Operation::Combine {
                            first,
                            dest_dir: expand_home(dest.trim()),
                        });
                    }
                    DialogPage::Error { .. } => {}
                }
                if self.exit_when_idle && self.pending.is_empty() && self.dialog_pages.is_empty() {
                    return self.exit();
                }
            }
            Message::DialogUpdate(page) => {
                if let Some(front) = self.dialog_pages.front_mut() {
                    *front = page;
                }
            }
            Message::Dropped(mut paths) => {
                // A drag out of this window that came back: those are private copies
                paths.retain(|p| !crate::drag::is_own_temporary(p));
                if paths.is_empty() || !self.dialog_pages.is_empty() {
                    return Task::none();
                }
                // Into an open archive that can be changed, otherwise open them as archives
                if let Some((entity, tab)) = self.tab(None)
                    && tab.is_writable()
                {
                    return self.update(Message::Chosen(Chooser::AddTo(entity), paths));
                }
                return Task::batch(
                    paths
                        .into_iter()
                        .map(|p| self.open_archive(p))
                        .collect::<Vec<_>>(),
                );
            }
            Message::Key(modifiers, key, physical) => {
                if !self.dialog_pages.is_empty() {
                    return Task::none();
                }
                for (key_bind, action) in &self.key_binds {
                    if key_bind.matches(modifiers, &key, Some(&physical)) {
                        return self.handle_action(None, *action);
                    }
                }
            }
            Message::NavMenu(action) => {
                let mut favorites = self.config.favorites.clone();
                match action {
                    NavMenuAction::OpenInNewTab(id) => {
                        if let Some(dir) = self.nav_model.data::<PathBuf>(id).cloned() {
                            return self.open_folder(dir);
                        }
                    }
                    NavMenuAction::MoveUp(id) | NavMenuAction::MoveDown(id) => {
                        let up = matches!(action, NavMenuAction::MoveUp(_));
                        if let Some((a, b)) = self.nav_neighbor(id, up)
                            && a.max(b) < favorites.len()
                        {
                            favorites.swap(a, b);
                            self.set_favorites(favorites);
                        }
                    }
                    NavMenuAction::Remove(id) => {
                        if let Some(&FavoriteIndex(i)) = self.nav_model.data::<FavoriteIndex>(id)
                            && i < favorites.len()
                        {
                            favorites.remove(i);
                            self.set_favorites(favorites);
                        }
                    }
                    NavMenuAction::RestoreDefaults => self.set_favorites(Favorite::defaults()),
                }
            }
            Message::ChecksumCompare(text) => self.checksum_compare = text,
            Message::BenchmarkOptions(options) => self.benchmark.options = options,
            Message::BenchmarkStart => {
                let Some(bin) = self.seven_zip.clone() else {
                    return Task::none();
                };
                if let Some(handle) = self.benchmark.handle.take() {
                    handle.abort();
                }
                let (task, handle) =
                    Task::run(benchmark::run(bin, self.benchmark.options), |event| {
                        cosmic::Action::App(Message::BenchmarkEvent(event))
                    })
                    .abortable();
                self.benchmark.handle = Some(handle);
                self.benchmark.report = Some(benchmark::Report::default());
                self.benchmark.started = Some(std::time::Instant::now());
                self.benchmark.elapsed = std::time::Duration::ZERO;
                self.benchmark.error = None;
                return task;
            }
            Message::BenchmarkStop => {
                if let Some(handle) = self.benchmark.handle.take() {
                    handle.abort();
                }
                self.benchmark.started = None;
            }
            Message::BenchmarkEvent(event) => match event {
                benchmark::Event::Update(report) => {
                    if self.benchmark.handle.is_some() {
                        self.benchmark.report = Some(*report);
                    }
                }
                benchmark::Event::Finished(result) => {
                    self.benchmark.handle = None;
                    if let Some(started) = self.benchmark.started.take() {
                        self.benchmark.elapsed = started.elapsed();
                    }
                    self.benchmark.error = result.err();
                }
            },
            Message::BenchmarkTick => {
                if let Some(started) = self.benchmark.started {
                    self.benchmark.elapsed = started.elapsed();
                }
            }
            Message::CopyText(text) => {
                return Task::batch([
                    cosmic::iced::clipboard::write(text),
                    self.toast(widget::Toast::new(fl!("copied"))),
                ]);
            }
            Message::LaunchUrl(url) => {
                if let Err(err) = open::that_detached(&url) {
                    log::warn!("failed to open {url:?}: {err}");
                }
            }
            Message::Listed(entity, path, result) => {
                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity)
                    && tab.is_archive()
                    && tab.path == path
                {
                    // Inner archives are private copies, not worth remembering
                    let ok = result.is_ok() && !tab.is_nested();
                    tab.set_listing(result);
                    if ok {
                        self.remember_recent(&path);
                    }
                    let Some(tab) = self.tab_model.data::<Tab>(entity) else {
                        return Task::none();
                    };
                    let focus_password = matches!(tab.status, tab::Status::Locked { .. });
                    let password_id = tab.password_id.clone();
                    let mut tasks = vec![self.update_title()];
                    if focus_password {
                        tasks.push(widget::text_input::focus(password_id));
                    }
                    return Task::batch(tasks);
                }
            }
            Message::ModifiersChanged(modifiers) => self.modifiers = modifiers,
            Message::ToolkitChanged => return self.apply_toolkit(),
            Message::RefreshIcons => {
                crate::mime_icon::clear_cache();
                let entities: Vec<Entity> = self.tab_model.iter().collect();
                for entity in entities {
                    if let Some(tab) = self.tab_model.data_mut::<Tab>(entity) {
                        tab.refresh_icons();
                    }
                }
            }
            Message::WheelScrolled(y) => {
                if self.modifiers.control() && y != 0.0 {
                    let action = if y > 0.0 {
                        Action::ZoomIn
                    } else {
                        Action::ZoomOut
                    };
                    return self.update(Message::Action(None, action));
                }
            }
            Message::PasswordChecked(entity, archive, password, result) => {
                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity)
                    && tab.path == archive
                {
                    match result {
                        Ok(()) => tab.password_checked(password, true),
                        Err(sevenzip::Error::WrongPassword | sevenzip::Error::PasswordRequired) => {
                            tab.password_checked(password, false);
                        }
                        Err(err) => {
                            tab.password_checked(password, false);
                            return self.error_dialog(err.to_string());
                        }
                    }
                }
            }
            Message::FilesChanged(paths) => return self.files_changed(&paths),
            Message::Trashed(paths, since, result) => match result {
                // The folder watcher refreshes the list
                Ok(()) => {
                    let text = match &paths[..] {
                        [path] => fl!("trashed-one", name = tab_name(path)),
                        _ => fl!("trashed-many", items = paths.len()),
                    };
                    let toast = widget::Toast::new(text).action(fl!("undo"), move |_| {
                        Message::UndoTrash(paths.clone(), since)
                    });
                    return self.toast(toast);
                }
                Err(err) => {
                    return self.push_dialog(DialogPage::Error {
                        title: fl!("trash-failed"),
                        body: fl!("trash-failed-body", error = err),
                    });
                }
            },
            Message::UndoTrash(paths, since) => {
                return cosmic::task::future(async move {
                    let result =
                        tokio::task::spawn_blocking(move || crate::trash::restore(&paths, since))
                            .await
                            .unwrap_or_else(|err| Err(err.to_string()));
                    Message::Restored(result)
                });
            }
            Message::Restored(result) => {
                if let Err(err) = result {
                    return self.error_dialog(err);
                }
            }
            Message::DeletedPermanently(count, result) => match result {
                Ok(_) => {
                    return self.toast(widget::Toast::new(fl!("deleted-many", items = count)));
                }
                Err(err) => return self.error_dialog(err),
            },
            Message::Watcher(mut wrapper) => {
                if let Some(watcher) = wrapper.watcher_opt.take() {
                    self.watcher = Some(Watcher::new(watcher));
                    self.update_watcher();
                }
            }
            Message::Scanned(entity, dir, result) => {
                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity)
                    && !tab.is_archive()
                    && tab.dir == dir
                {
                    let ok = result.is_ok();
                    let scroll = tab.set_folder_entries(result);
                    let scrollable_id = tab.scrollable_id.clone();
                    if ok && self.state.last_folder.as_ref() != Some(&dir) {
                        match &self.state_handler {
                            Some(handler) => {
                                if let Err(err) = self.state.set_last_folder(handler, Some(dir)) {
                                    log::warn!("failed to save last folder: {err}");
                                }
                            }
                            None => self.state.last_folder = Some(dir),
                        }
                    }
                    let mut tasks = vec![self.update_title()];
                    if let Some(tab::Command::ScrollTo(y)) = scroll {
                        tasks.push(scrollable::scroll_to(
                            scrollable_id,
                            AbsoluteOffset {
                                x: None,
                                y: Some(y),
                            },
                        ));
                    }
                    return Task::batch(tasks);
                }
            }
            Message::None | Message::OperationTick => {}
            Message::OpenPath(path) => open_path(&path),
            Message::OperationCancelAll => {
                for (_, controller) in self.pending.values() {
                    controller.cancel();
                }
            }
            Message::OperationComplete(id, result) => return self.operation_complete(id, result),
            Message::SearchClear => {
                self.search_active = false;
                let entity = self.tab_model.active();
                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity) {
                    tab.set_search(String::new());
                }
                return self.update_title();
            }
            Message::SearchInput(input) => {
                let entity = self.tab_model.active();
                if let Some(tab) = self.tab_model.data_mut::<Tab>(entity) {
                    tab.set_search(input);
                }
                return Task::batch([self.scroll_top(entity), self.update_title()]);
            }
            Message::SetCompressionLevel(level) => config_set!(self, compression_level, level),
            Message::SetDefaultFormat(format) => config_set!(self, default_format, format),
            Message::SetExtractLayout(layout) => config_set!(self, extract_layout, layout),
            Message::SetOpenFolderAfterExtract(open) => {
                config_set!(self, open_folder_after_extract, open);
            }
            Message::SetOverwrite(mode) => config_set!(self, overwrite, mode),
            Message::SetSevenZipPath(path) => {
                config_set!(self, seven_zip_path, path);
                return self.detect_seven_zip();
            }
            Message::SetSingleClick(single_click) => {
                config_set!(self, single_click, single_click);
                self.apply_tab_options();
            }
            Message::SevenZipDetected(bin, version) => {
                let found_now = self.seven_zip.is_none() && bin.is_some();
                self.seven_zip = bin;
                self.seven_zip_version = version;
                self.apply_tab_options();
                if found_now {
                    // Tabs that failed for lack of 7-Zip can load now
                    let entities: Vec<Entity> = self.tab_model.iter().collect();
                    return Task::batch(
                        entities
                            .into_iter()
                            .map(|e| self.load_tab(e))
                            .collect::<Vec<_>>(),
                    );
                }
            }
            Message::Surface(action) => {
                return cosmic::task::message(cosmic::Action::Surface(action));
            }
            Message::SystemThemeModeChange => return self.apply_toolkit(),
            Message::TabActivate(entity) => {
                self.tab_model.activate(entity);
                self.sync_nav();
                let mut tasks = vec![self.update_title()];
                if let Some(tab) = self.tab_model.data::<Tab>(entity) {
                    self.search_active = !tab.search.is_empty();
                    if matches!(tab.status, tab::Status::Locked { .. }) {
                        tasks.push(widget::text_input::focus(tab.password_id.clone()));
                    }
                }
                return Task::batch(tasks);
            }
            Message::TabClose(entity_opt) => {
                let entity = entity_opt.unwrap_or_else(|| self.tab_model.active());
                if self.tab_model.data::<Tab>(entity).is_some() {
                    let position = self.tab_model.position(entity).unwrap_or(0);
                    self.tab_model.remove(entity);
                    self.update_watcher();
                    let next = position.saturating_sub(1);
                    if let Some(next) = self.tab_model.entity_at(next) {
                        self.tab_model.activate(next);
                    }
                    self.search_active = false;
                    return self.update_title();
                }
            }
            Message::TabMessage(entity_opt, message) => {
                return self.tab_message(entity_opt, message);
            }
            Message::ToggleContextPage(page) => {
                if self.context_page == page {
                    self.core.window.show_context = !self.core.window.show_context;
                } else {
                    self.context_page = page;
                    self.core.window.show_context = true;
                }
                if page == ContextPage::Details {
                    config_set!(self, show_details, self.core.window.show_context);
                }
            }
        }
        Task::none()
    }

    fn context_drawer(&self) -> Option<context_drawer::ContextDrawer<'_, Message>> {
        if !self.core.window.show_context {
            return None;
        }
        // Details describe the open archive, the welcome page has none
        if self.context_page == ContextPage::Details && self.tab(None).is_none() {
            return None;
        }

        Some(match self.context_page {
            ContextPage::About => context_drawer::about(
                &self.about,
                |url| Message::LaunchUrl(url.to_string()),
                Message::ToggleContextPage(ContextPage::About),
            ),
            ContextPage::Benchmark => context_drawer::context_drawer(
                self.benchmark_view(),
                Message::ToggleContextPage(ContextPage::Benchmark),
            )
            .title(fl!("benchmark")),
            ContextPage::Checksums => context_drawer::context_drawer(
                self.checksums_view(),
                Message::ToggleContextPage(ContextPage::Checksums),
            )
            .title(fl!("checksums")),
            ContextPage::Details => context_drawer::context_drawer(
                self.details(),
                Message::ToggleContextPage(ContextPage::Details),
            )
            .title(fl!("details")),
            ContextPage::Settings => context_drawer::context_drawer(
                self.settings(),
                Message::ToggleContextPage(ContextPage::Settings),
            )
            .title(fl!("settings")),
        })
    }

    fn dialog(&self) -> Option<Element<'_, Message>> {
        let page = self.dialog_pages.front()?;
        let cosmic_theme::Spacing { space_xxs, .. } = theme::spacing();

        let dialog = match page {
            DialogPage::NewArchive(new_archive) => self.new_archive_dialog_view(new_archive),
            DialogPage::RenameFile { path, name } => {
                let trimmed = name.trim();
                let old = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let target = path.with_file_name(trimmed);
                let problem = if trimmed.is_empty() || trimmed == old {
                    Some(String::new())
                } else if trimmed == "." || trimmed == ".." {
                    Some(fl!("name-invalid", filename = trimmed))
                } else if trimmed.contains('/') {
                    Some(fl!("name-no-slashes"))
                } else if target.symlink_metadata().is_ok() {
                    Some(fl!("item-already-exists"))
                } else {
                    None
                };
                let complete = problem.is_none().then_some(Message::DialogComplete);
                let mut dialog = widget::dialog()
                    .title(fl!("rename-item", name = old))
                    .primary_action(
                        widget::button::suggested(fl!("rename-button"))
                            .on_press_maybe(complete.clone()),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
                    .control(
                        widget::column::with_children([
                            widget::text::body(fl!("new-name")).into(),
                            widget::text_input("", name.as_str())
                                .id(self.dialog_text_input.clone())
                                .on_input(move |name| {
                                    Message::DialogUpdate(DialogPage::RenameFile {
                                        path: path.clone(),
                                        name,
                                    })
                                })
                                .on_submit_maybe(complete.map(|m| move |_| m.clone()))
                                .into(),
                        ])
                        .spacing(space_xxs),
                    );
                if let Some(problem) = problem.filter(|p| !p.is_empty()) {
                    dialog = dialog.control(widget::text::caption(problem));
                }
                dialog
            }
            DialogPage::Rename { entity, from, name } => {
                let trimmed = name.trim();
                let exists = self.tab_model.data::<Tab>(*entity).is_some_and(|tab| {
                    let to = join(parent(from), trimmed);
                    to != *from
                        && (tab.tree.is_dir(&to)
                            || tab
                                .listing
                                .as_ref()
                                .is_some_and(|l| l.entries.iter().any(|e| e.path == to)))
                });
                let problem = if trimmed.is_empty() || trimmed == file_name(from) {
                    Some(String::new())
                } else if trimmed == "." || trimmed == ".." {
                    Some(fl!("name-invalid", filename = trimmed))
                } else if trimmed.contains('/') {
                    Some(fl!("name-no-slashes"))
                } else if exists {
                    Some(fl!("item-already-exists"))
                } else {
                    None
                };
                let complete = problem.is_none().then_some(Message::DialogComplete);
                let mut dialog = widget::dialog()
                    .title(fl!("rename-item", name = file_name(from)))
                    .primary_action(
                        widget::button::suggested(fl!("rename-button"))
                            .on_press_maybe(complete.clone()),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
                    .control(
                        widget::column::with_children([
                            widget::text::body(fl!("new-name")).into(),
                            widget::text_input("", name.as_str())
                                .id(self.dialog_text_input.clone())
                                .on_input(move |name| {
                                    Message::DialogUpdate(DialogPage::Rename {
                                        entity: *entity,
                                        from: from.clone(),
                                        name,
                                    })
                                })
                                .on_submit_maybe(complete.map(|m| move |_| m.clone()))
                                .into(),
                        ])
                        .spacing(space_xxs),
                    );
                if let Some(problem) = problem.filter(|p| !p.is_empty()) {
                    dialog = dialog.tertiary_action(widget::text::body(problem));
                }
                dialog
            }
            DialogPage::DeleteFiles { paths } => {
                let body = match &paths[..] {
                    [path] => fl!("delete-file-body", name = tab_name(path)),
                    _ => fl!("delete-files-body", items = paths.len()),
                };
                widget::dialog()
                    .title(fl!("delete-files-title", items = paths.len()))
                    .icon(icon::from_name("dialog-warning").size(64))
                    .body(body)
                    .primary_action(
                        widget::button::destructive(fl!("delete-button"))
                            .on_press(Message::DialogComplete),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
            }
            DialogPage::Delete { entity, paths } => {
                let name = self
                    .tab_model
                    .data::<Tab>(*entity)
                    .map(|t| t.title.clone())
                    .unwrap_or_default();
                widget::dialog()
                    .title(fl!("delete-items", items = paths.len()))
                    .icon(icon::from_name("dialog-warning").size(64))
                    .body(fl!("delete-items-body", items = paths.len(), name = name))
                    .primary_action(
                        widget::button::destructive(fl!("delete-button"))
                            .on_press(Message::DialogComplete),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
            }
            DialogPage::Password {
                operation,
                password,
                hidden,
                wrong,
            } => {
                let name = operation
                    .archive()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let complete = (!password.is_empty()).then_some(Message::DialogComplete);
                let mut controls = widget::column::with_capacity(2).spacing(space_xxs);
                controls = controls.push(
                    widget::secure_input(
                        fl!("password"),
                        password.as_str(),
                        Some(Message::DialogUpdate(DialogPage::Password {
                            operation: operation.clone(),
                            password: password.clone(),
                            hidden: !*hidden,
                            wrong: *wrong,
                        })),
                        *hidden,
                    )
                    .id(self.dialog_text_input.clone())
                    .on_input(move |password| {
                        Message::DialogUpdate(DialogPage::Password {
                            operation: operation.clone(),
                            password,
                            hidden: *hidden,
                            wrong: *wrong,
                        })
                    })
                    .on_submit_maybe(complete.clone().map(|m| move |_| m.clone())),
                );
                if *wrong {
                    controls = controls.push(widget::text::body(fl!("wrong-password")));
                }
                widget::dialog()
                    .title(fl!("password-required"))
                    .icon(icon::from_name("dialog-password").size(64))
                    .body(fl!("password-required-body", name = name))
                    .control(controls)
                    .primary_action(
                        widget::button::suggested(fl!("unlock")).on_press_maybe(complete),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
            }
            DialogPage::Split {
                source,
                total,
                dest,
                size,
            } => {
                let update = move |f: &dyn Fn(&mut DialogPage)| {
                    let mut page = page.clone();
                    f(&mut page);
                    Message::DialogUpdate(page)
                };
                let name = source
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                // What the size makes, or why it cannot be used
                let parsed = crate::split::parse_size(size);
                let (note, valid) = match parsed {
                    None => (fl!("split-size-invalid"), false),
                    Some(volume) if volume >= *total => {
                        (fl!("split-too-small", name = name.clone()), false)
                    }
                    Some(volume) => (
                        fl!(
                            "split-volumes",
                            count = total.div_ceil(volume),
                            size = crate::split::format_volume(volume)
                        ),
                        true,
                    ),
                };
                let complete =
                    (valid && !dest.trim().is_empty()).then_some(Message::DialogComplete);
                let preset = crate::split::PRESETS
                    .iter()
                    .position(|p| crate::split::parse_size(p) == parsed);

                widget::dialog()
                    .title(fl!("split-title", name = name))
                    .icon(icon::from_name(Self::APP_ID).size(64))
                    .primary_action(
                        widget::button::suggested(fl!("split")).on_press_maybe(complete.clone()),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
                    .control(
                        widget::column::with_children([
                            widget::text::heading(fl!("split-to")).into(),
                            widget::row::with_children([
                                widget::text_input("", dest.as_str())
                                    .on_input(move |input| {
                                        update(&|p: &mut DialogPage| {
                                            if let DialogPage::Split { dest, .. } = p {
                                                dest.clone_from(&input);
                                            }
                                        })
                                    })
                                    .into(),
                                widget::button::standard(fl!("browse"))
                                    .on_press(Message::ChooseFiles(Chooser::DialogFolder, true))
                                    .into(),
                            ])
                            .align_y(Alignment::Center)
                            .spacing(space_xxs)
                            .into(),
                        ])
                        .spacing(space_xxs),
                    )
                    .control(
                        widget::column::with_children([
                            widget::text::heading(fl!("split-volume-size")).into(),
                            widget::row::with_children([
                                widget::text_input("10M", size.as_str())
                                    .id(self.dialog_text_input.clone())
                                    .on_input(move |input| {
                                        update(&|p: &mut DialogPage| {
                                            if let DialogPage::Split { size, .. } = p {
                                                size.clone_from(&input);
                                            }
                                        })
                                    })
                                    .on_submit_maybe(complete.map(|m| move |_| m.clone()))
                                    .width(Length::Fill)
                                    .into(),
                                Element::from(widget::dropdown(
                                    &crate::split::PRESETS,
                                    preset,
                                    |i| i,
                                ))
                                .map(move |index| {
                                    update(&|p: &mut DialogPage| {
                                        if let DialogPage::Split { size, .. } = p {
                                            *size = crate::split::PRESETS[index].to_string();
                                        }
                                    })
                                }),
                            ])
                            .align_y(Alignment::Center)
                            .spacing(space_xxs)
                            .into(),
                            widget::text::caption(note).into(),
                        ])
                        .spacing(space_xxs),
                    )
            }
            DialogPage::DeleteTemp { paths, size } => widget::dialog()
                .title(fl!("delete-temp-files"))
                .icon(icon::from_name("user-trash-full").size(64))
                .body(fl!(
                    "delete-temp-files-body",
                    items = paths.len(),
                    size = format_size(*size)
                ))
                .primary_action(
                    widget::button::destructive(fl!("delete-button"))
                        .on_press(Message::DialogComplete),
                )
                .secondary_action(
                    widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                ),
            DialogPage::Combine {
                first,
                parts,
                total,
                dest,
            } => {
                let update = move |f: &dyn Fn(&mut DialogPage)| {
                    let mut page = page.clone();
                    f(&mut page);
                    Message::DialogUpdate(page)
                };
                let name = crate::split::combined_name(first).unwrap_or_default();
                let count = *parts as u64;
                let complete = (!dest.trim().is_empty()).then_some(Message::DialogComplete);
                widget::dialog()
                    .title(fl!("combine-title", name = name))
                    .icon(icon::from_name(Self::APP_ID).size(64))
                    .body(fl!(
                        "combine-parts",
                        count = count,
                        size = format_size(*total)
                    ))
                    .primary_action(
                        widget::button::suggested(fl!("combine")).on_press_maybe(complete.clone()),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
                    .control(
                        widget::column::with_children([
                            widget::text::heading(fl!("combine-to")).into(),
                            widget::row::with_children([
                                widget::text_input("", dest.as_str())
                                    .id(self.dialog_text_input.clone())
                                    .on_input(move |input| {
                                        update(&|p: &mut DialogPage| {
                                            if let DialogPage::Combine { dest, .. } = p {
                                                dest.clone_from(&input);
                                            }
                                        })
                                    })
                                    .on_submit_maybe(complete.map(|m| move |_| m.clone()))
                                    .into(),
                                widget::button::standard(fl!("browse"))
                                    .on_press(Message::ChooseFiles(Chooser::DialogFolder, true))
                                    .into(),
                            ])
                            .align_y(Alignment::Center)
                            .spacing(space_xxs)
                            .into(),
                        ])
                        .spacing(space_xxs),
                    )
            }
            DialogPage::Extract {
                entity,
                title,
                dest,
                layout,
                overwrite,
                whole,
            } => {
                // Borrows the page, so the closure is Copy and can be used for every field
                let update = move |f: &dyn Fn(&mut DialogPage)| {
                    let mut page = page.clone();
                    f(&mut page);
                    Message::DialogUpdate(page)
                };
                let resolved = self.resolve_destination(*entity, dest);
                let complete = resolved.as_ref().map(|_| Message::DialogComplete);
                let layout_selected = ExtractLayout::ALL.iter().position(|l| l == layout);
                let overwrite_selected = OverwriteMode::ALL.iter().position(|o| o == overwrite);

                let mut dialog = widget::dialog()
                    .title(title.clone())
                    .icon(icon::from_name(Self::APP_ID).size(64))
                    .primary_action(
                        widget::button::suggested(fl!("extract")).on_press_maybe(complete.clone()),
                    )
                    .secondary_action(
                        widget::button::standard(fl!("cancel")).on_press(Message::DialogCancel),
                    )
                    .control(
                        widget::column::with_children([
                            widget::text::heading(fl!("extract-to-label")).into(),
                            widget::row::with_children([
                                widget::text_input("", dest.as_str())
                                    .id(self.dialog_text_input.clone())
                                    .on_input(move |input| {
                                        update(&|p: &mut DialogPage| {
                                            if let DialogPage::Extract { dest, .. } = p {
                                                dest.clone_from(&input);
                                            }
                                        })
                                    })
                                    .on_submit_maybe(complete.map(|m| move |_| m.clone()))
                                    .into(),
                                widget::button::standard(fl!("browse"))
                                    .on_press(Message::ChooseFiles(
                                        Chooser::ExtractTo(*entity),
                                        true,
                                    ))
                                    .into(),
                            ])
                            .align_y(Alignment::Center)
                            .spacing(space_xxs)
                            .into(),
                        ])
                        .spacing(space_xxs),
                    );
                if *whole {
                    dialog = dialog.control(
                        widget::column::with_children([
                            widget::text::heading(fl!("extract-layout")).into(),
                            Element::from(widget::dropdown(
                                &self.layout_labels,
                                layout_selected,
                                |i| i,
                            ))
                            .map(move |index| {
                                update(&|p: &mut DialogPage| {
                                    if let DialogPage::Extract { layout, .. } = p {
                                        *layout = ExtractLayout::ALL[index];
                                    }
                                })
                            }),
                        ])
                        .spacing(space_xxs),
                    );
                }
                dialog.control(
                    widget::column::with_children([
                        widget::text::heading(fl!("existing-items")).into(),
                        Element::from(widget::dropdown(
                            &self.overwrite_labels,
                            overwrite_selected,
                            |i| i,
                        ))
                        .map(move |index| {
                            update(&|p: &mut DialogPage| {
                                if let DialogPage::Extract { overwrite, .. } = p {
                                    *overwrite = OverwriteMode::ALL[index];
                                }
                            })
                        }),
                    ])
                    .spacing(space_xxs),
                )
            }
            DialogPage::Error { title, body } => widget::dialog()
                .title(title.clone())
                .icon(icon::from_name("dialog-error").size(64))
                .body(body.clone())
                .primary_action(
                    widget::button::standard(fl!("close")).on_press(Message::DialogCancel),
                ),
        };

        Some(dialog.into())
    }

    fn footer(&self) -> Option<Element<'_, Message>> {
        if self.pending.is_empty() {
            return None;
        }
        let cosmic_theme::Spacing {
            space_xxs,
            space_xs,
            ..
        } = theme::spacing();

        let count = self.pending.len();
        let progress: f32 = self
            .pending
            .values()
            .map(|(_, controller)| controller.progress())
            .sum::<f32>()
            / count as f32;
        let title = match self.pending.values().next() {
            Some((operation, controller)) if count == 1 => {
                let current = controller.current();
                if current.is_empty() {
                    operation.pending_text()
                } else {
                    format!("{} {current}", operation.pending_text())
                }
            }
            _ => fl!(
                "operations-running",
                running = count,
                percent = ((progress * 100.0) as i32)
            ),
        };

        let container = widget::layer_container(widget::column::with_children([
            widget::row::with_children([
                widget::determinate_linear(progress)
                    .width(Length::Fill)
                    .girth(Length::Fixed(4.0))
                    .into(),
                widget::tooltip(
                    widget::button::icon(icon::from_name("window-close-symbolic"))
                        .on_press(Message::OperationCancelAll)
                        .padding(8),
                    widget::text::body(fl!("cancel")),
                    widget::tooltip::Position::Top,
                )
                .into(),
            ])
            .align_y(Alignment::Center)
            .into(),
            widget::text::body(title).into(),
        ]))
        .padding([8, space_xs])
        .layer(cosmic_theme::Layer::Primary);

        Some(widget::container(container).padding([0, space_xxs]).into())
    }

    fn header_start(&self) -> Vec<Element<'_, Self::Message>> {
        vec![menu::menu_bar(
            &self.core,
            self.tab_model.active_data::<Tab>(),
            &self.config,
            &self.key_binds,
            &self.state.recent_archives,
        )]
    }

    fn header_end(&self) -> Vec<Element<'_, Self::Message>> {
        let mut elements = Vec::with_capacity(3);
        let Some(tab) = self.tab_model.active_data::<Tab>() else {
            return elements;
        };
        if !tab.is_ready() {
            return elements;
        }

        if tab.is_archive() {
            if tab.is_writable() {
                elements.push(
                    widget::tooltip(
                        widget::button::icon(icon::from_name("list-add-symbolic"))
                            .on_press(Message::Action(None, Action::AddFiles))
                            .padding(8),
                        widget::text::body(fl!("add-files")),
                        widget::tooltip::Position::Bottom,
                    )
                    .into(),
                );
            }
            elements.push(
                widget::button::suggested(fl!("extract"))
                    .leading_icon(icon::from_name("folder-download-symbolic").size(16))
                    .on_press(Message::Action(None, Action::ExtractTo))
                    .into(),
            );
        } else {
            // In a folder: compress the selection, or extract the selected archives
            let selected = tab.selected_count() > 0;
            let archives = tab.selected().any(|i| i.is_archive);
            elements.push(
                widget::tooltip(
                    widget::button::icon(icon::from_name("list-add-symbolic"))
                        .on_press_maybe(selected.then_some(Message::Action(None, Action::AddFiles)))
                        .padding(8),
                    widget::text::body(fl!("add-to-archive")),
                    widget::tooltip::Position::Bottom,
                )
                .into(),
            );
            elements.push(
                widget::button::suggested(fl!("extract"))
                    .leading_icon(icon::from_name("folder-download-symbolic").size(16))
                    .on_press_maybe(archives.then_some(Message::Action(None, Action::ExtractTo)))
                    .into(),
            );
        }

        // Last, next to the window buttons, as in COSMIC Files
        if self.search_active {
            elements.push(
                widget::text_input::search_input(fl!("search"), tab.search.as_str())
                    .width(Length::Fixed(240.0))
                    .id(self.search_id.clone())
                    .on_clear(Message::SearchClear)
                    .on_input(Message::SearchInput)
                    .into(),
            );
        } else {
            elements.push(
                widget::tooltip(
                    widget::button::icon(icon::from_name("system-search-symbolic"))
                        .on_press(Message::Action(None, Action::SearchActivate))
                        .padding(8),
                    widget::text::body(fl!("search")),
                    widget::tooltip::Position::Bottom,
                )
                .into(),
            );
        }

        elements
    }

    /// Creates a view after each update.
    fn view(&self) -> Element<'_, Self::Message> {
        let cosmic_theme::Spacing {
            space_xxs, space_s, ..
        } = theme::spacing();

        let mut column = widget::column::with_capacity(3);

        if self.tab_model.len() > 1 {
            column = column.push(
                widget::container(
                    widget::tab_bar::horizontal(&self.tab_model)
                        .button_height(32)
                        .button_spacing(space_xxs)
                        .on_activate(Message::TabActivate)
                        .on_close(|entity| Message::TabClose(Some(entity))),
                )
                .width(Length::Fill)
                .padding([0, space_s]),
            );
        }

        let entity = self.tab_model.active();
        match self.tab_model.data::<Tab>(entity) {
            Some(tab) => {
                column = column.push(
                    tab.view(&self.key_binds)
                        .map(move |message| Message::TabMessage(Some(entity), message)),
                );
            }
            None => column = column.push(self.welcome_view()),
        }

        // The toaster is added on top of an empty element to ensure that it does not override context menus
        column = column.push(widget::toaster(&self.toasts, widget::space::horizontal()));

        widget::DndDestination::for_data::<DroppedFiles>(column, |dropped, _action| {
            Message::Dropped(dropped.map(|d| d.0).unwrap_or_default())
        })
        .into()
    }

    fn system_theme_update(
        &mut self,
        _keys: &[&'static str],
        _new_theme: &cosmic::cosmic_theme::Theme,
    ) -> Task<Self::Message> {
        self.update(Message::SystemThemeModeChange)
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        let mut subscriptions = vec![
            event::listen_with(|event, status, _window_id| match event {
                Event::Keyboard(KeyEvent::KeyPressed {
                    key,
                    physical_key,
                    modifiers,
                    ..
                }) => match status {
                    event::Status::Ignored => Some(Message::Key(modifiers, key, physical_key)),
                    event::Status::Captured => None,
                },
                Event::Keyboard(KeyEvent::ModifiersChanged(modifiers)) => {
                    Some(Message::ModifiersChanged(modifiers))
                }
                _ => None,
            }),
            watcher::subscription(),
            // Icon theme and fonts set by COSMIC releases that keep them here
            crate::toolkit::LegacyToolkit::subscription().map(|_| Message::ToolkitChanged),
            Config::subscription().map(|update| {
                if !update.errors.is_empty() {
                    log::info!(
                        "errors loading config {:?}: {:?}",
                        update.keys,
                        update.errors
                    );
                }
                Message::Config(update.config)
            }),
        ];

        // The benchmark's elapsed time
        if self.benchmark.handle.is_some() {
            subscriptions.push(
                cosmic::iced::time::every(std::time::Duration::from_millis(500))
                    .map(|_| Message::BenchmarkTick),
            );
        }

        // Ctrl + wheel zooms, as in COSMIC Files
        subscriptions.push(event::listen_with(
            |event, _status, _window_id| match event {
                Event::Mouse(cosmic::iced::mouse::Event::WheelScrolled { delta }) => {
                    let y = match delta {
                        cosmic::iced::mouse::ScrollDelta::Lines { y, .. }
                        | cosmic::iced::mouse::ScrollDelta::Pixels { y, .. } => y,
                    };
                    Some(Message::WheelScrolled(y))
                }
                _ => None,
            },
        ));

        // Follow the pointer anywhere in the window while a column is dragged
        if self
            .tab(None)
            .is_some_and(|(_, tab)| tab.column_drag.is_some())
        {
            subscriptions.push(event::listen_with(
                |event, _status, _window_id| match event {
                    Event::Mouse(cosmic::iced::mouse::Event::CursorMoved { position }) => Some(
                        Message::TabMessage(None, tab::Message::ColumnDragMove(position.x)),
                    ),
                    Event::Mouse(cosmic::iced::mouse::Event::ButtonReleased(
                        cosmic::iced::mouse::Button::Left,
                    )) => Some(Message::TabMessage(None, tab::Message::ColumnDragEnd)),
                    _ => None,
                },
            ));
        }

        // Redraw the progress footer while 7-Zip is working
        if !self.pending.is_empty() {
            subscriptions.push(
                cosmic::iced::time::every(Duration::from_millis(250))
                    .map(|_| Message::OperationTick),
            );
        }

        Subscription::batch(subscriptions)
    }
}
