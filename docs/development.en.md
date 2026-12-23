# Development and validation

[简体中文](development.md) | English

This project provides the desktop shell, partition registration, automatic NTFS indexing and incremental updates, task management and offline file search. Automatic updates are enabled for registered partitions; unregistered partitions are not scanned. A missing USN journal requires a scanning choice or separate creation consent. Use Index settings for manual validation. The M0 file bridge view is shown only in frontend development builds, separate from real search results.

NTFS volume identity queries require a read-access handle, not a zero-access device-attribute handle. VHD acceptance exercises this query; automated checks cannot replace device-level validation.

## Environment and build

- Windows x64, targeting Windows 10/11. A successful developer-machine run does not validate both systems.
- Rust 1.94.0, pinned with rustfmt and Clippy in `rust-toolchain.toml`.
- Node.js 22.22.2 or 24.15.0 and later within those major versions, or Node.js 26 and later. The root `package.json` pins pnpm 12.19.0.
- MSVC C++ build tools, Windows SDK, and WebView2: see the [official Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).
- Preserve `Cargo.lock` and `pnpm-lock.yaml`. Initial dependency downloads require network access. pnpm manages frontend dependencies, and Cargo manages Rust dependencies.

From the repository root:

```powershell
pnpm install --frozen-lockfile
pnpm check
```

The check runs Rust formatting, Clippy with warnings denied, tests and builds, plus Prettier, TypeScript, component tests and Vite builds. Close the validation window and foreground service process first so Windows does not lock build outputs. Outputs in `target/` and `ui/dist/` are ignored.

When available memory is limited, set `$env:CARGO_BUILD_JOBS = '1'` in the current terminal before running the check. The first full Windows/Tauri dependency build can require substantial memory; a single build job reduces concurrent memory use.

## Run the validation window

Start the development GUI and backend together from the repository root as a standard user:

```powershell
pnpm dev
```

The launcher clears orphaned development backends from this checkout, then allows up to about 60 seconds for a new backend to respond before starting Tauri. Development data lives in `.local/dev-assets`. A compatible backend already listening on the verification pipe is reused. On exit, the launcher stops only the process it started. Run `pnpm dev:cleanup` to clear orphaned development backends on its own. To debug the components separately, run `cargo run -p stashfinder-service -- --foreground --data-dir "$PWD\.local\dev-assets"` and `pnpm --dir ui run tauri dev` in separate terminals.

The app opens on the Overview tab, pinned at the far left. Double-click a partition to browse its directories. Select a partition and choose More details to see its ID, capacity sample time and indexing times. Open the Settings dialog from Tools → Settings or press Ctrl+P. Multiple search tabs run independently in the same desktop window. Open Catalog → Index tasks to see progress and history for manual indexing. Automatic indexing appears in the task list only after a failure or interruption, or when confirmation is required. The Overview sidebar shows partition details and index status. Cancellation targets a task ID and pauses its partition until updates are explicitly resumed. An ordinary foreground process may lack access to physical disk layouts. The UI reports this explicitly. Use the LocalSystem verification service below for complete device validation. Help → About and diagnostics reports the actual app version, backend mode and connection state. The local pipe allows the configured account, SYSTEM and administrators and rejects remote clients. IPC accepts neither database paths nor arbitrary commands.

### Win32 main workspace

Release packages open the native workspace by default. Start the development backend in a separate terminal, then run `cargo run --locked -p stashfinder-desktop -- --native-ui` to open the native workspace. `pnpm dev` opens the web workspace for development. Run `StashFinder.exe --web-ui` to open the web workspace from the same release.

Use a dedicated catalog to verify tabs, Settings dialogs, partition registration and indexing, the directory tree and history, previews and file operations, filter presets, bookmarks, and CSV export. Run `cargo test --locked -p stashfinder-desktop --test native_desktop -- --ignored --test-threads=1` for the interactive smoke test. Check that the native window starts without WebView2 child processes, connects to the correct backend in each distribution mode, and works with File Explorer.

### Native Win32 Quick Search

Both installation modes add **StashFinder 快速搜索** (Quick Search) to Start. Its target is `StashFinder.exe --quick-search`. In the default mode, the first client asks before starting a shared backend. The backend stops after its last client exits. In Windows service mode, the first query starts the registered service if needed and checks its mode and process ID. Closing all windows leaves the service running. Exit the main application and Quick Search before upgrading, changing modes, or uninstalling.

In a portable folder, run `StashFinder.exe --quick-search` or double-click `QuickSearch.cmd` to search that folder's `data/index` independently. The main application and search windows share one backend. The backend releases the index after the last client exits.

Start the development backend and native search window from a non-elevated terminal at the repository root:

```powershell
pnpm dev:native
```

Development builds connect to `\\.\pipe\StashFinder.M0` by default. The launcher can reuse a running development backend. To connect to a separate running backend, run `target/release/stashfinder-native-search.exe --pipe '\\.\pipe\StashFinder.name'`. The installed window connects to `\\.\pipe\StashFinder.Installed`. The window and backend must use the same protocol version. Quick Search uses Windows system controls.

