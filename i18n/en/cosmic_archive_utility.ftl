app-name = Archive Utility
comment = Open, create and extract archives on the COSMIC desktop
keywords = Archive;Zip;7z;Tar;Rar;Extract;Compress;Unzip;

# Welcome
welcome-title = Archive Utility
welcome-body = Open an archive to browse and extract it, or create a new one.
open-archive = Open Archive…
new-archive = New Archive…
untitled-archive = Archive
recent-archives = Recent archives
clear-recents = Clear
seven-zip-missing = 7-Zip was not found
seven-zip-missing-body = Archive Utility uses the 7-Zip command line program (7zz). Install 7-Zip, or set its location in Settings.

# Tab states
loading-archive = Reading archive…
archive-locked = This archive is password protected
archive-locked-body = Enter the password to see what is inside.
password = Password
unlock = Unlock
wrong-password = Wrong password, try again.
archive-error = The archive could not be opened
try-again = Try again
empty-folder = Empty folder
no-results = No results found
read-only = Read-only
read-only-tooltip = 7-Zip can not modify archives of this type

# List view
name = Name
size = Size
packed = Packed
modified = Modified
items = {$items} {$items ->
    [one] item
    *[other] items
  }
archive-root = {$name}

# Header
extract = Extract
search = Search

# Menu
file = File
edit = Edit
view = View
menu-open = Open…
menu-new = New Archive…
open-recent = Open Recent
close-tab = Close Tab
quit = Quit
extract-all = Extract All…
extract-here = Extract Here
extract-selected = Extract Selected…
extract-to = Extract To…
add-files = Add Files…
add-folder = Add Folder…
open-item = Open
open-folder = Open Folder
rename = Rename…
delete = Delete…
test-archive = Test Integrity
select-all = Select All
go-up = Up One Level
show-details = Show Details
folders-first = Folders First
menu-settings = Settings…
menu-about = About Archive Utility…
sort = Sort
sort-a-z = A-Z
sort-z-a = Z-A
sort-newest-first = Newest First
sort-oldest-first = Oldest First
sort-smallest-to-largest = Smallest to Largest
sort-largest-to-smallest = Largest to Smallest
reload = Reload

# Dialogs
cancel = Cancel
create = Create
rename-button = Rename
delete-button = Delete
save = Save
close = Close
create-archive = Create Archive
file-name = File name
location = Location
change = Change…
contents = Contents
no-files-selected = No files selected
add-more = Add Files…
add-folders = Add Folders…
compression = Compression
encrypt-names = Encrypt file names
password-optional = Password (optional)
password-not-supported = This format does not support passwords
name-invalid = Name cannot be "{$filename}".
name-no-slashes = Name cannot contain slashes.
file-already-exists = A file with that name already exists.
item-already-exists = An item with that name already exists in this folder.
rename-item = Rename “{$name}”
new-name = New name
delete-items = Delete {$items} {$items ->
    [one] item
    *[other] items
  } from the archive?
delete-items-body = {$items ->
    [one] This permanently removes it from “{$name}”.
    *[other] This permanently removes them from “{$name}”.
  } This can not be undone.
password-required = Password required
password-required-body = “{$name}” is encrypted. Enter its password to continue.
operation-failed = Operation failed
details-error = Error details

# Progress footer
operations-running = {$running} {$running ->
    [one] operation
    *[other] operations
  } running ({$percent}%)…
pause = Pause
resume = Resume
cancelled = Cancelled

# Operations
pending-extract = Extracting “{$name}”…
pending-open = Opening “{$name}”…
pending-create = Creating “{$name}”…
pending-add = Adding {$items} {$items ->
    [one] item
    *[other] items
  } to “{$name}”…
pending-delete = Deleting {$items} {$items ->
    [one] item
    *[other] items
  } from “{$name}”…
pending-rename = Renaming in “{$name}”…
pending-test = Testing “{$name}”…
completed-extract = Extracted “{$name}”
completed-create = Created “{$name}”
completed-add = Added {$items} {$items ->
    [one] item
    *[other] items
  } to “{$name}”
completed-delete = Deleted {$items} {$items ->
    [one] item
    *[other] items
  } from “{$name}”
completed-rename = Renamed in “{$name}”
completed-test = “{$name}” is OK, no errors found
show-in-folder = Show
extracted = Extracted
extracted-file-missing = The file was not found after extraction.

# File chooser
choose-archive = Open Archive
choose-files-to-add = Add Files to Archive
choose-folders-to-add = Add Folders to Archive
choose-files-to-compress = Choose Files to Compress
choose-folders-to-compress = Choose Folders to Compress
choose-destination = Extract To
choose-location = Save Archive In
archives = Archives
all-files = All files

# Details
details = Details
archive = Archive
type = Type
path = Path
archive-size = Size on disk
contents-size = Uncompressed size
ratio = Compression ratio
method = Method
solid = Solid
volumes = Volumes
encrypted = Encrypted
crc = CRC
item-comment = Comment
files = Files
folders = Folders
selection = Selection
yes = Yes
no = No
unknown = Unknown

# Settings
settings = Settings
appearance = Appearance
theme = Theme
match-desktop = Match desktop
dark = Dark
light = Light
browsing = Browsing
single-click = Single click to open
extraction = Extraction
extract-layout = When extracting an archive
layout-smart = Create a folder when needed
layout-folder = Always create a folder
layout-direct = Extract contents directly
existing-items = If an item already exists
overwrite-rename = Keep both
overwrite-replace = Replace
overwrite-skip = Skip
open-folder-after = Show extracted files when done
new-archives = New archives
default-format = Default format
default-level = Default compression
level-store = Store (no compression)
level-fastest = Fastest
level-fast = Fast
level-normal = Normal
level-maximum = Maximum
level-ultra = Ultra
backend = 7-Zip
backend-binary = Program
backend-binary-placeholder = Detect automatically (7zz)
backend-version = Version
backend-not-found = Not found

