# Media library and folders

The media library is the `media` directory of the Pusher data root. Folders are
**real subdirectories** of it: what you see in the drawer is what is on disk, and
there is no index or daemon state to keep in sync.

## Using folders (media drawer)

- **New folder** creates a folder inside the folder you are viewing. Type the
  name, Enter to create, Esc to cancel.
- Click a folder to open it. The line under the buttons is the breadcrumb
  (`Library / Trips / 2026`); **Up** goes to the parent folder.
- **Rename** / **Delete** are on each folder row.
- **Delete** of an empty folder removes it. A folder with items asks first;
  accepting moves everything inside (media and subfolders) to the parent folder
  and then removes the empty folder. Media is never deleted by a folder
  operation.
- **Move** on a media row opens a menu of destinations (the top level and every
  folder). You can also **drag a media row onto a folder row**, or onto **Up** to
  move it to the parent folder.
- **Import files** copies into the folder you are viewing.
- **Search** looks through every folder (media by name or type, folders by name).
  With an empty search the drawer shows only the current folder.
- Selection numbers (render order) follow media when it is moved or its folder is
  renamed. Deleting a folder drops its media from the selection.

## Rules

- Folder names are trimmed and cannot be empty, contain `/` or `\`, contain a NUL,
  or start with `.` (so `..` and `.projects` are rejected).
- If the destination already has the name, the same suffix rule as import
  applies: `photo.jpg` becomes `photo-2.jpg`, a folder `Trips` becomes `Trips-2`.
  Creating a folder whose name exists is an error instead.
- A folder cannot be moved into itself or its own subfolders.
- Dot directories (`.projects` holds render projects) are never listed, renamed,
  moved or deleted; operations only accept paths inside the library.
- Folder work runs on a background thread; the UI never blocks on the disk.

## For code

- `media::list(dir)` returns supported media from `dir` and every visible
  subfolder, recursively, sorted by path. Each entry is the real file path, so
  folder names are part of the path. Dot directories are skipped.
- `media::folders` (`media_folders.rs`) holds the pure filesystem operations:
  `validate_name`, `create`, `rename`, `move_to`, `delete`, `count`,
  `subfolders`, `all`. Tests: `media_folders_tests.rs`.
- `MediaDrawer.selected` is still a `Vec<PathBuf>` of real file paths.