Choose **浏览 → 已登记分区** (Browse → Registered partitions) in Quick Search or run `StashFinder.exe --browse` to browse the index in a read-only native view. Press Enter or double-click a partition or folder to enter it. Backspace goes up one level. The connection state comes from the last partition listing. Pages use the same index generation and revision. Use F5 to refresh after a change. A rebuilt index takes you back to the partition root. Ctrl+F returns to the previous query.

In the results list, press Enter or double-click to open one online file or directory. Ctrl+Shift+C copies the selected paths in list order. Both actions are available from the File menu. An offline path uses the registered partition name and volume-relative path. Opening an online item rechecks the file identity.

Type to search, or press Enter to submit immediately or retry. Click Name, Volume path, Partition, or Size to sort the entire result set. Ctrl and Shift select across pages. Ctrl+A selects all results when the list has focus. Drag up to 10,000 selected entries into Explorer to copy them. The status column shows the partition connection state at search time. Dragging rechecks the current partition and file identities. After a backend restart, dragging an old result clears the expired list and prompts you to search again. Press Enter in the search field, then select and drag the file again.

On an interactive Windows desktop, run `cargo test -p stashfinder-native-search --locked -- --ignored --test-threads=1` to check the disconnected-backend message and control dimensions after a DPI change.

To verify native index tasks, keep the main desktop closed and start indexing a dedicated test partition. Open **浏览 → 索引任务** (Browse → Index tasks) or run `StashFinder.exe --tasks`. Observe the execution phase, cancel the selected task and verify its cancelled state and the partition's paused state. Retry and check that a new execution appears and the test files become searchable on completion. With two windows open, refreshes and reordered rows should preserve the selected task ID. Disconnecting the backend should show a read error and disable actions until it reconnects.

## Optional Windows installer