# About
repository = Repository
support = Support

# Browsing folders
home = Home
filesystem = Filesystem
desktop = Desktop
documents = Documents
downloads = Downloads
music = Music
pictures = Pictures
videos = Videos
loading-folder = Reading folder…
folder-error = The folder could not be opened
edit-location = Edit location
go-to-location = Go to Location…
location-not-found = “{$path}” was not found
new-tab = New Tab
show-hidden = Show Hidden Files
add-to-archive = Add to Archive…
open-as-archive = Open as Archive
open-in-new-tab = Open in New Tab
read-only-nested = Archives inside archives open read-only
files-locked = The files in this archive are password protected.
select = Select

# Extract dialog
extract-title = Extract “{$name}”
extract-items-title = Extract {$items} {$items ->
    [one] item
    *[other] items
  } from “{$name}”
extract-archives-title = Extract {$items} archives
extract-to-label = Extract to
browse = Browse…

# Deleting files on disk
move-to-trash = Move to Trash
delete-permanently = Delete Permanently…
undo = Undo
trashed-one = Moved “{$name}” to the Trash
trashed-many = Moved {$items} items to the Trash
trash-failed = Could not move to the Trash
trash-failed-body = {$error}

    Use Delete Permanently (Shift+Delete) to delete without the Trash.
delete-files-title = Delete {$items} {$items ->
    [one] item
    *[other] items
  } permanently?
delete-file-body = “{$name}” will be deleted right away, without going to the Trash. This can not be undone.
delete-files-body = {$items} items will be deleted right away, without going to the Trash. This can not be undone.
deleted-many = Deleted {$items} {$items ->
    [one] item
    *[other] items
  }

# Sidebar
add-to-sidebar = Add to Sidebar
add-current-to-sidebar = Add This Folder to Sidebar
remove-from-sidebar = Remove from Sidebar
restore-default-places = Restore Default Places
move-up = Move Up
move-down = Move Down

# Checksums
checksum = Checksum
checksums = Checksums
checksum-all = * (All)
pending-checksum = Calculating { $method } for { $name }…
checksum-unsupported = This version of 7-Zip cannot calculate { $method }. A newer 7-Zip can.
checksum-nothing = 7-Zip did not return any checksums.
no-checksums = No checksums yet. Select files and use Checksum in the right-click menu.
checksum-compare = Compare
checksum-compare-placeholder = Paste a checksum to compare
checksum-match = The checksum matches.
checksum-matches = Matches
checksum-no-match = None of these checksums match.
checksum-more-files = { $items ->
    [one] 1 more file is not listed. The totals include it.
   *[other] { $items } more files are not listed. The totals include them.
}
checksum-totals = Totals for { $name }
checksum-files = Files
checksum-folders = Folders
checksum-data = { $method } for data
checksum-data-and-names = { $method } for data and names
copy = Copy
copied = Copied to the clipboard

# Columns
reset-columns = Reset Columns

# Zoom and views, as in COSMIC Files
zoom-in = Zoom In
default-size = Default Size
zoom-out = Zoom Out
grid-view = Grid View
list-view = List View

# Split and combine, as in 7-Zip
split-file = Split File…
combine-files = Combine Files…
split-title = Split { $name }
combine-title = Combine { $name }
split-to = Split to
combine-to = Combine to
split-volume-size = Split to volumes, bytes
split-presets = Presets
split-size-invalid = Enter a size such as 10M, 700M or 4092M.
split-too-small = { $name } is not larger than one volume.
split-volumes = { $count ->
    [one] Makes 1 file
   *[other] Makes { $count } files
} of up to { $size }.
combine-parts = { $count ->
    [one] 1 piece
   *[other] { $count } pieces
}, { $size } in all.
split = Split
combine = Combine
pending-split = Splitting { $name }…
pending-combine = Combining { $name }…
completed-split = Split { $name }
completed-combine = Combined { $name }
split-exists = { $name } already exists. Choose another folder, or move it away first.
split-changed = { $name } changed while it was being split.
combine-not-first = Choose the first piece, the file ending in .001.

# Tools, as in 7-Zip
tools = Tools
benchmark-menu = Benchmark…
benchmark = Benchmark
benchmark-description = Measures how fast this computer compresses and decompresses with 7-Zip's LZMA.
benchmark-dictionary = Dictionary size
benchmark-threads = Number of CPU threads
benchmark-passes = Passes
benchmark-passes-done = Passes done
benchmark-memory = Memory usage
benchmark-elapsed = Elapsed time
benchmark-start = Start
benchmark-restart = Restart
benchmark-stop = Stop
benchmark-compressing = Compressing
benchmark-decompressing = Decompressing
benchmark-current = Current
benchmark-resulting = Resulting
benchmark-speed = Speed
benchmark-usage = CPU usage
benchmark-rating-usage = Rating / usage
benchmark-rating = Rating
benchmark-total = Total rating
delete-temp-files-menu = Delete Temporary Files…
delete-temp-files = Delete temporary files?
delete-temp-files-body = { $items ->
    [one] 1 temporary item
   *[other] { $items } temporary items
} from opened archives ({ $size }) are not used by any open tab.
no-temp-files = There are no temporary files to delete.
temp-files-deleted = { $items ->
    [one] Deleted 1 temporary item
   *[other] Deleted { $items } temporary items
}
temp-files-failed = { $items ->
    [one] 1 temporary item could not be deleted
   *[other] { $items } temporary items could not be deleted
}

# Windows
open-in-new-window = Open in New Window
