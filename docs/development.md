# 开发与验证

简体中文 | [English](development.en.md)

本工程提供正式桌面外壳、分区登记、NTFS 自动索引与增量更新、任务管理和离线文件搜索。默认自动更新已登记分区，未登记分区不扫描；没有 USN 日志时等待用户选择扫描方式或单独授权创建。“索引设置”仍可手动校验。M0 文件桥接验证入口仅在前端开发构建中显示，与真实搜索结果分开。

NTFS 卷身份查询需要只读访问句柄，不能使用仅用于设备属性的零访问句柄。VHD 实机验收包含这一查询；自动检查不能替代实机流程。

## 环境与构建

- Windows x64；目标 Windows 10/11。开发机成功不等于两个系统均已验收。
- Rust 1.94.0（`rust-toolchain.toml` 固定，包含 rustfmt/Clippy）。
- Node.js 22.22.2、24.15.0 或同一主版本的更新版本，也可使用 Node.js 26 及以上。pnpm 12.19.0 由根目录 `package.json` 固定。
- MSVC C++ 构建工具、Windows SDK 和 WebView2，见 [Tauri 官方前置条件](https://v2.tauri.app/start/prerequisites/)。
- `Cargo.lock` 和 `pnpm-lock.yaml` 必须保留，首次依赖下载需要网络。pnpm 管理前端依赖，Cargo 管理 Rust 依赖。

在仓库根目录执行：

```powershell
pnpm install --frozen-lockfile
pnpm check
```

统一检查包含 Rust 格式、Clippy（warning 视为失败）、测试与构建，以及前端 Prettier、TypeScript、组件测试和 Vite 构建。运行前关闭验证窗口和前台后台进程，避免 Windows 锁定待构建程序。生成物放在 `target/`、`ui/dist/`，不入库。

可用内存较少时，先在当前终端执行 `$env:CARGO_BUILD_JOBS = '1'`，再运行检查。首次全量编译 Windows/Tauri 依赖的内存需求较高，单任务编译可降低并行内存占用。

## 运行验证窗口

在仓库根目录以普通权限启动开发界面及后台：

```powershell
pnpm dev
```

启动器先清理本仓库中原启动进程已退出的开发后台，再等待新后台握手（最多约 60 秒）并运行 Tauri。开发目录为 `.local/dev-assets`。若默认验证管道上已有兼容后台，则复用连接。退出时只停止本次启动的后台。可用 `pnpm dev:cleanup` 单独清理残留开发后台。需要独立调试时，可以分别运行 `cargo run -p stashfinder-service -- --foreground --data-dir "$PWD\.local\dev-assets"` 和 `pnpm --dir ui run tauri dev`。

启动进入固定在最左侧的概览标签。双击分区打开目录浏览。选中分区后，点击「更多详情」可查看分区 ID、容量采样和索引时间。从「工具 → 设置…」或按 Ctrl+P 打开设置弹层。多个搜索标签在同一桌面窗口内独立运行。在「目录库 → 索引任务」查看手动索引的进度和历史。自动索引仅在失败、中断或需要确认时出现在任务列表。概览右栏保留分区详情和索引状态。取消按任务 ID 定位，取消后分区暂停，需显式继续更新。普通用户前台模式可能无权读取物理磁盘布局，界面应明确显示不可访问；完整设备验收需使用下述 LocalSystem 服务。「帮助 → 关于与诊断」可检查实际应用版本、后台模式和连接状态。命名管道限定配置账户、SYSTEM 和管理员，拒绝远程连接；IPC 不接受数据库路径或任意执行命令。

### Win32 主界面

发行包默认打开原生工作区。原生开发时，用独立终端启动开发后台，再运行 `cargo run --locked -p stashfinder-desktop -- --native-ui`。`pnpm dev` 用于网页工作区开发。发行版用 `StashFinder.exe --web-ui` 打开同版本网页工作区。

使用专用目录库验证多标签、设置弹层、登记和建索引、浏览树与历史、文件预览与操作、筛选预设、书签及 CSV 导出。交互烟测运行 `cargo test --locked -p stashfinder-desktop --test native_desktop -- --ignored --test-threads=1`。验证原生窗口无 WebView2 子进程、三种发行模式连接的后台以及真实资源管理器交互。

### Win32 快速搜索

两种安装模式都有开始菜单入口「StashFinder 快速搜索」，目标为 `StashFinder.exe --quick-search`。默认模式下，首个窗口经确认后启动后台，主界面和快速搜索共享它，最后一个使用者退出时后台停止。选择 Windows 服务后，首次查询会按需启动服务并核对模式和进程 ID，关闭窗口后服务继续运行。切换模式、升级或卸载前请退出主程序和快速搜索。

在便携目录运行 `StashFinder.exe --quick-search` 或双击 `QuickSearch.cmd`，即可独立搜索该目录的 `data/index`。主界面和搜索窗口复用一个后台。最后一个使用它的程序退出后，后台释放索引。

开发环境在仓库根目录以普通权限启动后台和快速搜索窗口：

```powershell
pnpm dev:native
```

开发构建默认连接 `\\.\pipe\StashFinder.M0`。启动器可以复用已运行的开发后台。要连接已有的隔离后台，运行 `target/release/stashfinder-native-search.exe --pipe '\\.\pipe\StashFinder.名称'`。安装版使用 `\\.\pipe\StashFinder.Installed`。窗口和后台须使用同一协议版本。快速搜索使用 Windows 系统控件。

在快速搜索的「浏览 → 已登记分区」或通过 `StashFinder.exe --browse` 进入原生只读目录浏览。用 Enter 或双击进入分区和子目录，Backspace 返回上级。连接状态取自最近读取的分区列表。翻页使用同一代索引和修订号，索引变化会提示刷新。F5 重新读取当前目录；索引重建后会返回分区根目录。Ctrl+F 回到原查询。

在结果列表用 Enter 或双击打开单个在线文件或目录，Ctrl+Shift+C 按列表顺序复制所选路径。「文件」菜单也提供这两个动作。离线路径使用登记分区名称和卷内路径，打开在线项目时会重新核验文件身份。

输入关键词实时搜索，Enter 立即提交或重试。点击名称、卷内路径、分区或大小列可对全部结果排序。Ctrl／Shift 可跨页选择，聚焦结果列表时 Ctrl+A 全选。拖到资源管理器执行复制，最多 10,000 项。“查询时状态”显示搜索时的分区连接状态，实际拖出会重新核对分区和文件身份。后台重启后，拖动旧结果会清空已过期的列表并提示重新搜索。在搜索框按 Enter，即可重新选择并拖出。

在交互式 Windows 桌面执行 `cargo test -p stashfinder-native-search --locked -- --ignored --test-threads=1` 可单独验证断开后台时的提示，以及窗口处理 DPI 变化后的控件尺寸。

验收原生索引任务时，保持管理主界面关闭，在专用测试分区建立索引，再从「浏览 → 索引任务」或 `StashFinder.exe --tasks` 打开列表。观察执行阶段，选中任务后取消，核对任务状态和分区暂停状态。重试后应出现新的执行记录，完成后可搜索测试文件。两个窗口同时打开时，刷新或列表重新排序应保留选中的任务 ID。后台断开时应提示读取失败并禁用操作，连接恢复后可继续使用。

## 可选的 Windows 安装包

本轮 Beta 仅构建和分发[便携版](#便携构建)。安装版脚本保留供单独验证，手动运行 `pnpm package:installer` 才会生成 `target/release/bundle/nsis/` 下的 NSIS 包。

安装时保留默认的 `Program Files\StashFinder` 位置。首次安装默认由桌面管理后台。打开应用时可选择“启动索引后台”或“稍后启动”。启动时按 Windows 提示确认 UAC，退出最后一个使用后台的窗口程序后，后台停止。勾选安装 Windows 服务后，安装器会注册并启动自动运行的 `StashFinder` 服务，关闭界面后服务继续运行。服务停止时，打开界面或在“关于与诊断”重新连接会尝试启动。两种模式下界面都以普通权限运行，共用受保护的 `%ProgramData%\StashFinder` 和原安装账户。

退出主程序和快速搜索后，重新运行安装包可切换模式。安装器记住上次选择。静默安装用 `/S /SERVICE` 或 `/S /NOSERVICE` 显式指定，单独使用 `/S` 沿用已保存的选择。从多 EXE 的服务版升级时，检查服务的可执行文件已从 `stashfinder-service.exe` 切换为 `StashFinder.exe`，原账户仍能搜索原先登记的分区。卸载移除服务注册并保留索引目录。

## 桌面界面与设置验收

- 从概览输入关键词并按 Enter 新建搜索标签。打开两个搜索标签，分别修改筛选和排序、滚动到不同位置，来回切换确认各页状态保持。完整结果按视口分页加载，零结果提示位于结果区中央。
- “登记分区”打开独立弹窗，关闭不改变概览的连接筛选。登记期间的设备提示显示在概览底栏。服务断开时保留已显示资产并报错，不把它们全部改成离线。
- 「设置 → 常用」支持默认路径匹配和默认筛选。路径匹配用于下次打开的搜索页，默认筛选也应用于目录浏览列表。验证确定后保存、取消后丢弃草稿，以及重启后恢复。缓存维护和同步策略在各自分类提交。
- 「启动时恢复上次的浏览标签和位置」默认关闭。开启后，完全退出再打开，核对同一目录库的浏览标签和目录。搜索页和搜索词不参与恢复。测试关闭一个失效标签后能继续浏览其余位置，并用「查看 → 恢复默认分栏和列布局」重置布局。
- 选择「稍后启动」后隐藏状态栏，确认搜索结果区仍能启动后台。检查离线分区的上次挂载、剩余比例和容量采样时间。最近增量和完整扫描时间分别从成功任务记录，旧库没有记录时显示未知。
- 从「帮助 → 快捷键」核对实际绑定。验收 Alt 助记键、方向键进入和退出子菜单、Ctrl+P 开关设置及焦点恢复。Ctrl+Q 或「文件 → 退出」调用原生退出流程。
- 偏好保存在 Tauri `app_config_dir` 的 `preferences.json`（Windows 通常为 `%APPDATA%\io.github.lancelrq.stashfinder\preferences.json`），与服务索引库分开。写入采用同目录临时文件替换，保存失败保留原配置并显示错误；不会更改系统启动项。
- 配置格式损坏或版本不匹配时明确报错。备份后移走该配置并重启可恢复默认设置；不要修改索引库来重置界面。
- 服务未启动时仍可进入设置并修改界面偏好；在“关于与诊断”重新连接，不把读取失败显示成已连接。
- 验证初始 1280×800、最小 1000×650 窗口及 Windows 100%／125%／150%／200% 缩放。自动组件测试不能替代原生窗口和真实后台验证。

## 目录浏览与标签页验收

- 从概览点击分区名称，或在文件页选择已登记分区。目录树按需读取本地索引，离线时同样可展开；双击文件夹或按 Enter 进入，面包屑和 Alt+↑ 返回上级。
- 用“+”或 Ctrl+T 新建浏览标签页，Ctrl+Tab 切换，Ctrl+W 关闭。每页保留位置、滚动和多选；Ctrl/Shift 点击与方向键选择，Ctrl+A 选择整个目录的直接子项。改分区名或盘符不改变目录定位。
- 在浏览页输入查询或从概览搜索，每次打开新搜索标签。也可使用“文件 → 新建搜索标签页”或 Ctrl+Shift+F。Ctrl+F 聚焦当前搜索框。关闭搜索标签后，若来源标签仍在，则返回来源标签。搜索结果右键“在新标签页浏览所在目录”通过文件系统与目录 ID 定位，不依赖源盘在线。
- 顶部“查看”菜单和文件页“视图”控制目录树、属性预览和面包屑。目录与预览窗格可从底部角落拖动调宽。预览只展示索引元数据，未知值明确显示未知，不读取文件内容。标签页和窗格状态保留在当前窗口会话。
- 目录每页最多 100 项，常规页按 16 KiB 分批。超出预算的单条长路径单独返回，目录父项共用的路径前缀只传一次。“加载更多”读取后续页面；搜索定位目标若在后续页，需继续加载查看。F5 刷新当前目录，索引版本变化后拒绝追加旧页并提示刷新；读取失败保留已显示结果，不能把错误显示成空目录。目录被确认删除时回退到最近可用祖先并清空选择。
- 用同一构建的普通权限 GUI 与后台验证在线和离线分区：展开多级目录、两个浏览页交替选中和滚动、进入搜索再返回、从结果定位父目录、折叠窗格。自动测试与受控浏览器数据不能替代此项真实 IPC 验收。

## 正式文件操作验收

快捷键、可用状态与限制见 [文件操作](file-operations.md)。桌面以普通权限执行，服务的选择接口只读；协议 7 增加分批选择，分区库版本 4 独立保存扫描得到的原生身份。旧扫描库更新身份前仍可搜索，但不能据旧路径直接操作文件。

构建后先获取普通 GUI 用户的 SID，再在管理员 PowerShell 中执行以下命令，目录必须全新，且严格限定为可丢弃测试盘：

```powershell
target/debug/stashfinder-service.exe --sid
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-REPLACE-WITH-USER-SID' -FileOperationsVhdDirectory 'D:\tmp\StashFinder-M6-new-directory' -HoldSeconds 1800
```

该流程复用临时 LocalSystem 服务，在新建的 1 GiB VHD 中建立 NTFS/exFAT/FAT32 三个分区和独立样本，不创建 USN 日志。只登记测试分区，生成普通文件、中文文件、目录、空目录、长路径及冲突样本。`verification.json` 的 `ready` 为 true 后，普通权限 GUI 才开始交互检查。等待期间可创建测试目录下的 `stop-gui` 标记提前结束；脚本卸载自己的 VHD，外层停止移除临时服务，保留镜像、独立数据目录和证据。失败时先检查报告，不复用资料盘。`-FileOperationsPhase Resume` 仅用于已生成且卷标仍匹配的该组测试分区，需新的空测试目录库。

逐项核对：完整多选及同目录原生菜单；复制／拖出到 Explorer 与逐文件内容、源保留；应用和 Explorer 间双向剪切粘贴、跨卷和外部实体来源；冲突、取消和部分结果；F2 与仅大小写改名；Delete 回收后仅还原测试项；Shift+Delete 默认取消和明确确认；离线与身份变更拒绝、盘符变化与后台重启；输入框／IME 与关闭时的执行提示。不要清空整个回收站，不用“目标接受”代替目标文件检查。长路径要分别验证“长源文件复制到短目标”和“深层目录保留层级复制”，后者可能触发 Windows 限制。

另有默认忽略的真实 IPC／原生接口检查。仅在已授权并就绪的上述专用 VHD 上运行；它会生成自己的样本，验证三种文件系统的身份、批量跨卷复制、移动、大小写改名反馈及永久删除，不代替 GUI 验收：

```powershell
$env:SF_M6_MANIFEST = 'D:\tmp\StashFinder-M6-new-directory\verification.json'
cargo test -p stashfinder-service --test file_operations_real registered_three --locked -- --ignored --nocapture
Remove-Item Env:SF_M6_MANIFEST
```

三分区测试后台和 VHD 就绪后，可在管理员 PowerShell 中复验快速重挂的监控恢复。下面的命令仅复用该清单对应的已授权测试盘，不安装或重启服务，不创建日志；会短暂以只读方式重挂，再恢复读写，并仅对新生成的样本执行新建、改名和删除。每一步必须在 45 秒内自动反映到索引，且服务 PID 和登记身份保持不变：

```powershell
.\scripts\verify-scan-remount.ps1 -Manifest 'D:\tmp\StashFinder-M6-new-directory\verification.json'
```

结果保存为测试目录下的 `remount-verification.json`；清理仍由原验证后台包装器负责。该验证不替代真实 USB 硬件异常拔出验收。

`file_operations_real` 中的 `registered_failures` 用例默认忽略，只能在同一已授权测试环境中显式运行。它检查取消、改名冲突、文件占用、路径替换和实际部分复制；遇“文件正在使用”对话框时需要选择取消，因此不能无人值守运行全部 ignored 用例。

## 分区登记验收

- 保持管理主界面关闭，从空目录库启动 `StashFinder.exe --browse`。点击「登记分区…」，确认初始没有选中分区，并核对测试盘的卷名和挂载点。分别验证自动建立索引、取消勾选后手动建立，以及 NTFS 缺少日志时的「仅扫描建索引」。在状态栏看到索引发布后按 Ctrl+F，搜索盘内已知文件。再次打开登记列表，应能看到已登记状态。
- 在概览点击“登记分区”，选择需要管理的分区。“登记后自动建立索引”默认勾选，登记成功后排入首建任务。取消勾选后，可在分区详情通过“索引设置”手动开始。NTFS 缺少 USN 日志时，仍需选择索引方式，创建日志需单独授权。
- 已登记分区按物理盘分组，显示当前挂载点、文件系统、容量及采集时间。改名只改变软件内名称，不修改卷标。
- 后台约每 5 秒检查设备，在线 NTFS 约每 2 秒检查变化；设备响应与正在执行的任务会影响延迟。离线容量是历史快照；未获取到的值显示未知。
- 身份冲突、证据不足和库异常会显示原因，不自动关联不确定设备。缺少稳定身份（例如 MBR 分区未能读取设备序列号）时，只能明确确认后保存登记，无法建立索引。检查连接方式并刷新设备，身份可识别后可另行登记，新库与原记录独立。旧版遗留的此类首建任务会停止等待并显示失败原因。格式化后旧记录保留为历史，新文件系统需再次登记；手动移除历史入口尚未提供。
- 退出、重开界面和服务，登记 ID、名称及历史容量应保留。ready 子库丢失/损坏不会被空库替换，其他分区仍可用。

开发模式必须显式指定绝对数据目录。SCM 模式默认 `%ProgramData%\StashFinder`，需预先创建；目录必须直接位于 ProgramData 下、禁用根目录 ACL 继承，仅允许 SYSTEM 和 Administrators 完全控制并向子项继承，不能包含重解析点。GUI 通过服务读取数据，不直接打开数据库。下面的验证脚本会创建独立的受保护目录。

`catalog.sqlite` 保存登记，`volumes/<filesystem-id>.sqlite` 保存独立文件系统数据，`tasks.sqlite` 保存任务、自动更新策略和暂停状态。SQLite 使用 WAL/FULL，不能只复制活动的主数据库文件作为备份。协议版本以 `scripts/protocol-version.ps1` 和发行包 `manifest.json` 的 `protocol` 为准，单帧上限为 2 MiB。资产、任务、目录条目和搜索结果分页读取。请同时更新界面和服务。旧分区库经归属核验后事务迁移，归属不符的库不会被迁移。

## 目录库备份、恢复和迁移

在安装版或便携版的原生主窗口打开「目录库」。用「当前位置」查看当前索引路径。请保留默认数据目录，后台仍在此保存位置记录和独占锁。安装版维护受保护的目录库时会请求管理员授权。

1. **备份目录库**。选择可信的存放位置，程序自动新建备份文件夹。后台可以继续运行。备份固定登记集合，依次保存各库已提交的 SQLite 快照，每个快照有独立时间。备份包含当前和历史分区、别名、容量、任务与同步策略、分类、筛选预设和搜索书签。备份未加密，包含文件名和路径，不含原文件及图片缓存。请保留完整文件夹及其中的 `manifest.json`。
2. **从备份恢复**。先选备份文件夹，再选本地固定磁盘上的父目录。程序将数据写入新目录，核对清单、大小、SHA-256、数据库版本与完整性、分区归属和设置后才切换。只使用可信来源的备份。恢复后会重新探测设备，未完成任务标记为中断，创建日志仍须单独授权。
3. **迁移目录库**。选择本地固定磁盘上的父目录，程序创建独立子目录，复制并校验当前库。移动硬盘和 USB 盘可存放备份，不可作为新库位置。
4. **回退到上次位置**。切回上一个目录库和对应的设置。两个位置独立保留，较新的更改不会合并。回退只在最近两个位置之间切换。

恢复、迁移和回退前先退出快速搜索。确认后主窗口退出，维护进程等后台停止写入。原先运行的 Windows 服务会尝试重新启动。完成后重新打开主窗口，核对位置、登记、书签和离线搜索。如果新盘不可用，可退出所有窗口后运行 `StashFinder.exe --library-rollback`，也可以用 `StashFinder.exe --library-restore` 从备份恢复。

验收时使用独立测试目录。在线备份后改名，恢复并核对旧名称，再回退核对新名称。移走测试备份中的一个分区库，确认恢复失败且活动位置不变。分别在桌面托管和 Windows 服务模式核对停写、重启及访问权限。

## 自动更新验收

- “设置 → 索引与同步”默认开启自动更新。关闭须确认，已在执行的任务继续；手动索引仍可使用。设置保存失败保留原策略。
- 重连验证身份与日志范围，正常时从已保存游标增量回放。分区在线且身份已确认、自动更新开启、现有 USN 日志已无法从保存的游标续读时，后台只重建该分区。旧活动代次可搜索，构建成功后切换。关闭自动更新后，手动增量遇到失效游标仍需确认重建。创建或扩容 USN 日志需单独授权。一次变更页读取失败不推进该页游标，也不能据此推断删除。
- 后台按物理盘把已登记分区分给两个索引工作线程。同一硬盘的分区串行处理，最多两块硬盘同时工作。空日志检查不创建任务或重载缓存。自动更新失败后，依次等待 5 秒、25 秒、125 秒再检查，后续每次等待 5 分钟，成功后重置。暂停、关闭自动更新或分区身份未确认时不会自动重试。例行自动增量更新和扫描成功后清除执行记录。其他已结束任务合计保留最近 30 条，每个分区另保留最新未解决问题。搜索和目录按索引版本刷新。
- 用 `cargo test --locked -p stashfinder-service --test supervisor automatic_sync_recovers_after_three_failures -- --ignored` 验证真实重试间隔。测试在临时库中连续三次阻止游标提交，检查暂停和恢复，解除故障后等待自动同步，约需 3 分钟。
- 普通搜索与查重由不同的工作线程处理。后台通过命名管道识别发起搜索的进程，在确认进程退出后回收遗留快照。无法确认进程状态时保留快照。用 `cargo test --locked -p stashfinder-service --test supervisor --test pipe` 验证跨盘调度及客户端退出回收。性能实测见[查询性能基线](query-performance.md)。
- 暂停会停止当前任务后续批次，保留已提交数据；增量恢复从游标继续，全量构建恢复时重新开始。服务停止或设备拔出可能先等当前系统调用返回。
- 在管理员终端执行以下命令前，明确授权脚本创建、重建日志、格式化和修改这块新建测试 VHD；脚本拒绝已有目录，结束后卸载测试盘并移除临时服务，保留报告和测试数据。

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-your-normal-user-SID' -SyncVhdDirectory 'D:\tmp\StashFinder-M3-new-directory' -HoldSeconds 600
```

脚本覆盖自动建库、目录改名与硬链接、增量删除、策略与暂停、SCM 重启、重挂换盘符、日志重建及格式化历史。报告为 `.local/sync-verification.json`。VHD 不替代 USB 硬件异常拔出和系统休眠测试。

无开发服务器的构建与启动：

```powershell
pnpm --dir ui run tauri build --debug --no-bundle -- -- --locked
& .\target\debug\stashfinder-desktop.exe
```

## NTFS 索引与离线搜索

1. 登记一个可访问的 NTFS 分区。有日志时，“索引设置”默认使用已有 USN 日志。检测到没有日志后，可在概览右栏点击“索引设置”选择索引方式，默认选中“基础扫描”。
2. “基础扫描”不创建日志，开始扫描前建立监控；扫描期间变化会触发重新校验，显示“扫描快照”。“创建 USN 日志并索引”需要单独勾选授权；新日志最大 32 MiB、分配增量 8 MiB，已有日志保持原配置。
3. 建库依次显示 NTFS 记录读取、元数据读取及扫描期变更补齐。可取消。失败或取消保留旧活动索引；首次失败时，能读取的部分数据标为“未完成记录”。读取错误不会被视为文件删除。
4. 进入“文件搜索”。默认不区分大小写并包含路径，`aaa` 可命中 `aaa\bbb.exe`，`aaa bbb` 要求两词都出现且不限制词序，`"aaa bbb"` 匹配连续文本。可切换仅文件名和分区范围。盘符条件仅匹配当前在线挂载。
5. 卸载测试盘并刷新设备，再搜索或重启服务。结果应保留分区名、卷内路径、索引时间与离线状态。在线也只表示分区当前状态，不保证快照中的文件尚未变化。

搜索返回完整计数、全局排序与有界批量页，支持类型、正则和元数据查重，语法见搜索帮助；真实结果的操作见文件操作帮助。重解析点只记录节点，不遍历目标；硬链接保存多个路径。文件内容不读取。大规模搜索缓存与无命中查询仍需后续性能优化。

完整重建通过校验后，分区库在同一事务内切换活动索引并回收更早的代次。失败时保留活动索引和最近一次失败记录。历史文件系统使用独立库，已打开的搜索快照仍可翻页。SQLite 会复用释放的页，现有数据库文件不一定立即缩小。

需完整实机验证时，在管理员 PowerShell 中运行以下命令。该命令明确授权在**新建的可丢弃测试 VHD** 内创建日志、生成、改名和删除样本：

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-填入普通账户SID' -IndexVhdDirectory 'D:\tmp\StashFinder-M2-全新目录' -HoldSeconds 600
```

脚本只接受不存在的目录，创建 512 MiB VHDX 和 NTFS 测试分区，用独立目录枚举对照中文、零字节、硬链接、长路径、重解析点及元数据，再验证扫描期改名/写入/删除、取消、卸载和 SCM 重启搜索。报告为 `.local/index-verification.json`，包含本次样本规模、建库耗时、无命中查询耗时与服务工作集；这些小规模调试构建测量不能代表百万/千万文件性能。成功后的等待期用于普通权限 GUI 验收，测试盘此时已离线。结束或失败均卸载并清理临时服务，镜像和受保护数据保留。

## 扫描模式与容量验收

exFAT/FAT32 登记后自动扫描。无日志 NTFS 在“索引设置”选择基础扫描；选择持久化，服务重启后仍不创建日志。NTFS 的扫描保留文件引用与硬链接关系；exFAT/FAT32 使用当前文件系统实例内的相对路径标识，不把改名前后路径当成稳定文件 ID。

在线监控使用 [FindFirstChangeNotificationW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-findfirstchangenotificationw) 合并变化后重新遍历元数据；它不提供持久增量日志。空闲时不重复建库，每 15 分钟进行兜底校验；重连、恢复自动更新及服务重启重新校验。读取失败或监控失效不发布新代次、不确认删除，旧索引继续可查；首建失败的已保存记录明确为部分结果。持续变化会有限重试，失败原因在概览右栏展示。扫描模式会重新读取整个已登记分区。重建期间需要容纳活动索引、新代次和事务日志的空间。

分区显示总量、已用、剩余和剩余比例；容量采集失败仍保留原快照和时间，并单独标记失败，不把在线分区误报为离线，也不阻止健康索引更新。物理容量仍单独显示，未分配空间不算分区剩余。

以下管理员验收仅操作指定新建 VHD：创建 1 GiB 镜像和三个 256 MiB NTFS/exFAT/FAT32 分区，测试中文、零字节、长路径、在线变更、SCM 重启、卸载重挂与离线容量；不创建 USN 日志。

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-your-normal-user-SID' -ScanVhdDirectory 'D:\tmp\StashFinder-M4-new-directory' -HoldSeconds 600
```

报告为 `.local/scans-verification.json`。等待期可用普通权限窗口验证三种分区；在测试目录创建 `show-offline` 文件可切换为离线界面验收，创建 `stop-gui` 文件可提前结束等待。脚本结束后卸载镜像并移除临时服务，测试文件与目录库保留；这不替代真实 USB 异常断开、休眠和大规模性能验收。

## 文件桥接验收

先进入“开发验证”。以下操作只用于可丢弃样本。

1. 点击“准备验证样本”，默认生成两个文件、一个含文件的目录及一个超过 260 字符路径的文件。它们位于本机应用数据目录 `io.github.lancelrq.stashfinder/m0-samples/`，路径在窗口中显示，退出后保留。
2. 点击第一行，按住 Shift 点击第三行（Ctrl 可逐项选择，Ctrl+A 全选）。按 Ctrl+C 或右键“复制”，到一个空的测试目录粘贴。核对文件内容和目录内文件，并确认源仍存在。方向键可选择条目，Esc 取消选择。
3. 在另一个空目录，按住已选中的文件行，直接拖到资源管理器后松开。应保留整组选中项且只提供复制效果；拖动期间按 Esc 应取消。先测试单个 `second.txt`，再测试多文件和目录。
4. 单独验证长路径样本，记录源路径长度、系统版本、目标是否接受及提示。Shell 版本或目标应用的限制必须报告，不能把它当成成功或静默忽略。
5. 删除一个生成的样本，再尝试操作，应显示不可用错误。这里只能删除本次生成样本，不能用真实用户资料测试。

文件桥接使用 Unicode `CF_HDROP` 绝对路径列表及 `Preferred DropEffect=COPY`。自动测试核对路径、用 Windows `IFileOperation` 将四类样本实际复制到临时目录，并检查目标内容和源文件。这不能替代资源管理器端到端验收。现阶段 GUI 只接受后台生成的样本 ID，不接收任意文件路径。生产版的分区身份重核验留待实际登记模型实现。

接口依据：[Shell 文件传输格式](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard)、[IFileOperation::CopyItems](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-copyitems)。全局结果可跨目录，不能直接套用有扁平条目限制的 [BHID_DataObject](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitemarray-bindtohandler)。

从打包应用启动开发程序时，AppData 可能被重定向到启动器的 `Packages/.../LocalCache`，导致外部资源管理器无法访问程序看到的逻辑路径；这是已实测的验证环境限制。参见 [Windows 打包应用的文件系统行为](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes)。应从普通终端启动验收，或设置 `STASHFINDER_M0_SAMPLE_ROOT` 为已经准备好的外部 M0 样本目录（如 `D:\tmp` 下的独立目录）。窗口只读取这组固定样本，不覆盖内容；缺少文件或类型不符会报错。这不是任意目录登记或扫描功能。

```powershell
$env:STASHFINDER_M0_SAMPLE_ROOT = 'D:\tmp\已准备的M0样本目录'
& .\target\debug\stashfinder-desktop.exe
```

剪贴板跨进程测试需要显式执行 `cargo test -p stashfinder-windows --test clipboard -- --ignored`，会替换系统剪贴板，不能与手工验收并行。同一执行环境中的测试不能替代外部资源管理器验收。

### 扩展操作验证（仅限可丢弃样本）

右键菜单另提供剪切、重命名、移入回收站、永久删除和刷新。此处验证 Windows 桥接能力，不代表正式版文件操作范围已经扩大。

- `Ctrl+X`：发布 `Preferred DropEffect=MOVE`，此时源文件仍在。到资源管理器的空目录粘贴，核对内容及源路径消失，再回窗口按 `F5`；不能仅凭“已剪切”消息判定移动成功。
- `F2`：单项重命名，输入完整名称（含扩展名）；拒绝路径、非法名称和已有目标。核对旧路径消失、新路径内容不变及列表更新。
- `Delete`：确认后请求移入回收站，核对回收站条目并还原，内容应不变。如 Windows 提示无法回收而要永久删除，请取消。
- `Shift+Delete`：独立确认后永久删除，不经过回收站。先取消一次核对源仍在，再对指定测试文件确认，核对源及回收站；不可对个人资料测试。
- `F5`：重新检查固定样本的可用性。移动或删除后保留“不可用”条目供核对，不代表正式索引同步；还原后再刷新可恢复可用状态。重启窗口仍要求初始固定样本完整，请另建一组样本开展下一轮测试。

重命名与删除使用 [IFileOperation](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-setoperationflags)。取消或部分失败会报错并刷新，不能当成整组成功。拖出仍只允许复制。

## Windows 服务验证

先停止前台验证进程。在普通账户终端执行 `target/debug/stashfinder-service.exe --sid`，记下该 GUI 使用账户的 SID。在管理员 PowerShell 中执行：

```powershell
.\scripts\verify-service.ps1 -OwnerSid 'S-1-5-21-填入普通账户SID' -HoldSeconds 120
```

脚本将已构建的服务程序复制到受保护的 `%ProgramFiles%/StashFinder-M0-Verification/`，新建 `%ProgramData%/StashFinder-Verification-<随机ID>/`，以 LocalSystem 手动启动临时服务 `StashFinderM0`，检查状态，等待 120 秒供普通权限 GUI 连接，然后停止、移除服务及本次生成的程序。既有同名服务或程序目录会导致拒绝执行。数据目录保留供核对，不复用开发数据库。此脚本不是正式安装程序，只发现设备基础信息，不扫描文件。

在等待期间，普通权限窗口“检查连接”应显示“Windows 后台服务”。关闭界面后用普通账户运行 `target/debug/stashfinder-service.exe --probe`，服务应仍可响应。结果写入忽略的 `.local/service-verification.json`。真实其他账户的拒绝访问和 Windows 10 验证需有相应测试环境。

需要验证换盘符和卸载重挂时，可显式添加 `-VhdDirectory 'D:\tmp\StashFinder-M1-全新目录'`。脚本只接受尚不存在的 D:\tmp 子目录，创建一块 512 MiB 动态 VHDX，并在新磁盘中格式化 NTFS/exFAT/FAT32 测试分区；验证选择子集、命名、盘符变化、离线容量、重挂及 SCM 重启。等待期供普通权限 GUI 验收，结束后卸载 VHD；测试镜像和受保护数据目录保留，不自动删除。报告在 `.local/assets-verification.json`。不要直接对资料盘执行这些挂载和格式化测试。

自动验证成功后，脚本另建一个 64 MiB NTFS 分区供 GUI 登记和改名，盘符见报告的 `guiMount`。只操作该测试分区；关闭重开界面后核对名称和登记数量。失败时同样保留指定等待期供诊断，随后执行卸载和服务清理；不要直接结束管理员脚本进程。

## M0 简化合成性能基线

```powershell
New-Item -ItemType Directory -Force .local | Out-Null
cargo build -p stashfinder-store --bin baseline --release --locked
.\target\release\baseline.exe .local\baseline-1m.sqlite 1000000 > .local\baseline-1m.json
.\target\release\baseline.exe .local\baseline-10m.sqlite 10000000 > .local\baseline-10m.json
```

目标数据库必须不存在；程序拒绝覆盖。每组包含 12 个合成分区、1200 个目录、中文/英文名称、重复名称与大小、空值元数据。SQLite 使用 WAL、FULL 同步、分批事务，结束后执行完整性检查；关系缓存从重开的只读数据库加载。

输出包括导入、重开、缓存载入、磁盘字节数、私有提交/工作集/峰值工作集；5 类查询各重复 20 次，报告前 200 条的 P95，并对照 SQL 与缓存结果。查询把空格分隔词作为字面 AND 子串；它不是完整搜索语法实现。跨路径边界的查询使用完整路径保守匹配。

导入后系统文件缓存仍热，不能称为冷启动；测量不覆盖真实硬盘索引、完整生产字段、全局排序、查重、正则、取消、GUI 或服务空闲预算。运行时避免并发构建和其他重任务。`.local/` 是验证产物，不入库。

## 真实 NTFS 首次索引基准

`cargo build --release -p stashfinder-service --example index-benchmark --locked` 构建测量入口。在管理员终端运行 `target\release\examples\index-benchmark.exe <卷GUID路径> <新的数据库绝对路径> 600 [auto|legacy|sequential]`。目标卷必须已有 USN 日志。工具以只读方式访问显式指定的卷，并创建独立数据库。

`legacy` 使用目录扫描。`sequential` 强制使用顺序 MFT 读取，分别记录读取、解析、对象写入、路径导入、回放和搜索加载耗时。`auto` 允许在确认读取能力不足时改用旧路径，日志记录实际策略与原因。超时采用协作取消。

生产后台首次建库或重建有有效 USN 日志的 NTFS 分区时使用 `auto`。确认读取能力不足或初始父目录关系不完整时，后台清理候选代次，再完整执行一次旧扫描。基础扫描继续使用目录读取和变化监控。

在管理员终端使用 `scripts/benchmark-ntfs-index.ps1 -Binary <基准程序绝对路径> -Volume <卷GUID路径> -Output <另一卷上的新目录>` 运行交替 A/B。使用 Node.js 24 或更新版本运行 `node scripts/compare-ntfs-index.mjs <旧路径库> <顺序路径库> <新建差异JSONL>`，核对文件身份、完整路径和元数据。运行期间避免编译及其他重任务。实际写盘的隔离 VHD 验收入口为 `scripts/verify-ntfs-sequential.ps1`，执行前按目标授权。

对比其他工具时，应统一分区范围和元数据选项，使用空库，核对完整路径及元数据，并单独记录可搜索时间与持久化时间。未清除系统文件缓存时不得称为冷盘基准。NTFS 目录元数据可能滞后于文件句柄查询，特别是硬链接与仍在写入的文件；数量相同不代表元数据完全一致。

分区库版本 5 增加对象到路径的索引，保留既有记录和游标。后台与桌面端应一起升级；旧程序不支持打开升级后的库。SQLite 继续使用 WAL 和 FULL 同步，页缓存按需增长、每连接目标上限为 64 MiB；这不是整个后台的内存上限。

## 布局

`crates/core` 定义身份、查询模型与协议；`crates/windows` 提供设备与 NTFS 适配；`crates/service` 协调登记、索引和查询任务；`crates/store` 提供资产目录、独立分区库、搜索缓存及合成基线；`ui` 提供资产管理、只读搜索与开发验证入口。

## 完整搜索验收

搜索语法见 [搜索帮助](search.md)。验证类型编辑重启恢复、跨分区组合查重、零与未知大小、正则错误、全局列排序、远距离滚动与跨页选择、取消旧查询。常规批量页按 16 KiB 分批，超出预算的单条结果单独返回。测试设备枚举整体失败时，健康的本地索引仍可搜索和复制文本路径，连接显示为未确认。仅在线筛选和实际文件操作不可用，资产目录读取失败会单独报错。百万／千万生产查询缓存的复现步骤与限制见 [查询基线](query-performance.md)。

主窗口和快速搜索的原生列表超过 256 行时，UI Automation 只枚举可见行，`GetSelection` 只返回其中的选中项。访问屏幕外的行时，对 `ItemContainer` 使用从 1 开始的 `PositionInSet` 或 `SelectionItemIsSelected=true`，再调用 `VirtualizedItem.Realize`。等待异步分页完成后读取名称或通过 `Grid` 读取详细信息列。按名称查找请用搜索框。

在交互式 Windows 桌面运行 `cargo test --locked -p stashfinder-desktop --bin stashfinder-desktop large_search_exposes -- --ignored --nocapture --test-threads=1`，验证百万行列表的可见范围、末行定位和操作。测试拦截打开命令。

## 图标、缩略图和缓存

见 [系统图标与缩略图](system-visuals.md)。普通权限桌面端获取系统图像，后台只读解引用条目；协议 8 增加图片记录接口和搜索结果修订号。图片经过桌面桥接返回，不经过后台通信帧，也不存入分区数据库。专项测试和在线／离线 GUI 验证步骤见该文档。

## 便携构建

运行 `pnpm package` 或 `pnpm package:portable` 将主界面、原生快速搜索和索引后台编入同一份 `StashFinder.exe`。默认输出到 `.local/packages/` 下的新目录，已有目录不会被覆盖。保留同名的 `.zip.sha256`，可运行 `scripts/verify-portable-package.ps1 -Archive <zip路径>` 离线核对整包摘要、目录名、文件白名单、逐文件摘要、x64 架构和编译路径，无需执行包内程序。

更新版本时同步修改 `Cargo.toml` 的工作区版本、`Cargo.lock` 中的本地包、`ui/package.json` 和 `ui/src-tauri/tauri.conf.json`。打包脚本校对 Windows 产品版本，只在发行构建期间重映射源码和工具链路径。`scripts/portable-notices.mjs` 从 Cargo 和已安装的前端依赖生成[许可清单](third-party.md)。本机构建会记录工作区状态。标签构建要求版本与 `v<版本>` 一致，且从干净的源码树编译，只上传 ZIP 和整包摘要。

在安装目录外，`StashFinder.exe` 默认使用旁边的 `data`，也兼容已有的 `portable.json` 标记。该目录保存索引、界面设置、图片缓存及 WebView2 用户数据路径。两个入口均以普通权限运行，首个使用者确认后单独提升后台。共享文件锁随窗口进程退出而释放，最后一个使用者正常退出时会等待后台释放索引。使用和依赖见[便携版说明](portable.md)。

专项回归：`cargo test -p stashfinder-windows --test portable --locked`、`cargo test -p stashfinder-service --test portable --locked`、`cargo test -p stashfinder-desktop runtime --locked`、`cargo test -p stashfinder-desktop --test single_executable --locked`。服务集成测试仅在临时目录建立空登记，不注册或扫描资料盘；真实 UAC、托盘和目录搬迁另行实机验收。

### 便携版可靠性与持续运行

在新的 PowerShell 窗口中，从仓库根目录指定已核验并解压的便携程序。测试会复制程序到独立临时目录，只写入合成记录。第一次执行会弹出并关闭测试进程的维护结果对话框，覆盖备份、迁移、恢复、损坏备份和回退。默认压力测试执行 1,000 轮，最后两行单独启动 24 小时测试。

```powershell
$env:STASHFINDER_TEST_PORTABLE = (Resolve-Path '<解压目录>\StashFinder.exe').Path
cargo test --locked -p stashfinder-desktop --test single_executable -- --include-ignored --nocapture --test-threads=1
$env:STASHFINDER_SOAK_SECONDS = '86400'
cargo test --locked -p stashfinder-desktop --test single_executable portable_stability -- --ignored --nocapture 2>&1 | Tee-Object -FilePath portable-soak.log
```

测试先强制结束自己的后台，再移走任务库，确认程序拒绝重建，恢复原文件后启动。日志中此时出现一次“目录库不完整”是预期结果。每轮核对 1 万条离线记录的结果总数、指定位置的文件名和待校验标志，然后释放搜索结果。定时模式每轮间隔约 2 秒，每 100 轮切换暂停状态，每分钟输出一条 JSON，记录累计 CPU 时间、内存、句柄、目录库和任务 WAL 大小及本地缓存目录大小。检查最终退出状态、样本时间间隔和资源趋势。休眠造成的采样缺口应单独注明。该负载不生成缩略图，也不验证在线磁盘增量性能。

运行 `cargo test --locked -p stashfinder-store --lib incremental_commit` 可单独复测 SQLite 空间不足、事务提交前后进程退出，以及重开后游标、路径与待补齐任务的一致性。测试限制临时数据库页数，不填满物理磁盘。
