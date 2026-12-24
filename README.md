# StashFinder

简体中文 · [English](README.en.md)

StashFinder 是一个 Windows 硬盘目录工具。比如，你记得存过一段录像，却忘了它在哪块移动硬盘里。只要给那块盘建过索引，就可以先搜到分区和路径，等要打开文件时再接上硬盘。

## 下载 v0.1.0-beta.2 预发布版

[下载 Windows x64 便携版 ZIP](https://github.com/LanceLRQ/StashFinder/releases/download/v0.1.0-beta.2/StashFinder-0.1.0-beta.2-windows-x64-portable.zip) · [SHA-256 校验文件](https://github.com/LanceLRQ/StashFinder/releases/download/v0.1.0-beta.2/StashFinder-0.1.0-beta.2-windows-x64-portable.zip.sha256) · [中英文更新说明](https://github.com/LanceLRQ/StashFinder/releases/tag/v0.1.0-beta.2)

适用于 Windows 10/11 x64。本次只提供便携版，程序尚未签名，仍在验证全新系统上的兼容性。解压前可在 PowerShell 中运行 `Get-FileHash .\StashFinder-0.1.0-beta.2-windows-x64-portable.zip -Algorithm SHA256`，与校验文件的第一列比对。

**从旧便携版升级**时，请先备份并保留旧目录。从托盘退出旧版，关闭所有快速搜索窗口，将新版解压到新目录，再将原来的整个 `data/` 复制过去。使用外部目录库时还要保留外部索引目录。[便携版使用说明](docs/portable.md)

## 这一版有哪些变化

- **原生工作区**将概览、浏览、搜索和任务放在同一个窗口。可选择在启动时恢复浏览标签和位置，默认关闭。列表在后台更新时尽量保留选中项和滚动位置。
- **搜索**可在全部已登记分区、单个分区和当前目录间切换。文件类型筛选器支持自定义表达式和宏。
- **目录库**支持在线备份、恢复、迁移和回退。切换前停止写入，保留原库。备份未加密，包含文件名、路径和设置，不含原文件或缩略图。[目录库操作说明](docs/development.md#目录库备份恢复和迁移)
- **索引更新**修复了持续写入时重建可能无法完成的问题。增量更新失败后会逐步延长重试间隔，并复用未变化的索引数据。
- **缩略图**分为临时浏览缓存和长期离线库。长期保存默认关闭，可在「工具 → 设置 → 图片缓存」设置上限、清理或整理。设置上限不会预占磁盘。

## 开始使用

1. 将 ZIP 完整解压到可写目录，以普通权限双击 `StashFinder.exe`。选择「启动索引后台」并确认 Windows 管理员授权。主窗口保持普通权限。
2. 进入「概览 → 登记分区…」，选择要管理的分区，保留「登记后自动建立索引」。建库后双击分区即可浏览，也可以在概览输入关键词，按 Enter 搜索。
3. 双击 `QuickSearch.cmd` 可以独立搜索。两个入口共用同一目录库，默认保存在程序旁的 `data/` 中。

Ctrl+T 新建浏览标签，Ctrl+Shift+F 新建搜索标签，Ctrl+Tab 切换标签。从「目录库 → 索引任务」查看索引进度和历史，Ctrl+P 打开设置弹层。需要使用网页工作区时，运行 `StashFinder.exe --web-ui`。网页入口使用系统 WebView2 Runtime。

## 搜索和浏览

运行 `StashFinder.exe --browse`，或在快速搜索中选择「浏览 → 已登记分区」，可以按文件夹浏览已保存的索引。离线分区也能浏览，按 Backspace 返回上一级，Ctrl+F 切回搜索。

在快速搜索中选择「浏览 → 索引任务」，或运行 `StashFinder.exe --tasks`，可以查看任务阶段和错误原因。选中排队、执行中或等待接入的任务可以取消，这会暂停该分区的自动更新。分区在线并就绪后，可重试失败、中断或已取消的任务。

运行 `StashFinder.exe --quick-search` 可以在主界面关闭时搜索已登记分区。在结果列表中按 Enter 或双击可打开在线项目，Ctrl+Shift+C 可复制在线或离线记录的路径。

搜索默认包含在线和离线的已登记分区。在独立标签页里浏览目录或查看搜索结果，可以切回之前的位置。离线时看到的是上次保存的文件名、路径、大小和时间，已有的缩略图也能查看。打开或操作源文件需要接上源盘。格式化前的旧目录保留为历史记录，可在搜索范围中选查。

- 按名称或路径找文件，或按类型、大小、日期筛选。例如 `*.mkv size:>=1GiB` 查找至少 1 GiB 的 MKV 文件。常用条件可以存为筛选预设，整条搜索也可以加入书签。[搜索语法与示例](docs/search.md)
- 在筛选后的全部结果里找同名、同大小的重复候选。候选按元数据分组，是否是同一份内容需要另行确认。
- 在在线列表中可复制、剪切粘贴、改名或删除，也可以把文件拖到资源管理器进行复制。[文件操作和快捷键](docs/file-operations.md)

## 索引和缩略图

索引只扫描已登记的分区，以只读方式收集文件和目录的元数据。搜索直接读取索引。NTFS 有可用的 USN 日志时会用它增量更新。缺少日志时可选择目录扫描，创建日志需要单独确认。exFAT 和 FAT32 使用目录扫描与变化监控，重新接入时会校验已有记录。

在分区或文件夹上选择「分析文件…」，可以提前生成缩略图。进度和处理总数在「工具 → 分析与缩略图进度…」中查看。对于在线且有连续 USN 日志索引的 NTFS 分区，也可以用这个入口识别 `.ts`、`.dat` 等文件是否含有视频轨道。这项功能需要 `PATH` 中有支持 `fd:` 的 `ffprobe.exe`。识别结果可用于离线的「视频」筛选。[文件分析与缩略图缓存](docs/system-visuals.md)

## 开发

后台使用 Rust，原生界面使用 Rust 与 Win32，索引保存在本地 SQLite 数据库中。网页工作区使用 Tauri 2、React 和 TypeScript。按[开发指南](docs/development.md)准备环境，在仓库根目录运行以下命令。

```powershell
pnpm install --frozen-lockfile
pnpm check
pnpm package
```

便携包和校验文件生成在 `.local/packages/`。运行 `pnpm dev` 启动网页开发环境。[查询性能基线](docs/query-performance.md)

## 许可

[MIT](LICENSE) · [第三方依赖说明](docs/third-party.md)
