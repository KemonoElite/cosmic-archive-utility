# Archive Utility

An archive manager for the COSMIC™ desktop. It browses, extracts and creates archives
with the official 7-Zip command line program (`7zz`), and its interface is built with
[libcosmic](https://github.com/pop-os/libcosmic) (iced) the same way
[COSMIC Files](https://github.com/pop-os/cosmic-files) is: header menu bar, tabs,
context drawers, dialogs, toasts and a progress footer.

![Browsing from Home into an archive](res/screenshots/browse.png)

| Details | Create Archive |
| --- | --- |
| ![Details of a file inside an archive](res/screenshots/details.png) | ![Create Archive dialog](res/screenshots/new-archive.png) |
| **Grid view** | **Right-click menu** |
| ![Downloads in grid view](res/screenshots/grid.png) | ![Right-click menu with the Checksum submenu](res/screenshots/context-menu.png) |
| **Checksums** | **Split File** |
| ![SHA-256 of a download, compared with a published checksum](res/screenshots/checksums.png) | ![Split File dialog](res/screenshots/split.png) |
| **Benchmark** | |
| ![Tools → Benchmark results](res/screenshots/benchmark.png) | |

## Features

- **Browse to your files like 7-Zip File Manager**: the app opens in the folder you used
  last (your home folder the first time). Double-click an archive to open it in the same
  tab; going Up from its top level returns to the folder it is in, with the archive
  selected. The path bar runs from Home through the archive (`Home › Downloads › demo.7z ›
  Photos`), a Places sidebar jumps to your usual folders, and Ctrl+L lets you type a
  location, even one inside an archive such as `~/Downloads/demo.7z/Photos`.
- **Archives inside archives**: double-click an archive stored in an archive (or use "Open
  as Archive") and it opens in the same tab, with its own password page if it is locked.
  Split sets (`name.part1.rar`, `name.r00`, `name.7z.001`, `name.z01`) are recognised, so
  clicking any volume opens the whole set. The path bar shows the full chain
  (`Downloads › outer.rar › Season 1 › inner.part1.rar`) and Up goes back out. 7-Zip can
  only read an archive from a file, so only the inner archive's volumes are copied to a
  private temporary folder, never the whole outer archive, and the copy is deleted when you
  leave it (or quit). The copy lives in `~/.cache/cosmic-archive-utility`, not `/tmp`, because
  inner archives can be many gigabytes. Inner archives are read-only; extracting from them
  works as usual.
- **Encrypted files** in an archive whose file list is readable (common with RAR): an unlock
  bar above the list asks for the password and checks it before using it. Archives whose
  file list is encrypted show a full unlock page instead.
- **Split archives stay together**: extracting one volume of a set (`.rar` / `.r00…`,
  `.part1.rar…`, `.7z.001…`) from inside an archive extracts every volume.
- **Delete files** in a folder: select one or many (Ctrl/Shift+click, Ctrl+A) and press
  Delete or use **Move to Trash** in the right-click menu. They go to the same Trash as in
  COSMIC Files, and the notification has an **Undo** button. **Delete Permanently…**
  (Shift+Delete) skips the Trash after asking you to confirm.
- **Checksums** like 7-Zip's CRC menu: right-click files or folders (on disk or inside an
  archive) and pick **Checksum**, then CRC-32, CRC-64, XXH64, MD5, SHA-1, SHA-256, SHA-384,
  SHA-512, SHA3-256, BLAKE2sp or **\* (All)**. Results open in the side panel with a copy
  button for each value, and totals ("for data" and "for data and names") when several
  files are included. Paste a published checksum into **Compare** to check a download.
  Entries of an archive, nested ones included, are extracted to a temporary folder that is
  deleted afterwards. MD5, XXH64, SHA-384, SHA-512 and SHA3-256 need a recent 7-Zip (the
  `_7zz` in nixpkgs has them).
- **Follows your icon theme and fonts** from COSMIC Settings, including changes made
  while it runs. COSMIC up to at least epoch 1.11 keeps them in `com.system76.CosmicTk`,
  while newer libcosmic reads them from the theme; the app reads both, and a value set in
  the theme wins.
- **Split File… and Combine Files…** like 7-Zip: right-click a file to cut it into
  `name.001`, `name.002`, … of a size such as 10M, 700M or 4092M (7-Zip's units, powers
  of 1024), and right-click a `.001` to join the pieces again. Both show progress and can be
  cancelled without leaving partial files behind.
- **Tools** menu like 7-Zip's: **Benchmark…** runs `7zz b` with the dictionary size,
  thread count and passes you pick, and shows compressing and decompressing speed, CPU
  usage and rating (current and resulting), the total rating, memory use and the CPU, live
  as each test finishes. **Delete Temporary Files…** removes what opened inner archives
  left in the cache that no open tab uses.
- **Zoom and views** like COSMIC Files: **View → Zoom In / Default Size / Zoom Out**
  (Ctrl+=, Ctrl+0, Ctrl+-, or Ctrl+scroll) from 50% to 500%, and **Grid View / List View**
  (Ctrl+2, Ctrl+1). The list and the grid keep their own zoom, and both are saved.
- **Arrange the columns**: drag the line between two headings to resize the column on
  its left, or drag a heading to move its column (Size before Name, for example).
  Clicking a heading still sorts by it. The layout is shared by all tabs and saved;
  **View → Reset Columns** restores the default.
- **Edit the sidebar**: right-click a folder and pick **Add to Sidebar** (or right-click an
  empty spot for **Add This Folder to Sidebar**). Right-click a sidebar entry to
  **Remove from Sidebar**, move it up or down, open it in a new tab, or
  **Restore Default Places**. The list is saved in the app's settings.
- **Live updates**: folders refresh by themselves when files are added, removed, renamed or
  changed by other programs, keeping your selection and scroll position. If the folder you
  are in is deleted, the tab moves to the nearest folder that still exists. An open archive
  is read again when another program changes it.
- **Work on files in a folder**: select files and folders and press **Add** to put them in a
  new archive; select archives to **Extract**, **Extract Here** or **Test** them. Other files
  open with their default application, or with "Open as Archive".
- **Opens everything 7-Zip reads**: 7z, zip, rar, tar, iso, cab, wim, deb, rpm, jar, apk,
  split volumes (`.001`, `.zip.001`) and more. `.tar.gz`, `.tar.xz` and `.tar.bz2` show
  their real contents, not a single `.tar` file (`.tar.zst` too, when your 7-Zip build can
  read Zstandard).
- **Browse like a folder**: breadcrumbs, sortable Name / Size / Packed / Modified columns,
  folders first, natural sorting (`file2` before `file10`), multi-select with Ctrl and Shift,
  and a recursive search across the whole archive.
- **Extract** the whole archive or the selection. Like 7-Zip, **Extract** opens a dialog with
  the destination already set to the folder you are browsing (for an archive, the folder it
  is in; for an archive inside an archive, the outer archive's folder). Edit the path, type a
  relative one or `~/…`, or press **Browse…**; the folder layout and conflict handling can
  be changed for that one extraction. **Extract Here** skips the dialog. "Create a folder when needed" avoids both clutter and needless nesting; existing
  items can be kept (renamed), replaced or skipped.
- **Open a file** straight from the archive with its default application (double-click).
- **Edit** 7z, zip, tar and wim archives: add files or folders (into the folder you are
  viewing), rename and delete items.
- **Create** zip, 7z, tar, tar.gz, tar.xz and tar.bz2 archives with six compression levels,
  optional AES-256 passwords and, for 7z, encrypted file names.
- **Passwords**: locked archives show an unlock page; operations that need a password ask for
  it and retry. The password is remembered for the tab.
- **Open in New Window** (Shift+Enter) for folders and archives, like COSMIC Files: each
  window is its own process. **Rename…** (F2) works on files and folders on disk too, with
  only the name before the extension selected so typing keeps `.pdf`.
- **Drag items out** into COSMIC Files, the desktop or any app that takes files: press on
  a selected item and drag. Items inside an archive (nested ones too) are extracted in the
  background as soon as the drag starts, into a private folder the drop target copies
  from; files in a folder are handed over as they are. A click on an item of a larger
  selection keeps the selection until the button is released, so several items can be
  dragged at once.
- **Drag and drop** files onto the window to add them to the open archive, or drop archives on
  the welcome page to open them.
- **Test integrity**, details drawer (type, method, solid, ratio, CRC, comments...), recent
  archives, cancellable operations with live progress and the current file name.
- **First-class COSMIC citizen**: cosmic-config settings that sync live, follows the system
  theme, XDG portal file choosers, Fluent translations, desktop entry with archive MIME types,
  AppStream metainfo.

## Install with Flatpak

Every tagged release has a Flatpak bundle for x86_64 and aarch64 on its
[Releases page](https://github.com/KemonoElite/cosmic-archive-utility/releases). Download
the one for your machine and install it:

```sh
flatpak install --user ArchiveUtility-x86_64.flatpak
flatpak run io.github.KemonoElite.ArchiveUtility
```

Flatpak fetches the Freedesktop runtime from Flathub the first time. The bundle has its
own 7-Zip (`7zz`, with RAR support), so nothing else needs to be installed. Bundles from
the latest commit are also attached to each run of the
[Flatpak workflow](https://github.com/KemonoElite/cosmic-archive-utility/actions/workflows/flatpak.yml).

The sandbox can read and write all your files (`--filesystem=host`), as an archive
manager has to, and reads the COSMIC theme and toolkit settings from `~/.config/cosmic`.
Moved-to-Trash files go to the same Trash as COSMIC Files.

### Build the Flatpak yourself

Needs `flatpak-builder`, `just`, and `python3` with `aiohttp` and `tomlkit` (all in
`nix develop`):

```sh
just flatpak         # build and install for this user
just flatpak-bundle  # or write ArchiveUtility.flatpak
just flatpak-run     # run the installed Flatpak with debug logs
```

The manifest is `flatpak/io.github.KemonoElite.ArchiveUtility.json`. It builds 7-Zip from
the official sources ([ip7z/7zip](https://github.com/ip7z/7zip)), then the app, on the
Freedesktop 26.08 runtime with `com.system76.Cosmic.BaseApp`, like the COSMIC apps on
Flathub. `just flatpak-sources` regenerates `flatpak/cargo-sources.json`, the list of
crates flatpak-builder downloads, from `Cargo.lock`.

## Install on NixOS

The flake provides a package, an overlay and a NixOS module.

```nix
{
  inputs.cosmic-archive-utility = {
    url = "github:KemonoElite/cosmic-archive-utility";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { nixpkgs, cosmic-archive-utility, ... }: {
    nixosConfigurations.BeastNixGaming = nixpkgs.lib.nixosSystem {
      modules = [
        cosmic-archive-utility.nixosModules.default
        { programs.cosmic-archive-utility.enable = true; }
      ];
    };
  };
}
```

| Option | Default | Description |
| --- | --- | --- |
| `programs.cosmic-archive-utility.enable` | `false` | Install Archive Utility. |
| `programs.cosmic-archive-utility.package` | this flake's package | Package to install. |
| `programs.cosmic-archive-utility.rarSupport` | `false` | Use the 7-Zip build that extracts RAR (unfree, needs `nixpkgs.config.allowUnfree`). |
| `programs.cosmic-archive-utility.setAsDefault` | `true` | Make it the default application for the archive types in its desktop entry. |

The package bakes in the path of nixpkgs' `_7zz`, so `7zz` does not need to be in `$PATH`.

Other commands: `nix run github:KemonoElite/cosmic-archive-utility`, `nix develop` for a
shell with Rust, `just` and 7-Zip.

## Build from source

Requires Rust, [`just`](https://github.com/casey/just), and 7-Zip at runtime (`7zz`, or `7z`
from p7zip as a fallback).

```sh
just              # cargo build --release
sudo just install # binary, desktop entry, metainfo and icon under /usr
just run          # run with debug logs
just test         # unit tests, plus backend tests against a real 7-Zip
just check        # clippy, pedantic
```

`just prefix=$HOME/.local install` installs for one user.

## Usage

```
cosmic-archive-utility                        browse, starting in the last folder
cosmic-archive-utility [ARCHIVE|FOLDER...]    open archives or folders in tabs
cosmic-archive-utility --compress FILE...     open the Create Archive dialog with FILE...
cosmic-archive-utility --extract-here ARCHIVE...  extract next to each archive, then quit
```

Paths may also be `file://` URIs.

### Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+O / Ctrl+N | Open archive / New archive |
| Ctrl+E / Ctrl+Shift+E | Extract to… / Extract here |
| Ctrl+Shift+A | Add files to the archive, or the selection to a new archive |
| F2 / Delete | Rename (in an archive or a folder) / Delete (in a folder: move to Trash) |
| Shift+Delete | Delete permanently, after confirming |
| Enter, Backspace, Alt+Up | Open item, go up (out of an archive at its top level) |
| Ctrl+Enter | Open folder or archive in a new tab |
| Shift+Enter | Open folder or archive in a new window |
| Ctrl+L | Type a location |
| Ctrl+H | Show hidden files |
| Ctrl+T | New tab |
| Ctrl+F | Search the archive |
| Ctrl+A | Select all |
| Ctrl+I | Show details |
| Ctrl+= or Ctrl++ / Ctrl+- / Ctrl+0 | Zoom in / Zoom out / Default size (also Ctrl+scroll) |
| Ctrl+1 / Ctrl+2 | List view / Grid view |
| Arrow keys | Move the selection (Left and Right in the grid), with Shift to extend it |
| F5 / Ctrl+R | Reload |
| Ctrl+, | Settings |
| Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+W | Next tab / Previous tab / Close tab |
| Ctrl+Q | Quit |

### Using it from COSMIC Files

Archive Utility registers for archive MIME types, so it appears under **Open With** in
COSMIC Files (and becomes the default with the NixOS module). To add right-click entries,
add context actions to COSMIC Files' config file
`~/.config/cosmic/com.system76.CosmicFiles/v1/context_actions`:

```ron
[
    (
        name: "Compress with Archive Utility…",
        selection: Any,
        steps: ["cosmic-archive-utility --compress %F"],
    ),
    (
        name: "Extract Here with Archive Utility",
        selection: Files,
        steps: ["cosmic-archive-utility --extract-here %F"],
    ),
]
```

With the Flatpak, use `flatpak run io.github.KemonoElite.ArchiveUtility --compress %F`
(and `--extract-here %F`) as the steps.

## Configuration

Settings are stored with cosmic-config in
`~/.config/cosmic/io.github.KemonoElite.ArchiveUtility/v1/` and can be changed in the
Settings drawer: theme, single click, folders first, extraction layout, what to do with
existing items, showing extracted files, default format and compression, and the 7-Zip
program. The sidebar places are kept in the `favorites` file there, the list's column order and widths in `columns`, and the view and zoom in `view` and `icon_sizes`. The 7-Zip binary is looked up in this order: the Settings value,
`$ARCHIVE_UTILITY_7ZZ`, the path baked in at build time (`ARCHIVE_UTILITY_7ZZ` when
compiling), then `7zz` and `7z` in `$PATH`.

Recent archives and the last folder are kept as state in `~/.local/state/cosmic/io.github.KemonoElite.ArchiveUtility/`.

## How the code is organised

The layout follows COSMIC Files, so its conventions carry over.

| File | Role | COSMIC Files counterpart |
| --- | --- | --- |
| `src/main.rs`, `src/lib.rs` | Logging, localization, command line, `cosmic::app::run` | same |
| `src/app.rs` | `Application`: `Action`, `Message`, `DialogPage`, `ContextPage`, menus, drawers, dialogs, footer, subscriptions | `src/app.rs` |
| `src/tab.rs` | One tab, a folder on disk or an open archive: tree, location, selection, sorting, list view, `tab::Message` / `tab::Command` | `src/tab.rs` |
| `src/folder.rs` | Listing folders, archive detection, resolving typed paths into archives | `src/scan/` |
| `src/menu.rs` | Responsive menu bar and right-click menu | `src/menu.rs` |
| `src/key_bind.rs` | Keyboard shortcuts | `src/key_bind.rs` |
| `src/config.rs` | `Config` and `State` (`CosmicConfigEntry`) | `src/config.rs` |
| `src/localize.rs`, `i18n/` | Fluent translations and the `fl!` macro | same |
| `src/mime_icon.rs` | Icons from shared-mime-info | `src/mime_icon.rs` |
| `src/trash.rs` | Move to Trash, undo, delete permanently (`trash` crate, freedesktop Trash) | `src/trash/` (gvfs) |
| `src/checksum.rs` | Hash methods of 7-Zip's CRC menu and parsing of `7zz h` output | none (7-Zip FM's CRC menu) |
| `src/benchmark.rs` | Runs `7zz b` and parses its results as they come | none (7-Zip FM's Tools → Benchmark) |
| `src/split.rs` | Split File and Combine Files (plain byte pieces, not archives) | none (7-Zip FM's Split File / Combine Files) |
| `src/toolkit.rs` | Icon theme and fonts from `com.system76.CosmicTk`, for COSMIC releases that keep them there | none (built into the libcosmic COSMIC Files uses) |
| `src/watcher.rs` | Debounced `notify` watcher for the folders tabs show | `src/app.rs` (watcher subscription) |
| `src/dnd.rs` | Dropped `text/uri-list` | `src/clipboard.rs` |
| `src/operation.rs` | Extract, open, create, add, delete, rename, test | `src/operation/` |
| `src/sevenzip.rs` | Runs `7zz`: listing parser, progress parser, pipes, cancellation, errors | (new) |
| `src/archive.rs` | Entries, folder tree, formats, naming helpers | (new) |
| `build.rs`, `res/` | Desktop entry and metainfo through `xdgen`, icon | same |

### How 7-Zip is driven

- Every call runs with stdin closed and an explicit `-p` for reads, so 7-Zip can never hang
  on a prompt. "Wrong password" and the break that follows a blocked prompt become
  `PasswordRequired` / `WrongPassword`, which the UI turns into a password dialog.
- Progress comes from `-bsp1` (or `-bsp2` on the producer of a pipe); the percentage and the
  current file feed the footer.
- Compressed tarballs are read and written through a pipe between two `7zz` processes
  (`x -so … | l/x -si -ttar`, `a -ttar -so … | a -tgzip -si`).
- Extraction goes to a hidden staging folder inside the destination, then results are moved
  into place, so folder layout and conflicts are handled here rather than by 7-Zip prompts.
- Adding into a sub folder mirrors that folder in a staging directory with symbolic links,
  which 7-Zip follows.
- Long path lists go through a UTF-8 list file (`@file`).
- Cancelling kills the processes; a partly written new archive is removed. Edits are safe to
  cancel because 7-Zip writes a temporary archive and swaps it in at the end.

## Limitations

- RAR archives need a 7-Zip built with RAR support (`rarSupport = true` in the NixOS module;
  the Flatpak's 7-Zip has it).
- Formats other than 7z, zip, tar and wim are read-only (a 7-Zip limitation). Compressed
  tarballs and split volumes are read-only too.
- Dropping items dragged out of a large archive waits until they are extracted; most of
  the time that is already done by the time the pointer gets there.

## License

GPL-3.0-only. See [LICENSE](LICENSE).
