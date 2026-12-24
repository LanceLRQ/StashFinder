# StashFinder

[简体中文](README.md) · English

StashFinder catalogs drives on Windows. Say you remember saving a video but can't remember which external drive holds it. If you've already indexed that drive, you can look up the partition and path now and plug it in when you need to open the file.

## Download v0.1.0-beta.2 (pre-release)

[Windows x64 portable ZIP](https://github.com/LanceLRQ/StashFinder/releases/download/v0.1.0-beta.2/StashFinder-0.1.0-beta.2-windows-x64-portable.zip) · [SHA-256 checksum](https://github.com/LanceLRQ/StashFinder/releases/download/v0.1.0-beta.2/StashFinder-0.1.0-beta.2-windows-x64-portable.zip.sha256) · [Release notes in English and Chinese](https://github.com/LanceLRQ/StashFinder/releases/tag/v0.1.0-beta.2)

This beta is portable only and runs on Windows 10 and 11 (x64). The executable is unsigned. Testing on clean Windows installations is still in progress. Before extracting the ZIP, run `Get-FileHash .\StashFinder-0.1.0-beta.2-windows-x64-portable.zip -Algorithm SHA256` in PowerShell and compare the result with the first field in the checksum file.

**Upgrading from a previous portable build?** Back up your data and keep the old folder. Exit the old version from the system tray and close all Quick Search windows. Extract the new ZIP into a new folder, then copy the entire old `data/` folder into it. If your library is stored elsewhere, keep that external index folder too. [Portable guide](docs/portable.en.md)

## What's new

- **Native workspace.** Overview, Browse, Search and Tasks share one window. You can opt in to restoring browsing tabs and locations at startup. Background updates preserve the selection and scroll position where possible.
- **Search.** Switch between all registered partitions, a single partition and the current folder. File type filters support custom expressions and macros.
- **Library management.** Back up a running library, restore it, migrate it or roll back. StashFinder stops writes before switching and keeps the previous library. Backups are unencrypted and contain file names, paths and settings. They exclude source files and thumbnails. [Library guide](docs/development.en.md#library-backup-restore-and-migration)
- **Indexing.** Fixed a problem that could prevent rebuilds from finishing on busy drives. Failed incremental updates retry at increasing intervals and reuse unchanged index data.
- **Thumbnails.** The temporary browsing cache and long-term offline library are separate. Long-term storage is off by default. Use **Tools → Settings → Image cache** to set a limit, clean up or compact the library. A limit reserves no disk space.

## Getting started

1. Extract the entire ZIP to a writable folder and open `StashFinder.exe` as a regular user. Choose **启动索引后台** (Start indexing backend) and approve the Windows administrator prompt. The main window stays unprivileged.
2. In **概览 → 登记分区…** (Overview → Register partitions), select the partitions you want and leave automatic initial indexing enabled. Once indexing finishes, double-click a partition to browse it, or enter a query in the overview and press Enter.
3. Open `QuickSearch.cmd` to search independently. Both entry points share the same library, stored by default in the adjacent `data/` folder.

Ctrl+T opens a Browse tab, Ctrl+Shift+F opens a Search tab, and Ctrl+Tab switches tabs. Choose **目录库 → 索引任务** (Library → Index tasks) to see index progress and history. Ctrl+P opens Settings. To use the web workspace, run `StashFinder.exe --web-ui`. The web entry uses the system WebView2 Runtime.

## Searching and browsing

Run `StashFinder.exe --browse` or choose **浏览 → 已登记分区** (Browse → Registered partitions) in Quick Search to browse the indexed folders on a partition, including offline ones. Press Backspace to go up or Ctrl+F to return to search.

In Quick Search, choose **浏览 → 索引任务** (Browse → Index tasks) or run `StashFinder.exe --tasks` to see execution phases and errors in the native window. Cancel a queued, running or waiting task to pause automatic updates for its partition. Once the partition is online and ready, you can retry a failed, interrupted or cancelled task.

Run `StashFinder.exe --quick-search` to search registered partitions with the main desktop closed. In the results list, press Enter or double-click to open an online item, or press Ctrl+Shift+C to copy the path of an online or offline record.

Search includes both online and offline registered partitions by default. Browse folders and open search results in separate tabs, then return to where you left off. While a drive is offline, you can see the last saved names, paths, sizes, and timestamps, along with any cached thumbnails. Reconnect the drive to open or work with the files. You can include historical records from before a reformat in the search scope.

- Search by name or path, or filter by type, size, and date. For example, `*.mkv size:>=1GiB` finds MKV files at least 1 GiB in size. Save filters as presets or bookmark the whole search. [Search syntax and examples](docs/search.en.md)
- Find duplicate candidates by name and size across the full set of filtered results. Groups are based on metadata. Check the files separately to confirm whether their contents match.
- Copy, cut and paste, rename, or delete files on connected drives. You can also drag files into File Explorer to copy them. [File operations and shortcuts](docs/file-operations.en.md)

## Indexing and thumbnails

StashFinder scans registered partitions in read-only mode to collect file and folder metadata. Searches read the index directly. On NTFS, StashFinder uses the USN journal for incremental updates when it is available. You can choose a directory scan when the journal is missing, or give separate consent to create a journal. For exFAT and FAT32, StashFinder scans directories, monitors changes, and checks existing records when the drive reconnects.

Choose file analysis for a partition or folder to generate thumbnails ahead of time. Choose **Tools → Analysis and thumbnail progress…** to see progress and the total number of files. On an online NTFS partition with a continuous USN journal index, you can also identify video files with ambiguous extensions such as `.ts` or `.dat`. This requires `ffprobe.exe` with `fd:` support on your `PATH`. The Video filter can use the saved results offline. [File analysis and thumbnail cache](docs/system-visuals.en.md)

## Development

The backend is written in Rust, the native UI uses Rust and Win32, and indexes are stored in local SQLite databases. The web workspace uses Tauri 2, React and TypeScript. Follow the [development guide](docs/development.en.md) to set up the build environment and run these commands from the repository root.

```powershell
pnpm install --frozen-lockfile
pnpm check
pnpm package
```

The portable ZIP and checksum file appear under `.local/packages/`. Run `pnpm dev` to develop the web workspace. [Query performance baseline](docs/query-performance.en.md)

## License

[MIT](LICENSE) · [Third-party notices](docs/third-party.en.md)
