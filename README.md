# My Explorer

A lightweight, standalone file explorer for Windows 10 and 11, written in Rust.

This is a fork of [Win-lite](https://github.com/Watchdogitsme/Win-lite) by Watchdogitsme. It keeps only Rust Explorer.
The taskbar, Start menu, search, settings app and installer are removed.

My Explorer runs as an ordinary app. It does not start with Windows, and it changes folder associations only if you [ask it to](#open-folders-with-my-explorer).

## Build

You need stable Rust and the Visual Studio C++ Build Tools (with a Windows SDK).

```powershell
cargo test --workspace --lib
cargo build --release
```

The app is `target\release\my-explorer.exe`. It takes an optional folder:

```powershell
.\target\release\my-explorer.exe "C:\Some\Folder"
.\target\release\my-explorer.exe --select "C:\Some\File.txt"
.\target\release\my-explorer.exe --new-window
```

## Open folders with My Explorer

After a release build, this makes folders, drives and Win+E open in My Explorer for the current user. It needs no administrator rights.

```powershell
.\rust-explorer\scripts\default-folder-app.ps1
```

Add `-Restore` to give them back to File Explorer. The script copies the app to `%LOCALAPPDATA%\Programs\MyExplorer`, so run it again after each build. "Show in folder" in most other apps opens My Explorer with the file selected; apps that start `explorer.exe` themselves still open File Explorer, and so does Control Panel. Inside a File Explorer window, folders open in that window as usual; right-click one and choose "Open in My Explorer" to switch.

## Settings

Settings are JSON files in `%LOCALAPPDATA%\MyExplorer`, separate from Win-lite's. Delete that folder to reset the app.

## Shortcuts

- `Ctrl+T` / `Ctrl+W` / `Ctrl+Tab`: new tab / close tab / switch tab
- `Ctrl+N`: new window
- `Ctrl+L` or `Alt+D`: edit the path; `Up` / `Down` pick a suggested folder and `Tab` fills it in
- `Ctrl+F`, or just start typing: find files by name in the current folder and its subfolders
- `Alt+Left` / `Alt+Right` / `Alt+Up`: back / forward / up
- `Ctrl+Shift+N` / `F2` / `F5`: new folder / rename / refresh
- `Del` / `Shift+Del`: move to Recycle Bin / delete permanently
- `Alt+Enter`: properties of everything selected
- `Space`: preview

## Tabs and windows

Drag a tab to reorder it. Drag it out of the window to open it in a new one, or drop it on another My Explorer window to move it there.

## Dragging files

Drag with the right mouse button to choose between copying, moving and creating shortcuts. Files dragged out of a mail program or a ZIP archive are saved in the folder you drop them on.

## Preview

Select a file and press `Space`:

- PDF: one page at a time; scrolling past the end turns the page
- Word and PowerPoint: the text only
- Excel: the text of the first sheet; dates appear as the numbers Excel stores
- video: click to pause, click the bar to jump; it plays what Windows itself can play

A PDF, Office or video file that is only in the cloud is not downloaded for a preview.

## Columns in Details

Drag the line between two column headers to change the widths. Right-click the headers to choose columns or reset them. Each folder remembers its own.

"Date taken" is read from photos on this device only, so it never downloads anything. Sorting a big folder by it takes a while the first time; the dates are then kept in `dates_taken.txt` with the settings.

## Cloud files

In folders kept in sync by iCloud, OneDrive and similar apps, each file shows where it is:

- cloud: online only
- arrow down: waiting to download
- tick in an outlined circle: on this device
- tick in a filled circle: always kept on this device

Select a file to see its state in words in the status bar.

## Known issues from upstream

- [Win-lite#24](https://github.com/Watchdogitsme/Win-lite/issues/24): Windows can freeze when right-clicking the Rust Explorer shortcut. The likely cause is QuickSearch, which suspends the Start menu process that "Pin to Start" appears to depend on. My Explorer does not include QuickSearch and never suspends other processes.

## Copying, moving and undo

- When a name is already taken, Windows asks whether to replace, skip or decide for each file. Pasting a copy next to its original still makes a "- Copy".
- Undo never touches files that were replaced or folders that were merged. A replaced file cannot be brought back.
- Undo stops with a message if something new is already at the original place.

## Layout

- `rust-explorer`: the app
- `win-lite-core`: drawing, themes, menus and translations

The crate names are unchanged so that upstream fixes are easier to merge.

## License

MIT. See [LICENSE](LICENSE). Original work copyright (c) 2026 Watchdogitsme.