This beta builds and distributes the [portable package](#portable-builds) only. The installer script remains available for separate testing. Run `pnpm package:installer` explicitly to generate an NSIS installer in `target/release/bundle/nsis/`.

Keep the default `Program Files\StashFinder` directory. A fresh install defaults to desktop management. When opening the app, choose **Start indexing backend** or **Start later**. Approve UAC if Windows prompts you when starting the backend. The process stops when the last client exits. Select the Windows service option to register and start the automatic `StashFinder` service, which keeps running after the GUI closes. Opening the app or reconnecting from About and diagnostics starts a stopped service. Both modes keep the GUI unelevated and share the protected `%ProgramData%\StashFinder` index and configured account.

Exit the main application and Quick Search, then rerun the installer to switch modes. Setup remembers the last selection. For silent setup use `/S /SERVICE` or `/S /NOSERVICE` to select a mode explicitly. `/S` alone reuses the saved choice. When upgrading from a multi-executable service installation, check that the service image changes from `stashfinder-service.exe` to `StashFinder.exe` and that the original account can still search its registered partitions. Uninstall removes the service registration and keeps the index directory.

## Desktop and preferences acceptance

- Enter a query in Overview and press Enter to open a search tab. Open two search tabs with different filters, sort orders and scroll positions, and switch between them to verify that each keeps its state. Complete results are loaded in bounded viewport pages. The empty result message appears in the center of the results area.
- Register partitions opens a dialog. Closing it preserves the overview connection filter. Device messages during registration appear in the overview status bar. A service disconnect keeps the displayed asset snapshot and reports the error.
- Settings → General supports default path matching and a default file filter. Path matching applies to new search tabs, and the default filter also applies to directory lists. Verify that OK saves the draft, Cancel discards it, and saved settings persist after restarting. Apply cache maintenance and sync policy in their own categories.
- Restore previous browse tabs and locations at startup is off by default. Turn it on, exit fully and reopen the same catalog. Check that browse locations return and search tabs and queries stay closed. Close an unavailable tab, verify navigation in the remaining tabs and reset the pane and column layout in View.
- Choose Start later and hide the status bar. Confirm that the search results area still lets you start the backend. Verify last mounts, remaining space percentage and the sample time for an offline partition. Incremental updates and full scans record separate successful completion times. Older catalogs display unknown when no such record exists.
- Check the active bindings in Help → Keyboard shortcuts. Verify Alt access keys, arrow-key navigation into and out of submenus, Ctrl+P to open Settings, and focus restoration on close. Ctrl+Q and File → Exit use the native exit flow.
- Preferences live in `preferences.json` under Tauri's `app_config_dir` (usually `%APPDATA%\io.github.lancelrq.stashfinder\preferences.json` on Windows), separately from service indexes. Saving replaces the file through a temporary file in the same directory; failures preserve the old configuration and show an error. System startup entries are not changed.
- Corrupt or unsupported configuration versions produce an explicit error. Back up and move the configuration file, then restart to restore defaults. Do not change the index databases to reset the UI.
- Settings remains accessible without the service. UI preferences still work; About and diagnostics can reconnect and never reports a failed read as connected.
- Check the initial 1280×800 and minimum 1000×650 window sizes, plus Windows scaling at 100%, 125%, 150% and 200%. Component tests do not replace native-window and real-backend validation.

## Directory browsing and tabs acceptance

- Click a partition name in Overview or select a registered partition in Files. The tree reads the local index on demand and works offline. Double-click a folder or press Enter to enter it; use breadcrumbs or Alt+Up to go up.
- Use + or Ctrl+T for a browse tab, Ctrl+Tab to switch, and Ctrl+W to close. Each tab retains its location, scroll and multi-selection. Ctrl/Shift-click and arrow keys select entries; Ctrl+A selects all immediate directory children. Renaming a partition or changing its drive letter does not change its directory identity.
- Typing a query in a browse tab or searching from Overview opens a new search tab. File → New search tab and Ctrl+Shift+F also open one. Ctrl+F focuses the current search field. Closing a search tab returns to the source tab if it is still open. A result's context action, “在新标签页浏览所在目录” (browse parent in a new tab), uses filesystem and directory IDs and works offline.
- The top View menu and the file toolbar's view controls toggle the tree, metadata preview and breadcrumbs. Resize tree and preview panes from their bottom corners. Preview shows indexed metadata only, explicitly labels unknown values and never reads file contents. Tab and pane state lasts for the current window session.
- Directory pages contain at most 100 entries and normally target 16 KiB. A long entry can occupy a page by itself. Shared ancestor path prefixes travel only once. Load more fetches subsequent pages; a search target beyond the loaded page requires loading more to view it. F5 refreshes the current directory. Index changes reject old page cursors and prompt a refresh; read failures preserve visible rows instead of displaying an empty directory. A confirmed deleted directory falls back to its nearest available ancestor and clears selection.
- With a matching ordinary-user GUI and backend build, verify online and offline partitions: nested folders, two tabs with independent selection and scrolling, search and return, parent-directory location from results, and pane toggles. Automated tests and controlled browser fixtures do not replace real IPC acceptance.

## Production file operation acceptance

See [file operations](file-operations.en.md) for shortcuts, availability and limits. The desktop runs ordinary-user operations; service selection endpoints are read-only. Protocol 7 adds chunked selection. Partition schema 4 independently stores native scan identity. Older scan catalogs remain searchable but require an identity update before real operations.

After building, obtain the ordinary GUI user's SID, then run this in administrator PowerShell with a new disposable test directory:

```powershell
target/debug/stashfinder-service.exe --sid
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-REPLACE-WITH-USER-SID' -FileOperationsVhdDirectory 'D:\tmp\StashFinder-M6-new-directory' -HoldSeconds 1800
```

The temporary LocalSystem service uses an isolated catalog. A new 1 GiB VHD supplies NTFS/exFAT/FAT32 partitions and ordinary, Chinese, folder, empty-folder, long-path and collision fixtures. No USN journal is created and only test partitions are registered. Start ordinary-user GUI checks after `verification.json` reports `ready: true`. Create `stop-gui` inside the test directory to finish early. The script detaches its exact VHD; the wrapper stops/removes the temporary service, retaining the image, isolated data and evidence. Inspect reports on failure; never substitute personal disks. `-FileOperationsPhase Resume` only resumes the previously generated, label-matched fixture partitions with a new empty test catalog.

Check complete multi-selection and same-parent native menus; Explorer copy/drop contents and unchanged sources; bidirectional app/Explorer cut/paste, cross-volume moves and external physical sources; conflicts, cancellation and partial results; F2 and case-only rename; recycling and restoring only the test item; default cancellation and explicit permanent-delete confirmation; offline/replaced identity rejection, letter changes and backend restart; text/IME focus and close-during-operation prompts. Never empty the whole Recycle Bin or substitute drop acceptance for destination-file checks. Test a long source file copied to a short destination separately from copying a deeply nested folder hierarchy, which can encounter Windows limits.

A real IPC/native check is ignored by default. Run it only against the authorized, ready VHD above. It creates its own fixtures and checks identity, batch cross-volume copy, moves, truthful case-only rename results and permanent deletion on all three filesystems. It does not replace GUI acceptance:

```powershell
$env:SF_M6_MANIFEST = 'D:\tmp\StashFinder-M6-new-directory\verification.json'
cargo test -p stashfinder-service --test file_operations_real registered_three --locked -- --ignored --nocapture
Remove-Item Env:SF_M6_MANIFEST
```

With the three-partition test backend and VHD ready, verify fast-remount recovery from elevated PowerShell. The command reuses only the authorized test image in the manifest. It neither installs nor restarts the service or creates journals. It briefly remounts read-only, restores read/write access, and creates, renames and deletes only new fixtures. Each change must reach the catalog automatically within 45 seconds while the service PID and registration identities stay unchanged:

```powershell
.\scripts\verify-scan-remount.ps1 -Manifest 'D:\tmp\StashFinder-M6-new-directory\verification.json'
```

Results are saved as `remount-verification.json` in the test directory. The original backend wrapper retains cleanup ownership. This does not replace unexpected-disconnect testing on real USB hardware.

The `registered_failures` case in `file_operations_real` is ignored by default and may only be explicitly run in the same authorized test environment. It checks cancellation, rename collisions, sharing denial, path replacement and actual partial copying. Select Cancel if Windows displays its file-in-use dialog; do not run every ignored case unattended.

## Partition registration acceptance

- Leave the main desktop closed and run `StashFinder.exe --browse` with an empty catalog. Open **登记分区…** and check that no volume is preselected. Identify the test volume by its label and mount point. Verify automatic indexing, manual indexing after clearing the checkbox, and the scan-only option for NTFS without a journal. Once the status bar reports a published index, press Ctrl+F and search for a known file. Reopen registration and verify the registered state.
- Open Register partitions from Overview and select the partitions to manage. Build the index after registration is checked by default and queues the initial build. Clear it to start later from the partition's Index settings. For NTFS without a USN journal, choose an indexing mode first. Creating a journal requires separate consent.
- Registered partitions are grouped by physical disk, with current mounts, filesystem, capacity and collection time. Naming changes software records only, not volume labels.
- The backend checks devices approximately every 5 seconds and online NTFS changes approximately every 2 seconds; device latency and running tasks affect response time. Offline capacity is historical and unavailable values remain unknown.
- Conflicting or insufficient identity evidence and database errors have explicit states. Uncertain devices are not automatically associated. If stable evidence is missing (for example, an MBR disk lacks a device serial), explicit confirmation saves a registration only. Indexing remains unavailable. Check the connection and refresh devices. Once identification succeeds, register a separate library without changing the old records. Older first-build tasks with insufficient stored evidence stop waiting and show the reason for failure. Formatting preserves old records as historical; the new filesystem needs explicit registration. Manual removal of historical records is not available yet.
- Registrations, IDs, names and historical capacity survive UI/service restart. A missing or corrupt ready database is not replaced by an empty one, and other partitions remain usable.

Foreground development requires an explicit absolute data directory. SCM mode defaults to `%ProgramData%\StashFinder`, which must be provisioned beforehand as a direct child of ProgramData. Disable root ACL inheritance, grant only SYSTEM and Administrators inheritable full control, and disallow reparse points. The GUI reads through the service, not directly from databases. The verification script below provisions isolated protected storage.

`catalog.sqlite` stores registrations, `volumes/<filesystem-id>.sqlite` stores independent filesystem data and `tasks.sqlite` stores tasks, automatic-update policy and paused partitions. SQLite uses WAL/FULL, so copying a live main database alone is insufficient for backup. Check `scripts/protocol-version.ps1` or the `protocol` field in the package's `manifest.json` for the protocol version. Each frame is capped at 2 MiB. Assets, tasks, directory entries and search results are paginated. Update the UI and service together. Existing partition databases migrate transactionally only after ownership validation.

## Library backup, restore and migration

Open **Library** (目录库) in the native installed or portable workspace. **Current location** shows the index path. Keep the default data directory for the location record and exclusive lock. Installed builds request elevation for maintenance of protected storage.

1. **Back up**. Select a trusted destination. The app creates a new folder while the backend can keep running. It fixes the registration set and takes a separately timed SQLite snapshot of committed data for each database. This includes current and historical partitions, aliases, capacity, tasks, sync policies, categories, filter presets and search bookmarks. The unencrypted backup contains file names and paths. Original files and image caches are excluded. Keep the entire folder including `manifest.json`.
2. **Restore**. Select the backup folder and then a parent folder on a local fixed disk. The app prepares a new directory and checks the manifest, sizes, SHA-256 digests, database versions and integrity, partition ownership and preferences before switching. Use only trusted backups. The backend rediscovers devices and marks unfinished tasks as interrupted. Journal creation still requires separate consent.
3. **Migrate**. Choose a parent folder on a local fixed disk. The app creates a separate subfolder, copies the active library and verifies it. Removable and USB disks can store backups but cannot host a new active library.
4. **Roll back**. Return to the previous library and its preferences. Both locations remain independent. Changes are never merged. Rollback switches between the two most recent locations.

Exit Quick Search before restoring, migrating or rolling back. Confirmation closes the workspace. Maintenance waits for background writes to stop and attempts to restart a previously running Windows service. Reopen the workspace to check the location, registrations, bookmarks and offline search. If the new disk is unavailable, close all windows and run `StashFinder.exe --library-rollback` or recover from a backup with `StashFinder.exe --library-restore`.

Use isolated test directories for acceptance. Back up while running, rename a partition, restore to verify its old name, then roll back to check its new name. Remove one partition database from a test backup and confirm that restore fails without changing the active location. Verify shutdown, restart and permissions in both desktop-managed and Windows service modes.

## Automatic-update acceptance

- Settings → Indexing and synchronization enables automatic updates by default. Disabling requires confirmation and lets running tasks finish; manual indexing remains available. Failed saves retain the previous policy.
- Reconnection validates identity and journal bounds before replay from the saved cursor. With automatic updates enabled, the background service rebuilds only the affected partition when it is online, its identity is confirmed, and the existing USN journal can no longer replay from the saved cursor. The old active generation remains searchable until the rebuild succeeds. With automatic updates disabled, a manual incremental retry still requires confirmation if the cursor has expired. Creating or enlarging the USN journal requires separate consent. A failed change-page read does not advance its cursor or prove deletion.
- Two indexing workers share registered partitions by physical disk. Partitions on the same disk run serially. Up to two disks can run concurrently. Empty journal checks do not create tasks or reload caches. After successive failures, automatic updates wait 5, 25 and 125 seconds before checking again, then 5 minutes per attempt until success resets the delay. There are no automatic retries while paused, with automatic updates disabled or with an unconfirmed partition identity. Successful routine automatic updates and scans discard their execution records. Keep the latest 30 other finished tasks and each partition’s latest unresolved issue. Search and directory views refresh when their index version changes.
- Run `cargo test --locked -p stashfinder-service --test supervisor automatic_sync_recovers_after_three_failures -- --ignored` to exercise real retry delays. The test blocks three cursor commits in a temporary database, checks pause and resume, then clears the fault and waits for automatic synchronization. It takes about 3 minutes.
- Ordinary searches and duplicate searches have separate workers. The backend identifies the initiating process from its named pipe and reclaims abandoned snapshots when it confirms process exit. Snapshots survive uncertain process status. Run `cargo test --locked -p stashfinder-service --test supervisor --test pipe` to verify disk scheduling and client exit handling. See the [query performance baseline](query-performance.en.md).
- Pausing stops later batches and preserves committed data. Incremental work resumes from its cursor; full builds restart. Service shutdown or disconnection may wait for the current system call to return.
- Before running this command in an administrator terminal, explicitly authorize creating, changing and formatting the new test VHD and resetting its journal. Existing directories are rejected. The script unmounts its disk and removes the temporary service, retaining reports and test data.

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-your-normal-user-SID' -SyncVhdDirectory 'D:\tmp\StashFinder-M3-new-directory' -HoldSeconds 600
```

The script covers automatic builds, directory renames and hard links, incremental deletion, policy and pause controls, SCM restart, remounting with a new letter, journal replacement and post-format history. Results are in `.local/sync-verification.json`. A VHD does not replace physical USB surprise-removal or sleep/resume tests.

To build and launch without a development server:

```powershell
pnpm --dir ui run tauri build --debug --no-bundle -- -- --locked
& .\target\debug\stashfinder-desktop.exe
```

## NTFS indexing and offline search

1. Register an accessible NTFS partition. Index settings defaults to using an existing USN journal. If no journal is found, select Index settings in the Overview sidebar and choose an indexing mode. Basic scan is selected by default.
2. Scan-only mode creates no journal and starts monitoring before enumeration. Changes during a scan trigger validation; results are marked as scan snapshots. Creating a journal requires a separate checkbox: a new journal has a 32 MiB maximum and an 8 MiB allocation delta; existing settings remain unchanged.
3. Progress shows NTFS enumeration, metadata scanning and replay of changes during scanning. Cancellation is available. Failed/cancelled builds preserve the previous active index; readable data from a failed first build is marked incomplete. Read errors are not evidence of deletion.
4. Open file search. Matching is case-insensitive and includes paths by default: `aaa` matches `aaa\bbb.exe`; `aaa bbb` requires both words in either order; `"aaa bbb"` matches consecutive text. Filename-only mode and partition filters are available. Drive-letter terms match current online mounts only.
5. Detach the test disk, refresh devices, then search or restart the service. Partition names, relative paths, index timestamps and offline status must persist. Online describes partition state, not a guarantee that each snapshot entry still exists unchanged.

Search provides complete counts, global sorting, bounded batch pages, type/regex filters and metadata duplicate candidates; see search help. See file operations help for actions on real results. Reparse points are recorded without following targets; hard links retain multiple paths. File contents are not read. Cache and no-match performance still need optimization.

After validating a full build, the partition database publishes it and reclaims older generations in one transaction. A failed build keeps the active index and the latest failed attempt. Historical filesystems have separate databases. Open search snapshots remain pageable. SQLite reuses freed pages, so existing files may retain their size.

For complete device validation, run this command in elevated PowerShell. It explicitly authorizes journal creation and sample creation, renaming and deletion **only inside a newly created disposable VHD**:

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-your-normal-user-SID' -IndexVhdDirectory 'D:\tmp\StashFinder-M2-new-directory' -HoldSeconds 600
```

The script requires a nonexistent directory, creates a 512 MiB VHDX with an NTFS test partition, and compares Unicode names, zero sizes, hard links, long paths, reparse points and metadata against independent directory enumeration. It then tests changes during scanning, cancellation, detachment and search after SCM restart. `.local/index-verification.json` records sample size, build time, no-match query time and service working set. These small debug-build measurements do not represent million/ten-million-file performance. The successful hold period permits ordinary-user GUI acceptance while the test disk is already offline. Completion or failure detaches the disk and cleans up the temporary service, retaining the image and protected data.

## Scan mode and capacity acceptance

exFAT/FAT32 partitions scan automatically after registration. For NTFS without a journal, choose scan-only mode in the indexing dialog. The choice persists across restarts without creating a journal. NTFS retains file references and hard links; exFAT/FAT32 use relative paths within each filesystem instance, not stable object IDs across renames.

Online monitoring uses [FindFirstChangeNotificationW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-findfirstchangenotificationw) to coalesce changes before enumerating metadata again. It is not a persistent change journal. Idle volumes do not repeatedly rebuild, with fallback validation every 15 minutes. Reconnection, resuming automatic updates and service restart require validation. Read or monitoring failures do not publish a new generation or confirm deletion: the old index remains searchable, while incomplete first builds are explicitly partial. Continued changes retry a bounded number of times, with failures shown in the Overview sidebar. This mode rereads the registered partition. Allow space for the active index, the new generation and the transaction log during a rebuild.

Partitions display total, used and free space and the free percentage. Failed capacity reads retain the last successful values and timestamp with a separate error. They do not mark an online partition offline or block healthy indexing. Physical capacity remains separate; unallocated space is not partition free space.

This administrator check operates only on the specified new VHD. It creates a 1 GiB image with three 256 MiB NTFS/exFAT/FAT32 partitions, tests Unicode, empty files, long paths, online changes, SCM restart, detach/remount and offline capacity, and never creates a USN journal.

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-your-normal-user-SID' -ScanVhdDirectory 'D:\tmp\StashFinder-M4-new-directory' -HoldSeconds 600
```

Results are in `.local/scans-verification.json`. During the hold period, validate the partitions using the ordinary-user GUI. Creating `show-offline` in the test directory detaches the image for offline GUI checks; `stop-gui` ends the hold early. Cleanup detaches the image and removes the temporary service, retaining test files and catalogs. This does not replace physical USB surprise-removal, sleep/resume or large-scale performance tests.

## File bridge acceptance

Open the development view first. These operations are limited to disposable samples.

1. Use the prepare-samples button: by default it generates two files, a directory containing a file, and a file with a path longer than 260 characters. Their displayed locations are under the local application data directory `io.github.lancelrq.stashfinder/m0-samples/`. They remain after the GUI closes.
2. Click the first row and Shift-click the third (Ctrl toggles individual entries; Ctrl+A selects all). Press Ctrl+C or right-click and choose copy, then paste into an empty directory in Explorer. Verify contents, nested files, and that sources remain. Arrow keys select entries and Esc clears selection.
3. Use a second empty directory. Hold a selected row and drag directly into Explorer. The selected group should remain intact and only copying should be offered; Esc during dragging should cancel. Test `second.txt` alone first, then multiple files and the directory.
4. Test the long-path sample separately. Record source length, Windows version, acceptance and errors. Shell or target-application limitations must be reported rather than silently skipped.
5. Remove one generated sample and retry its operation; an unavailable error must appear. Only generated samples may be removed for this test, never personal files.

The file bridge uses Unicode absolute paths in `CF_HDROP` and `Preferred DropEffect=COPY`. Automated tests inspect paths, use Windows `IFileOperation` to copy all four fixture types into a temporary directory, and verify destination and source contents. They do not replace Explorer end-to-end acceptance. The GUI accepts generated sample IDs only, not arbitrary paths. Production partition-identity revalidation requires the future registration model.

API references: [Shell clipboard formats](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard) and [IFileOperation::CopyItems](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-copyitems). Global results can span directories, so the flat-item restriction of [BHID_DataObject](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitemarray-bindtohandler) must be respected.

Launching a development process from a packaged app can redirect AppData into the launcher's `Packages/.../LocalCache`, leaving external Explorer unable to access the logical paths. This has been observed in validation; see [Windows packaged-app filesystem behavior](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes). Launch from an ordinary terminal, or set `STASHFINDER_M0_SAMPLE_ROOT` to an already prepared external M0 fixture directory, for example under `D:\tmp`. The window reads the fixed fixture set without overwriting it and rejects missing or incorrectly typed entries. This is not general folder registration or scanning.

```powershell
$env:STASHFINDER_M0_SAMPLE_ROOT = 'D:\tmp\prepared-M0-fixtures'
& .\target\debug\stashfinder-desktop.exe
```

Run the cross-process clipboard test explicitly with `cargo test -p stashfinder-windows --test clipboard -- --ignored`. It replaces the system clipboard and must not run alongside manual acceptance. Tests within the same execution environment do not replace external Explorer acceptance.

### Extended operations (disposable fixtures only)

The context menu also offers cut, rename, recycle, permanent deletion and refresh. These validate the Windows bridge; they do not expand the agreed production feature scope.

- `Ctrl+X` publishes `Preferred DropEffect=MOVE` without moving the source yet. Paste into an empty Explorer directory, verify content and source removal, then press `F5` in the window. A clipboard-success message does not prove a move succeeded.
- `F2` renames one item using a complete name including the extension. Paths, invalid names and existing targets are rejected. Verify the old path is gone, contents are unchanged and the list reflects the new name.
- `Delete` requests recycling after confirmation. Verify the Recycle Bin item and restore it, then compare contents. Cancel if Windows warns that recycling is unavailable and offers permanent deletion.
- `Shift+Delete` permanently deletes after a separate confirmation, bypassing the Recycle Bin. First cancel and verify the source remains; then confirm for the designated fixture and check the source and Recycle Bin. Never use personal files.
- `F5` rechecks the fixed fixture paths. Missing entries remain marked unavailable for verification; this is not production index synchronization. Restore and refresh to make them available again. Restarting still requires the complete initial fixture set; prepare a new set for subsequent runs.

Rename and deletion use [IFileOperation](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-setoperationflags). Cancellation or partial failure reports an error and refreshes the list rather than claiming full success. Drag-out remains copy-only.

## Windows service validation

Stop the foreground process. Run `target/debug/stashfinder-service.exe --sid` as the ordinary GUI user. In an administrator PowerShell, supply that SID:

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-REPLACE-WITH-USER-SID' -HoldSeconds 120
```

The script copies the built service to protected `%ProgramFiles%/StashFinder-M0-Verification/`, provisions `%ProgramData%/StashFinder-Verification-<random-id>/`, manually starts temporary service `StashFinderM0` as LocalSystem, probes it, waits 120 seconds for ordinary-user GUI checks, then stops/removes the service and generated binary. Existing services or binary directories cause rejection. Data is retained for inspection and never reuses the development catalog. This is not a production installer; it queries device metadata without scanning files.

During the wait, the ordinary-user window should report a Windows background service. Close the GUI and run `target/debug/stashfinder-service.exe --probe` as that user; the service should still respond. Results are saved to ignored `.local/service-verification.json`. Actual second-account rejection and Windows 10 checks require corresponding test environments.

For drive-letter and detach/remount checks, explicitly add `-VhdDirectory 'D:\tmp\StashFinder-M1-new-directory'`. The script accepts only a new directory under D:\tmp, creates a 512 MiB dynamic VHDX and formats NTFS/exFAT/FAT32 partitions on that new disk. It verifies selection, naming, drive-letter changes, offline capacity, remounting and SCM restart. The hold period permits ordinary-user GUI checks; afterward the VHD is detached. The image and protected data directory are retained, not automatically deleted. Results are in `.local/assets-verification.json`. Never run these mounting/formatting tests against personal data disks.

After automated checks pass, the script creates an additional 64 MiB NTFS partition for GUI registration and naming; its drive letter is recorded as `guiMount`. Operate only on this test partition, then close and reopen the UI to check its name and the registration count. Failures also retain the requested diagnostic hold before disk and service cleanup; do not terminate the elevated script process directly.

## Synthetic baseline

```powershell
New-Item -ItemType Directory -Force .local | Out-Null
cargo build -p stashfinder-store --bin baseline --release --locked
.\target\release\baseline.exe .local\baseline-1m.sqlite 1000000 > .local\baseline-1m.json
.\target\release\baseline.exe .local\baseline-10m.sqlite 10000000 > .local\baseline-10m.json
```

The database path must not already exist. Each dataset contains 12 synthetic partitions, 1200 directories, Chinese/English names, duplicate names/sizes and nullable metadata. SQLite uses WAL, FULL synchronization and batched transactions, followed by an integrity check. The relationship cache loads from a reopened read-only database.

Reports include import, reopen and cache-load times, disk bytes, private commit, working set and peak working set. Five query classes run 20 repetitions each, reporting P95 for the first 200 results and comparing SQL/cache results. Queries use literal whitespace-separated AND substrings, not the full search grammar. Terms spanning a directory/name boundary conservatively match the full path.

The OS file cache is still warm after import; this is not a cold-start test. It does not measure real disk indexing, the complete production schema, global sorting, duplicates, regex, cancellation, GUI budgets or service idle budgets. Avoid simultaneous builds or other heavy tasks. `.local/` holds ignored validation artifacts.

## Real NTFS initial-index benchmark

Build the measurement entry point with `cargo build --release -p stashfinder-service --example index-benchmark --locked`. From an elevated terminal, run `target\release\examples\index-benchmark.exe <volume-GUID-path> <new-absolute-database-path> 600 [auto|legacy|sequential]`. The volume must already have a USN journal. The tool opens the explicitly selected volume for reading and creates an isolated database.

`legacy` uses directory scans. `sequential` forces sequential MFT reads and reports read, parse, object write, path import, journal replay, and search load time separately. `auto` can use the legacy path if the volume lacks required capabilities. The report records the actual strategy and fallback reason. Timeout uses cooperative cancellation.

The backend uses `auto` for initial builds and rebuilds on NTFS partitions with a valid USN journal. If the reader lacks a required capability or the initial parent relationships are incomplete, the backend discards the candidate generation and runs one complete legacy scan. Scan-only indexing uses directory reads and change monitoring.

From an elevated terminal, run `scripts/benchmark-ntfs-index.ps1 -Binary <absolute-benchmark-executable> -Volume <volume-GUID-path> -Output <new-directory-on-another-volume>` to alternate strategies. Run `node scripts/compare-ntfs-index.mjs <legacy-db> <sequential-db> <new-differences-jsonl>` with Node.js 24 or later to compare file identities, paths, and metadata. Avoid builds and other heavy work during measurement. The isolated VHD fixture in `scripts/verify-ntfs-sequential.ps1` requires authorization for its test target before execution.

When comparing tools, align partition scope and metadata options, start with empty catalogs, compare full paths and metadata, and record searchable and durable completion separately. Without clearing the OS file cache, this is not a cold-disk benchmark. NTFS directory metadata can lag behind handle queries, especially for hard links and files still being written; matching counts do not establish metadata equality.

Partition schema version 5 adds an object-to-path index while preserving records and cursors. Upgrade the backend and desktop together; older binaries cannot open upgraded catalogs. SQLite retains WAL and FULL synchronization. Its page cache grows on demand toward a 64 MiB per-connection target, which is not a total backend memory limit.

## Layout

`crates/core` defines identity/query models and the protocol; `crates/windows` provides device and NTFS adapters; `crates/service` coordinates registration, indexing and search jobs; `crates/store` provides the asset catalog, independent partition databases, search caches and synthetic baseline; `ui` provides asset management, search, file operations and development validation.

## Full search acceptance

See [search help](search.en.md). Verify category persistence across restart, cross-partition joint duplicate keys, zero and unknown sizes, regex errors, global column sorting, distant scrolling and cross-page selection, and cancellation. Regular batches target 16 KiB. A larger result travels on its own page. If device discovery fails, verify that healthy local indexes remain searchable and paths can be copied as text. Connections appear unconfirmed. Online-only filtering and physical file operations are unavailable. Catalog read errors surface separately. See the [query baseline](query-performance.en.md) for million/ten-million-row reproduction and limits.

For native lists with more than 256 rows in the main window and Quick Search, UI Automation enumerates visible rows only. `GetSelection` reports selected rows in that range. To reach an offscreen row, query `ItemContainer` by one-based `PositionInSet` or `SelectionItemIsSelected=true`, then call `VirtualizedItem.Realize`. Wait for the page to load before reading the name or using `Grid` to access columns in Details view. Use the search box for name searches.

Run `cargo test --locked -p stashfinder-desktop --bin stashfinder-desktop large_search_exposes -- --ignored --nocapture --test-threads=1` on an interactive Windows desktop to verify the viewport, navigation to the last row and actions in a million-row list. The test intercepts the Open command.

## Icons, thumbnails, and cache

See [system icons and thumbnails](system-visuals.en.md). The desktop obtains system images without elevation; the service only resolves indexed records for reading. Protocol 8 adds the image-record interface and search-result revisions. Images use the desktop bridge, outside the service's IPC frames and partition databases. The linked guide includes focused tests and online/offline GUI verification steps.

## Portable builds

Run `pnpm package` or `pnpm package:portable` to build the main application, native Quick Search and indexing backend into one `StashFinder.exe`. Each build creates a new directory under `.local/packages/` and refuses to overwrite an existing one. Keep the matching `.zip.sha256` alongside the ZIP. Run `scripts/verify-portable-package.ps1 -Archive <zip-path>` offline to check the archive hash, folder name, allowed files, individual hashes, x64 architecture and build paths without executing packaged programs.

Keep the workspace version in `Cargo.toml`, local packages in `Cargo.lock`, `ui/package.json` and `ui/src-tauri/tauri.conf.json` in sync. Packaging checks the Windows product version and remaps source and toolchain paths only for release builds. `scripts/portable-notices.mjs` generates the [license inventory](third-party.en.md) from Cargo and installed frontend dependencies. Local builds record working tree status. Tag builds require a matching `v<version>` tag and a clean build from source. They upload only the ZIP and its checksum.

Outside the installation directory, `StashFinder.exe` uses the adjacent `data` folder for indexes, preferences, image caches, and WebView2 user data. Existing `portable.json` markers remain supported. Both frontends run as an ordinary user. The first client asks for confirmation before elevating the backend separately. Shared file locks are released when a client exits, including after a crash. On a normal exit, the last client waits for the backend to release the index. See the [portable guide](portable.en.md) for usage and dependencies.

Focused regression commands: `cargo test -p stashfinder-windows --test portable --locked`, `cargo test -p stashfinder-service --test portable --locked`, `cargo test -p stashfinder-desktop runtime --locked`, and `cargo test -p stashfinder-desktop --test single_executable --locked`. The service integration test creates empty registrations in a temporary directory without registering or scanning data disks. Actual UAC, tray behavior, and directory relocation need separate machine verification.

### Portable reliability and soak testing

In a fresh PowerShell session at the repository root, point the test at a verified, extracted portable executable. It copies the program into a private temporary directory and writes only synthetic records. The first run opens and dismisses the test process's maintenance dialogs while checking backup, migration, restore, damaged backups and rollback. The default stress test runs 1,000 rounds. The last two lines start a separate 24-hour run.

```powershell
$env:STASHFINDER_TEST_PORTABLE = (Resolve-Path '<extracted-folder>\StashFinder.exe').Path
cargo test --locked -p stashfinder-desktop --test single_executable -- --include-ignored --nocapture --test-threads=1
$env:STASHFINDER_SOAK_SECONDS = '86400'
cargo test --locked -p stashfinder-desktop --test single_executable portable_stability -- --ignored --nocapture 2>&1 | Tee-Object -FilePath portable-soak.log
```

The test terminates its own backend, moves the task database aside, checks that the program refuses to recreate it, then restores the file and restarts. Expect one “目录库不完整” (incomplete library) message at this point. Each round checks the count of 10,000 offline results, the file name at a specific offset and the validation flag, then releases the search results. Timed runs pause for about two seconds between rounds, toggle the partition's pause state every 100 rounds and emit JSON each minute with cumulative CPU time, memory, handles, index size, task WAL size and local cache directory size. Review the exit status, sample intervals and resource trends. Record any gaps due to sleep separately. This workload does not generate thumbnails or measure incremental indexing on live disks.

Run `cargo test --locked -p stashfinder-store --lib incremental_commit` to check SQLite storage exhaustion, process exits immediately before and after commit, and consistency of the cursor, paths and pending metadata after reopening. The test limits pages in a temporary database without filling the physical disk.
