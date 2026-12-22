mod chrome;
mod controls;
mod dialogs;
mod files;
mod images;
mod inspector;
mod library;
#[cfg(test)]
mod list_accessibility_tests;
mod menus;
mod modals;
mod operations;
mod state;
mod theme;

use self::{
    chrome::{ButtonKind, SPLITTER_PREVIEW_ID, SPLITTER_TREE_ID},
    controls::*,
    state::*,
    theme::{Appearance, Glyphs, LayoutPrefs, Theme},
};
use crate::{
    preferences::{self, Preferences},
    runtime,
};
use anyhow::{Result, ensure};
use stashfinder_core::{Action, Response, assets::Snapshot, tasks::Task};
use stashfinder_windows::portable::{DesktopInstance, is_elevated};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{Receiver, Sender},
};
use windows::Win32::{
    Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DT_CENTER, DT_NOPREFIX,
        DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, GetMonitorInfoW,
        HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, PAINTSTRUCT,
        RDW_ALLCHILDREN, RDW_INVALIDATE, RedrawWindow, SRCCOPY, SelectObject, SetBkColor,
        SetBkMode, SetTextColor, TRANSPARENT,
    },
    UI::Shell::{DefSubclassProc, SetWindowSubclass},
};

const DRAIN: u32 = WM_APP + 10;
const LOAD_IMAGES: u32 = WM_APP + 12;
const TRAY: u32 = WM_APP + 11;
const TICK: usize = 1;
const DEBOUNCE: usize = 2;
const NEW_BROWSE: usize = 200;
const NEW_SEARCH: usize = 201;
const CLOSE_TAB: usize = 202;
const TASKS: usize = 203;
const SETTINGS: usize = 204;
const HELP: usize = 205;
const ABOUT: usize = 206;
const REFRESH: usize = 207;
const EXIT: usize = 208;
const STATUS: usize = 209;
const PIN: usize = 210;
const REGISTER: usize = 211;
const PICK_VOLUME: usize = 212;
const BACK: usize = 213;
const FORWARD: usize = 214;
const UP: usize = 215;
const FILTER: usize = 216;
const FILTER_BAR: usize = 690;
const FILTER_ADD: usize = 691;
const FILTER_TYPES: usize = 692;
const FILTER_FIRST: usize = 700;
const FILTER_LAST: usize = 797;
const FOCUS_SEARCH: usize = 217;
const SHOW: usize = 218;
const SUBMIT: usize = 219;
const TAB_POPUP: usize = 220;
const QUERY: usize = 221;
const SCOPE: usize = 222;
const TREE: usize = 223;
const BREADCRUMBS: usize = 224;
const PREVIEW: usize = 225;
const SHORTCUTS: usize = 226;
const REFRESH_DEVICES: usize = 227;
const PARTITION_ACTIONS: usize = 228;
const TASK_ACTIONS: usize = 229;
const GROUP_ASSETS: usize = 237;
const LIBRARY_LOCATION: usize = 680;
const LIBRARY_BACKUP: usize = 681;
const LIBRARY_RESTORE: usize = 682;
const LIBRARY_MIGRATE: usize = 683;
const LIBRARY_ROLLBACK: usize = 684;
const RETRY_PAGE: usize = 686;
const RESET_PANES: usize = 688;

type Callback = Box<dyn FnOnce(&Desktop) + Send>;

struct Desktop {
    hwnd: HWND,
    theme: RefCell<Theme>,
    layout_prefs: RefCell<LayoutPrefs>,
    tab_strip: HWND,
    tab_strip_state: RefCell<chrome::TabStripState>,
    breadcrumbs_state: chrome::BreadcrumbsState,
    splitter_tree: HWND,
    splitter_preview: HWND,
    splitter_tree_state: chrome::SplitterState,
    splitter_preview_state: chrome::SplitterState,
    query_frame: Cell<RECT>,
    query_focused: Cell<bool>,
    query_cue_kind: Cell<u8>,
    command_bar_bottom: Cell<i32>,
    preview_area: Cell<RECT>,
    status_parts_width: Cell<i32>,
    status_left: RefCell<String>,
    status_right: RefCell<String>,
    list: HWND,
    empty_text: HWND,
    retry_page: HWND,
    query: HWND,
    submit: HWND,
    scope: HWND,
    filter: HWND,
    quick_filter: HWND,
    path: HWND,
    back: HWND,
    forward: HWND,
    up: HWND,
    register: HWND,
    group_assets: HWND,
    partition_actions: HWND,
    task_actions: HWND,
    task_groups: [HWND; 4],
    task_partition_picker: HWND,
    task_filter_options: RefCell<Vec<(String, String)>>,
    task_cancel: HWND,
    task_retry: HWND,
    task_resume: HWND,
    tree: HWND,
    tree_icons: Cell<HIMAGELIST>,
    preview: HWND,
    inspector_state: inspector::InspectorState,
    inspector_buttons: [HWND; 3],
    status: HWND,
    tabs: RefCell<Tabs>,
    snapshot: RefCell<Snapshot>,
    asset_rows: RefCell<Vec<library::AssetRow>>,
    tasks: RefCell<Vec<Task>>,
    task_indexes: RefCell<Vec<stashfinder_core::tasks::PartitionIndex>>,
    visible_tasks: RefCell<Vec<String>>,
    task_filter: Cell<usize>,
    task_partition: RefCell<Option<String>>,
    automatic: Cell<Option<bool>>,
    tasks_pending: Cell<bool>,
    index_watch_pending: Cell<bool>,
    index_version: Cell<Option<u64>>,
    preferences: RefCell<Preferences>,
    config_path: RefCell<PathBuf>,
    session: RefCell<Option<runtime::Session>>,
    local_path: PathBuf,
    changing: Cell<bool>,
    composing: Cell<bool>,
    pending_input: Cell<bool>,
    pinned: Cell<bool>,
    assets_pending: Cell<bool>,
    registering: Cell<bool>,
    task_refresh: Cell<u8>,
    tree_locations: RefCell<Vec<menus::TreeNode>>,
    tree_branches: RefCell<std::collections::HashMap<isize, files::TreeBranch>>,
    menu_request: Cell<u64>,
    tree_pending: RefCell<std::collections::HashSet<isize>>,
    tree_reveal_wait: Cell<Option<isize>>,
    tree_group: Cell<u64>,
    operation: std::sync::Arc<crate::file_operations::Operations>,
    exporting: crate::search_export::SearchExport,
    exported_snapshot: Cell<Option<u64>>,
    columns: RefCell<files::Columns>,
    preview_due: Cell<bool>,
    images: images::Images,
    visuals: std::sync::Arc<crate::visuals::Visuals>,
    tray: bool,
    sender: Sender<Callback>,
    receiver: Receiver<Callback>,
    runtime: tokio::runtime::Runtime,
}

thread_local! {
    static DESKTOP: RefCell<Option<Rc<Desktop>>> = const { RefCell::new(None) };
}

pub(super) fn run() -> Result<()> {
    ensure!(!is_elevated(), "请以普通权限双击 StashFinder");
    let mut app: tauri::Context<tauri::Wry> = tauri::generate_context!();
    let identifier = app.config().identifier.clone();
    let Some(_instance) =
        DesktopInstance::acquire(&format!("{identifier}{}", crate::WORKSPACE_MUTEX_SUFFIX))?
    else {
        return Ok(());
    };
    let session = runtime::start(app.config_mut())?;
    let overrides = app.config().app.app_directories_override.as_ref();
    let paths = match overrides {
        Some(tauri::utils::config::AppDirectoriesOverride::Directories(paths)) => Some(paths),
        _ => None,
    };
    let config = match paths.and_then(|p| p.config.as_ref()) {
        Some(path) => path.clone(),
        None => app_directory(&identifier, false)?,
    };
    let local = match paths.and_then(|p| p.local_data.as_ref()) {
        Some(path) => path.clone(),
        None => app_directory(&identifier, true)?,
    };
    drop(app);
    // SAFETY: DPI is configured before creation, and controls and messages stay on the OLE UI thread.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES
                | ICC_TAB_CLASSES
                | ICC_TREEVIEW_CLASSES
                | ICC_PROGRESS_CLASS
                | ICC_BAR_CLASSES,
        })
        .ok()?;
        let hinstance = instance()?;
        chrome::register_classes(hinstance)?;
        inspector::register_inspector_class(hinstance)?;
        let class = w!("StashFinderWorkspace");
        ensure!(
            RegisterClassW(&WNDCLASSW {
                hInstance: hinstance,
                lpszClassName: class,
                lpfnWndProc: Some(window_proc),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: LoadIconW(Some(hinstance), PCWSTR(32512_usize as *const _))
                    .or_else(|_| LoadIconW(None, IDI_APPLICATION))?,
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                ..Default::default()
            }) != 0,
            "原生工作区注册失败"
        );
        let dpi = GetDpiForSystem();
        let layout_prefs = LayoutPrefs::load(&config);
        let maximized = layout_prefs.maximized;
        let saved = layout_prefs.window_rect().and_then(|rect| {
            let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
            let info = monitor_info(monitor)?;
            let (mut xdpi, mut ydpi) = (dpi, dpi);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut xdpi, &mut ydpi);
            Some(theme::clamp_window_rect(
                rect,
                info.rcWork,
                theme::scale_px(640, xdpi),
                theme::scale_px(400, ydpi),
            ))
        });
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("StashFinder"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            saved.map_or(CW_USEDEFAULT, |r| r.left),
            saved.map_or(CW_USEDEFAULT, |r| r.top),
            saved.map_or(theme::scale_px(1280, dpi), |r| r.right - r.left),
            saved.map_or(theme::scale_px(800, dpi), |r| r.bottom - r.top),
            None,
            None,
            Some(hinstance),
            None,
        )?;
        let window = Rc::new(Desktop::new(hwnd, config, local, layout_prefs, session)?);
        DESKTOP.set(Some(window.clone()));
        window.rebuild_tabs();
        window.present(true);
        let _ = ShowWindow(
            hwnd,
            if maximized {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            },
        );
        window.refresh_assets(false);
        window.restore_browsers();
        SetTimer(Some(hwnd), TICK, 250, None);
        let mut msg = MSG::default();
        loop {
            let available = GetMessageW(&mut msg, None, 0, 0).0;
            ensure!(available >= 0, "无法读取 Windows 消息");
            if available == 0 {
                break;
            }
            if msg.message == WM_XBUTTONUP
                && IsChild(hwnd, msg.hwnd).as_bool()
                && window
                    .message(msg.message, msg.wParam, msg.lParam)
                    .is_some()
            {
                continue;
            }
            if !window.key(&msg)
                && (!(msg.hwnd == hwnd || IsChild(hwnd, msg.hwnd).as_bool())
                    || !IsDialogMessageW(hwnd, &msg).as_bool())
            {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        DESKTOP.set(None);
        window.release_searches();
    }
    Ok(())
}

fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The monitor query writes into the sized structure on this stack.
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info)
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let window = DESKTOP.with(|desktop| desktop.borrow().clone());
    if let Some(window) = window
        && let Some(result) = window.message(message, w, l)
    {
        return LRESULT(result);
    }
    // SAFETY: Parameters come from the window manager and were not consumed by our handler.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

unsafe extern "system" fn search_edit(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let app = DESKTOP.with(|desktop| desktop.borrow().clone());
    if message == WM_IME_STARTCOMPOSITION
        && let Some(app) = &app
    {
        app.composing.set(true);
        app.pending_input.set(false);
    }
    if matches!(message, WM_SETFOCUS | WM_KILLFOCUS)
        && let Some(app) = &app
    {
        app.query_focused.set(message == WM_SETFOCUS);
        let rect = app.query_frame.get();
        // SAFETY: Requests repaint of the parent window's rounded search box frame.
        let _ = unsafe {
            windows::Win32::Graphics::Gdi::InvalidateRect(Some(app.hwnd), Some(&rect), false)
        };
    }
    // SAFETY: Forward the edit's message to the original control before reading composed text.
    let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
    if message == WM_IME_ENDCOMPOSITION
        && let Some(app) = app
    {
        app.composing.set(false);
        app.queue_query();
    }
    result
}

unsafe extern "system" fn list_header_notify(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if message == WM_NOTIFY
        && let Some(app) = DESKTOP.with(|desktop| desktop.borrow().clone())
    {
        // SAFETY: WM_NOTIFY carries an NMHDR for the lifetime of this synchronous call.
        let hdr = unsafe { &*(l.0 as *const NMHDR) };
        if hdr.code == NM_RCLICK
            && let Some(result) = app.notification(l)
        {
            return LRESULT(result);
        }
        if hdr.code == NM_CUSTOMDRAW
            && app.theme.borrow().appearance == Appearance::Dark
            && hdr.hwndFrom.0 as isize == send(hwnd, LVM_GETHEADER, 0, 0)
        {
            // SAFETY: The header sends NMCUSTOMDRAW for this notification.
            return chrome::draw_dark_header(&app.theme.borrow(), unsafe {
                &*(l.0 as *const NMCUSTOMDRAW)
            });
        }
    }
    // SAFETY: Unhandled messages continue through the list's subclass chain.
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

impl Desktop {
    fn new(
        hwnd: HWND,
        config: PathBuf,
        local_path: PathBuf,
        layout_prefs: LayoutPrefs,
        session: Option<runtime::Session>,
    ) -> Result<Self> {
        let config_path = runtime::preferences_path(&config)?;
        let prefs = preferences::read(&config_path);
        let preference_error = prefs.as_ref().err().map(|e| format!("设置读取失败：{e:#}"));
        let preferences = prefs.unwrap_or_default();
        // SAFETY: Queries the live workspace window's DPI.
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let theme = Theme::new(dpi, Appearance::current(preferences.theme));
        let (sender, receiver) = std::sync::mpsc::channel();
        let make = |id, class, title, style, edge| child(hwnd, id, class, title, style, edge);
        let flat_button =
            |id, title, kind, icon: Option<fn(Glyphs) -> &'static str>| -> Result<HWND> {
                let btn = make(id, w!("BUTTON"), title, WS_TABSTOP.0, false)?;
                chrome::install_flat_button(btn, kind, icon)?;
                Ok(btn)
            };
        let task_group = |i: usize| -> Result<HWND> {
            let btn = make(
                library::TASK_GROUP_FIRST + i,
                w!("BUTTON"),
                library::TASK_GROUPS[i],
                WS_TABSTOP.0 | BS_RADIOBUTTON as u32 | BS_PUSHLIKE as u32,
                false,
            )?;
            chrome::install_flat_button(btn, ButtonKind::Pivot, None)?;
            Ok(btn)
        };
        popup(
            hwnd,
            &[
                (
                    "文件(&F)",
                    &[
                        (NEW_BROWSE, "新建浏览标签页\tCtrl+T"),
                        (NEW_SEARCH, "新建搜索标签页\tCtrl+Shift+F"),
                        (CLOSE_TAB, "关闭标签页\tCtrl+W"),
                        (0, ""),
                        (files::OPEN, "打开\tEnter"),
                        (files::OPEN_WITH, "打开方式…"),
                        (files::BROWSE_PARENT, "浏览所在目录"),
                        (files::LOCATE, "在资源管理器中显示"),
                        (files::PROPERTIES, "属性\tAlt+Enter"),
                        (0, ""),
                        (files::EXPORT, "导出搜索结果…\tCtrl+S"),
                        (files::CANCEL_EXPORT, "取消导出"),
                        (0, ""),
                        (EXIT, "退出\tCtrl+Q"),
                    ],
                ),
                ("编辑(&E)", files::EDIT_MENU),
                (
                    "查看(&V)",
                    &[
                        (files::DETAILS, "详细信息\tCtrl+Shift+6"),
                        (files::SMALL, "小图标\tCtrl+Shift+4"),
                        (files::MEDIUM, "中图标\tCtrl+Shift+3"),
                        (files::LARGE, "大图标\tCtrl+Shift+2"),
                        (0, ""),
                        (files::SORT, "排序…"),
                        (files::COLUMNS, "选择列…"),
                        (files::FIT_COLUMNS, "自动调整列宽\tCtrl+数字键盘 +"),
                        (0, ""),
                        (TREE, "目录树"),
                        (BREADCRUMBS, "地址栏"),
                        (PREVIEW, "预览窗格\tAlt+P"),
                        (FILTER_BAR, "筛选栏"),
                        (STATUS, "状态栏"),
                        (PIN, "窗口置顶"),
                        (RESET_PANES, "恢复默认分栏和列布局"),
                        (0, ""),
                        (BACK, "后退\tAlt+←"),
                        (FORWARD, "前进\tAlt+→"),
                        (UP, "上一级\tAlt+↑"),
                        (REFRESH, "刷新\tF5"),
                    ],
                ),
                (
                    "搜索(&S)",
                    &[
                        (FOCUS_SEARCH, "聚焦搜索框\tCtrl+F"),
                        (FILTER, "高级筛选…"),
                        (0, ""),
                        (files::MATCH_CASE, "区分大小写\tCtrl+I"),
                        (files::MATCH_WORD, "完整单词\tCtrl+B"),
                        (files::MATCH_PATH, "匹配路径\tCtrl+U"),
                        (files::MATCH_REGEX, "使用正则表达式\tCtrl+R"),
                        (0, ""),
                        (files::ONLINE, "仅在线"),
                        (files::OFFLINE, "仅离线"),
                        (files::HISTORY, "包含历史记录"),
                        (0, ""),
                        (FILTER_ADD, "添加到筛选器…"),
                        (FILTER_TYPES, "编辑文件分类…"),
                        (files::PRESETS, "管理筛选器…"),
                    ],
                ),
                (
                    "书签(&B)",
                    &[
                        (files::BOOKMARK, "添加当前搜索…\tCtrl+D"),
                        (files::OPEN_BOOKMARK, "打开书签…"),
                        (0, ""),
                        (files::BOOKMARKS, "管理书签…"),
                    ],
                ),
                (
                    "目录库(&L)",
                    &[
                        (REGISTER, "登记分区…"),
                        (PICK_VOLUME, "切换浏览分区…"),
                        (library::ASSET_DETAILS, "分区详情…"),
                        (REFRESH_DEVICES, "刷新设备"),
                        (0, ""),
                        (TASKS, "索引任务"),
                        (library::INDEX, "索引设置…"),
                        (0, ""),
                        (LIBRARY_LOCATION, "目录库位置…"),
                        (LIBRARY_BACKUP, "备份目录库…"),
                        (LIBRARY_RESTORE, "从备份恢复…"),
                        (LIBRARY_MIGRATE, "迁移目录库…"),
                        (LIBRARY_ROLLBACK, "回退到上次位置…"),
                    ],
                ),
                (
                    "工具(&T)",
                    &[
                        (library::ANALYZE, "分析文件…"),
                        (images::KEEP_THUMBNAIL, "长期保留此缩略图"),
                        (images::REBUILD_THUMBNAIL, "使用 FFmpeg 补建缩略图…"),
                        (library::BATCH, "分析与缩略图进度…"),
                        (0, ""),
                        (library::REPORT, "文件操作结果…"),
                        (library::CANCEL_OPERATION, "取消文件操作"),
                        (0, ""),
                        (SETTINGS, "设置…\tCtrl+P"),
                    ],
                ),
                (
                    "帮助(&H)",
                    &[
                        (HELP, "搜索语法\tF1"),
                        (SHORTCUTS, "快捷键"),
                        (ABOUT, "关于与诊断"),
                    ],
                ),
            ],
        )?;
        use windows::Win32::System::SystemServices::{SS_CENTER, SS_NOPREFIX};
        let empty_text = make(687, w!("STATIC"), "", SS_CENTER.0 | SS_NOPREFIX.0, false)?;
        let retry_page = flat_button(RETRY_PAGE, "重试", ButtonKind::Primary, None)?;
        let list = make(
            230,
            WC_LISTVIEWW,
            "工作区内容",
            WS_TABSTOP.0 | LVS_REPORT | LVS_OWNERDATA | LVS_SHOWSELALWAYS | LVS_SHAREIMAGELISTS,
            false,
        )?;
        send(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            0,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_HEADERDRAGDROP) as isize,
        );
        stashfinder_windows::list_accessibility::install(list, files::OPEN)?;

        let tree = make(
            233,
            WC_TREEVIEWW,
            "目录树",
            WS_TABSTOP.0 | TVS_HASBUTTONS | TVS_SHOWSELALWAYS | TVS_FULLROWSELECT,
            false,
        )?;

        let group_assets = make(
            GROUP_ASSETS,
            w!("BUTTON"),
            "按硬盘分组",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32 | BS_PUSHLIKE as u32,
            false,
        )?;
        chrome::install_flat_button(group_assets, ButtonKind::Toggle, None)?;

        let status = make(231, STATUSCLASSNAMEW, "", SBARS_SIZEGRIP, false)?;

        let tabs = Tabs::new(&preferences);
        let result = Self {
            hwnd,
            theme: RefCell::new(theme),
            layout_prefs: RefCell::new(layout_prefs),
            tab_strip: make(232, chrome::TAB_STRIP_CLASS, "工作区标签页", 0, false)?,
            tab_strip_state: RefCell::default(),
            breadcrumbs_state: chrome::BreadcrumbsState::default(),
            splitter_tree: make(SPLITTER_TREE_ID, chrome::SPLITTER_CLASS, "", 0, false)?,
            splitter_preview: make(SPLITTER_PREVIEW_ID, chrome::SPLITTER_CLASS, "", 0, false)?,
            splitter_tree_state: chrome::SplitterState::default(),
            splitter_preview_state: chrome::SplitterState::default(),
            query_frame: Cell::new(RECT::default()),
            query_focused: Cell::new(false),
            query_cue_kind: Cell::new(u8::MAX),
            command_bar_bottom: Cell::new(0),
            preview_area: Cell::new(RECT::default()),
            status_parts_width: Cell::new(0),
            status_left: RefCell::new(String::new()),
            status_right: RefCell::new(String::new()),
            list,
            scope: flat_button(SCOPE, "全局搜索", ButtonKind::Dropdown, None)?,
            query: make(
                QUERY,
                w!("EDIT"),
                "",
                WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
                false,
            )?,
            submit: flat_button(SUBMIT, "搜索", ButtonKind::Toolbar, Some(Glyphs::search))?,
            quick_filter: flat_button(files::QUICK_FILTER, "全部", ButtonKind::Dropdown, None)?,
            filter: flat_button(
                FILTER,
                "高级筛选",
                ButtonKind::Toolbar,
                Some(Glyphs::filter),
            )?,
            path: make(TAB_POPUP, chrome::BREADCRUMBS_CLASS, "当前位置", 0, false)?,
            back: flat_button(BACK, "后退", ButtonKind::IconOnly, Some(Glyphs::back))?,
            forward: flat_button(FORWARD, "前进", ButtonKind::IconOnly, Some(Glyphs::forward))?,
            up: flat_button(UP, "上一级", ButtonKind::IconOnly, Some(Glyphs::up))?,
            register: flat_button(REGISTER, "登记分区", ButtonKind::Primary, Some(Glyphs::add))?,
            group_assets,
            partition_actions: flat_button(
                PARTITION_ACTIONS,
                "操作",
                ButtonKind::Toolbar,
                Some(Glyphs::more),
            )?,
            task_actions: flat_button(
                TASK_ACTIONS,
                "更多",
                ButtonKind::Toolbar,
                Some(Glyphs::more),
            )?,
            task_groups: [
                task_group(0)?,
                task_group(1)?,
                task_group(2)?,
                task_group(3)?,
            ],
            task_partition_picker: make(
                library::TASK_PARTITION,
                w!("COMBOBOX"),
                "任务分区",
                WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
                false,
            )?,
            task_filter_options: RefCell::new(vec![]),
            task_cancel: flat_button(library::CANCEL_TASK, "取消", ButtonKind::Toolbar, None)?,
            task_retry: flat_button(library::RETRY_TASK, "重试", ButtonKind::Toolbar, None)?,
            task_resume: flat_button(library::RESUME, "继续分区", ButtonKind::Toolbar, None)?,
            tree,
            tree_icons: Cell::default(),
            preview: make(
                234,
                inspector::INSPECTOR_CLASS,
                "详情与预览",
                WS_TABSTOP.0,
                false,
            )?,
            inspector_state: inspector::InspectorState::default(),
            inspector_buttons: [
                flat_button(inspector::INSPECTOR_ACT_BASE, "", ButtonKind::Outline, None)?,
                flat_button(
                    inspector::INSPECTOR_ACT_BASE + 1,
                    "",
                    ButtonKind::Outline,
                    None,
                )?,
                flat_button(
                    inspector::INSPECTOR_ACT_BASE + 2,
                    "",
                    ButtonKind::Outline,
                    None,
                )?,
            ],
            status,
            tabs: RefCell::new(tabs),
            snapshot: RefCell::new(Snapshot::default()),
            asset_rows: RefCell::new(vec![]),
            tasks: RefCell::new(vec![]),
            task_indexes: RefCell::new(vec![]),
            visible_tasks: RefCell::new(vec![]),
            task_filter: Cell::new(0),
            task_partition: RefCell::new(None),
            automatic: Cell::new(None),
            tasks_pending: Cell::new(false),
            index_watch_pending: Cell::new(false),
            index_version: Cell::new(None),
            preferences: RefCell::new(preferences),
            empty_text,
            retry_page,
            config_path: RefCell::new(config_path),
            session: RefCell::new(session),
            local_path,
            changing: Cell::new(false),
            composing: Cell::new(false),
            pending_input: Cell::new(false),
            pinned: Cell::new(false),
            assets_pending: Cell::new(false),
            registering: Cell::new(false),
            task_refresh: Cell::new(0),
            tray: runtime::active(),
            tree_locations: RefCell::new(vec![]),
            tree_branches: Default::default(),
            menu_request: Cell::new(0),
            tree_pending: Default::default(),
            tree_reveal_wait: Cell::new(None),
            tree_group: Cell::new(0),
            operation: Default::default(),
            exporting: Default::default(),
            exported_snapshot: Cell::new(None),
            columns: RefCell::new(files::Columns::load(&config)),
            preview_due: Cell::new(false),
            images: Default::default(),
            visuals: Default::default(),
            sender,
            receiver,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(3)
                .enable_all()
                .build()?,
        };
        result.apply_control_colors();
        result.apply_theme_fonts();
        result.update_query_cue();
        result.refresh_status_right();
        if let Some(error) = preference_error {
            result.set_status_left(&error);
        }
        // SAFETY: The subclass and its callbacks are confined to this UI thread.
        unsafe {
            SetWindowSubclass(result.query, Some(search_edit), 1, 0).ok()?;
            SetWindowSubclass(result.list, Some(list_header_notify), 1, 0).ok()?;
            SetWindowSubclass(result.status, Some(chrome::status_proc), 1, 0).ok()?;
        }
        if result.tray {
            result.tray_icon(true)?;
        }
        result.init_tree_icons();
        Ok(result)
    }

    fn apply_theme(&self) {
        let appearance = Appearance::current(self.preferences.borrow().theme);
        if self.theme.borrow_mut().update_appearance(appearance) {
            self.apply_control_colors();
            self.refresh_image_backgrounds();
            // SAFETY: Queue a single repaint for the workspace and its child controls.
            unsafe {
                let _ = RedrawWindow(
                    Some(self.hwnd),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ALLCHILDREN,
                );
            }
        }
    }

    fn apply_control_colors(&self) {
        let (appearance, p) = {
            let theme = self.theme.borrow();
            (theme.appearance, theme.palette)
        };
        let hc = appearance == Appearance::HighContrast;
        theme::apply_dwm_chrome(
            self.hwnd,
            (!hc).then_some(p.tab_strip_bg),
            appearance == Appearance::Dark,
        );
        theme::apply_list_theme(self.list, appearance, p);
        for hwnd in [
            self.tree,
            self.query,
            self.task_partition_picker,
            self.status,
        ] {
            theme::apply_control_theme(hwnd, appearance);
        }
        send(
            self.tree,
            TVM_SETBKCOLOR,
            0,
            if hc { -1 } else { p.content_bg.0 as isize },
        );
        send(
            self.tree,
            TVM_SETTEXTCOLOR,
            0,
            if hc { -1 } else { p.text.0 as isize },
        );
    }

    fn apply_theme_fonts(&self) {
        let theme = self.theme.borrow();
        let dpi = theme.dpi as i32;
        let px = |n: i32| n * dpi / 96;
        for hwnd in [
            self.list,
            self.empty_text,
            self.retry_page,
            self.tree,
            self.query,
            self.scope,
            self.task_partition_picker,
            self.preview,
            self.submit,
            self.filter,
            self.quick_filter,
            self.back,
            self.forward,
            self.up,
            self.register,
            self.group_assets,
            self.partition_actions,
            self.task_actions,
            self.task_cancel,
            self.task_retry,
            self.task_resume,
        ]
        .into_iter()
        .chain(self.task_groups)
        .chain(self.inspector_buttons)
        {
            theme::set_font(hwnd, theme.regular);
        }
        theme::set_font(self.status, theme.small);
        theme::configure_tree(self.tree, theme.dpi);
        align_combo(self.task_partition_picker, px(30));
    }

    pub(super) fn update_query_cue(&self) {
        let (kind, cue) = match self.tabs.borrow().active().pane {
            Page::Overview => (0_u8, w!("搜索所有已登记分区…")),
            Page::Browse(_) => (1_u8, w!("在当前目录搜索…")),
            _ => (2_u8, w!("搜索文件名或路径…")),
        };
        if self.query_cue_kind.replace(kind) != kind {
            send(self.query, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
        }
    }

    fn spawn<T: Send + 'static>(
        &self,
        future: impl Future<Output = T> + Send + 'static,
        complete: impl FnOnce(&Self, T) + Send + 'static,
    ) {
        let sender = self.sender.clone();
        let hwnd = self.hwnd.0 as usize;
        self.runtime.spawn(async move {
            let result = future.await;
            if sender
                .send(Box::new(move |app| complete(app, result)))
                .is_ok()
            {
                // SAFETY: Only a scalar wakeup is posted. The receiver owns completion data.
                let _ = unsafe {
                    PostMessageW(Some(HWND(hwnd as *mut _)), DRAIN, WPARAM(0), LPARAM(0))
                };
            }
        });
    }

    fn message(&self, message: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match message {
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => {
                self.paint();
                return Some(0);
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => {
                self.apply_theme();
                if message == WM_SETTINGCHANGE {
                    self.refresh_image_backgrounds();
                    self.queue_images();
                }
                return None;
            }
            WM_CTLCOLORSTATIC if HWND(l.0 as *mut _) == self.empty_text => {
                let theme = self.theme.borrow();
                if theme.appearance == Appearance::HighContrast {
                    return None;
                }
                let dc = HDC(w.0 as *mut _);
                // SAFETY: Windows supplies this DC for the static control's paint.
                unsafe {
                    SetTextColor(dc, theme.palette.text);
                    SetBkColor(dc, theme.palette.content_bg);
                }
                return Some(theme.content_brush.0 as isize);
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let target = HWND(l.0 as *mut _);
                if target == self.query || message == WM_CTLCOLORLISTBOX {
                    let dc = HDC(w.0 as *mut _);
                    let theme = self.theme.borrow();
                    if theme.appearance == Appearance::HighContrast {
                        return None;
                    }
                    // SAFETY: The DC is supplied for the duration of this control's paint.
                    unsafe {
                        SetTextColor(dc, theme.palette.text);
                        SetBkColor(dc, theme.palette.input_bg);
                    }
                    return Some(theme.input_brush.0 as isize);
                }
                return None;
            }
            WM_GETMINMAXINFO => {
                let dpi = self.theme.borrow().dpi;
                // SAFETY: Windows supplies a writable MINMAXINFO for this message.
                let limits = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
                limits.ptMinTrackSize.x = theme::scale_px(640, dpi);
                limits.ptMinTrackSize.y = theme::scale_px(400, dpi);
                return Some(0);
            }
            WM_SIZE => {
                self.layout();
                self.queue_images();
            }
            WM_DPICHANGED => {
                let dpi = (w.0 & 0xffff) as u32;
                // SAFETY: WM_DPICHANGED supplies a recommended window rectangle.
                let rect = unsafe { &*(l.0 as *const RECT) };
                if self.theme.borrow_mut().update_dpi(dpi) {
                    self.apply_theme_fonts();
                    self.apply_columns();
                    self.init_tree_icons();
                    let layout = self.tabs.borrow().active().layout.clone();
                    self.set_view(layout);
                    self.queue_images();
                }
                place(
                    self.hwnd,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                );
                self.layout();
                chrome::invalidate(self.hwnd);
                chrome::invalidate(self.tab_strip);
                chrome::invalidate(self.path);
            }
            WM_TIMER if w.0 == TICK => self.tick(),
            WM_TIMER if w.0 == DEBOUNCE => {
                // SAFETY: Trigger a single submission for the latest text.
                let _ = unsafe { KillTimer(Some(self.hwnd), DEBOUNCE) };
                if self.pending_input.replace(false) && !self.composing.get() {
                    self.files_submit(false);
                }
            }
            WM_COMMAND => self.command(w.0 & 0xffff, w.0 >> 16),
            WM_XBUTTONUP | WM_APPCOMMAND
                if matches!(self.tabs.borrow().active().pane, Page::Browse(_)) =>
            {
                use windows::Win32::System::SystemServices::{
                    APPCOMMAND_BROWSER_BACKWARD, APPCOMMAND_BROWSER_FORWARD,
                };
                let command = if message == WM_XBUTTONUP {
                    match (w.0 >> 16) as u16 {
                        XBUTTON1 => BACK,
                        XBUTTON2 => FORWARD,
                        _ => return None,
                    }
                } else {
                    match (l.0 as u32 >> 16) & 0x0fff {
                        id if id == APPCOMMAND_BROWSER_BACKWARD.0 => BACK,
                        id if id == APPCOMMAND_BROWSER_FORWARD.0 => FORWARD,
                        _ => return None,
                    }
                };
                self.navigate(command);
                return Some(1);
            }
            WM_NOTIFY => return self.notification(l),
            WM_INITMENUPOPUP => {
                self.update_menu();
                self.populate_filter_menu(HMENU(w.0 as *mut _));
            }
            LOAD_IMAGES => self.load_images(),
            DRAIN => {
                while let Ok(callback) = self.receiver.try_recv() {
                    callback(self);
                }
            }
            TRAY if [WM_LBUTTONUP, WM_LBUTTONDBLCLK].contains(&(l.0 as u32)) => self.restore(),
            TRAY if l.0 as u32 == WM_RBUTTONUP => {
                self.context_menu(&[(SHOW, "显示 StashFinder"), (EXIT, "退出")], None);
            }
            WM_CLOSE => self.close(false),
            WM_DESTROY => {
                if self.tray {
                    let _ = self.tray_icon(false);
                }
                // SAFETY: This is the root window of the current message loop.
                unsafe { PostQuitMessage(0) };
            }
            _ => return None,
        }
        Some(0)
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let mut client = RECT::default();
        // SAFETY: Standard Win32 double-buffered paint sequence for our main workspace window.
        unsafe {
            let screen_dc = BeginPaint(self.hwnd, &mut ps);
            let _ = GetClientRect(self.hwnd, &mut client);
            let width = (client.right - client.left).max(1);
            let height = (client.bottom - client.top).max(1);
            let mem = CreateCompatibleDC(Some(screen_dc));
            let bmp = CreateCompatibleBitmap(screen_dc, width, height);
            let use_mem = !mem.is_invalid() && !bmp.is_invalid();
            let (dc, old_bmp) = if use_mem {
                (mem, Some(SelectObject(mem, bmp.into())))
            } else {
                (screen_dc, None)
            };
            let theme = self.theme.borrow();
            let p = theme.palette;
            let dpi = theme.dpi as i32;
            let px = |n: i32| n * dpi / 96;
            let cmd_bottom = self.command_bar_bottom.get();

            // 1. Command bar surface (#F9FAFC) + crisp 1px bottom hairline.
            theme::fill_solid(
                dc,
                RECT {
                    left: 0,
                    top: 0,
                    right: client.right,
                    bottom: cmd_bottom,
                },
                p.chrome_bg,
            );
            if cmd_bottom > 0 {
                theme::draw_line(
                    dc,
                    0,
                    cmd_bottom - 1,
                    client.right,
                    cmd_bottom - 1,
                    p.border,
                );
            }

            // 2. Content surface (#FFFFFF) and soft preview panel tint (#FBFCFE).
            theme::fill_solid(
                dc,
                RECT {
                    left: 0,
                    top: cmd_bottom,
                    right: client.right,
                    bottom: client.bottom,
                },
                p.content_bg,
            );
            let preview_area = self.preview_area.get();
            if preview_area.right > preview_area.left && preview_area.bottom > preview_area.top {
                theme::fill_solid(dc, preview_area, p.preview_bg);
            }

            // 3. Modern Windows 11 rounded search box frame around `self.query`.
            let qf = self.query_frame.get();
            if qf.right > qf.left && qf.bottom > qf.top {
                let border = if self.query_focused.get() {
                    p.control_border_hover
                } else {
                    p.control_border
                };
                theme::draw_rounded_box(dc, qf, px(4), p.input_bg, Some(border));
                if self.query_focused.get() {
                    // Iconic Win11 2px accent underline on focused text inputs.
                    theme::fill_solid(
                        dc,
                        RECT {
                            left: qf.left + px(2),
                            top: qf.bottom - px(2),
                            right: qf.right - px(2),
                            bottom: qf.bottom,
                        },
                        p.accent,
                    );
                }
                let mut icon_rect = RECT {
                    left: qf.left + px(6),
                    top: qf.top,
                    right: qf.left + px(26),
                    bottom: qf.bottom,
                };
                let mut glyph: Vec<u16> = theme.glyphs.search().encode_utf16().collect();
                let old = SelectObject(dc, theme.icon.into());
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(
                    dc,
                    if self.query_focused.get() {
                        p.accent
                    } else {
                        p.text_muted
                    },
                );
                let _ = DrawTextW(
                    dc,
                    &mut glyph,
                    &mut icon_rect,
                    DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
                );
                theme::restore_object(dc, old);
            }

            if let Some(old) = old_bmp {
                let _ = BitBlt(screen_dc, 0, 0, width, height, Some(mem), 0, 0, SRCCOPY);
                SelectObject(mem, old);
            }
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp.into());
            }
            if !mem.is_invalid() {
                let _ = DeleteDC(mem);
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn command(&self, id: usize, event: usize) {
        match id {
            QUERY if event == EN_CHANGE as usize => self.queue_query(),
            SCOPE if event == BN_CLICKED as usize => self.change_scope(),
            library::TASK_PARTITION if event == CBN_SELCHANGE as usize => {
                self.change_task_partition()
            }
            NEW_BROWSE => self.new_browse(None),
            NEW_SEARCH => self.new_search(String::new(), None),
            CLOSE_TAB => {
                let active = self.tabs.borrow().active;
                self.close_at(active);
            }
            TASKS => self.open_tab(Page::Tasks),
            SETTINGS => self.settings(),
            RESET_PANES => {
                if let Err(error) = self.reset_panes() {
                    info(self.hwnd, "无法保存默认布局", &format!("{error:#}"));
                }
            }
            LIBRARY_LOCATION => {
                self.spawn(
                    runtime::request(Action::LibraryInfo),
                    |app, result| match result {
                        Ok(Response::LibraryInfo { path, .. }) => info(
                            app.hwnd,
                            "当前目录库",
                            &crate::library_transfer::display_path(&path),
                        ),
                        Err(error) => info(app.hwnd, "无法读取目录库位置", &format!("{error:#}")),
                        _ => app.status("后台未返回目录库位置"),
                    },
                )
            }
            command @ (LIBRARY_BACKUP | LIBRARY_RESTORE | LIBRARY_MIGRATE | LIBRARY_ROLLBACK) => {
                if command != LIBRARY_BACKUP && self.guard_close() {
                    return;
                }
                let flag = match command {
                    LIBRARY_BACKUP => "--library-backup",
                    LIBRARY_RESTORE => "--library-restore",
                    LIBRARY_MIGRATE => "--library-migrate",
                    _ => "--library-rollback",
                };
                match crate::library_transfer::launch(self.hwnd, flag) {
                    Ok(true) if command == LIBRARY_BACKUP => self.status("已启动目录库备份"),
                    Ok(true) => self.close(true),
                    Ok(false) => (),
                    Err(error) => info(self.hwnd, "目录库维护", &format!("{error:#}")),
                }
            }
            HELP => self.help(),
            ABOUT => self.about(),
            SHORTCUTS => self.shortcuts(),
            REFRESH => self.manual_refresh(),
            REFRESH_DEVICES => self.refresh_assets(true),
            EXIT => self.close(true),
            STATUS => {
                let mut prefs = self.preferences.borrow().clone();
                prefs.show_status_bar = !prefs.show_status_bar;
                self.save_preferences(prefs);
                self.layout();
            }
            PIN => self.toggle_pin(),
            REGISTER | RETRY_PAGE if runtime::deferred() => {
                if let Err(error) = self.start_backend() {
                    info(self.hwnd, "无法启动索引后台", &format!("{error:#}"));
                }
            }
            REGISTER => self.register_partition(),
            RETRY_PAGE => self.manual_refresh(),
            GROUP_ASSETS => self.group_assets(),
            PARTITION_ACTIONS => {
                self.context_menu(library::ASSET_MENU, below_button(self.partition_actions))
            }
            TASK_ACTIONS => self.context_menu(library::TASK_MENU, below_button(self.task_actions)),
            PICK_VOLUME => self.pick_volume(),
            BACK | FORWARD | UP | TAB_POPUP => self.navigate(id),
            FILTER => self.filter_dialog(),
            FILTER_TYPES => self.open_settings_at(1),
            FILTER_ADD => self.add_filter(),
            FILTER_FIRST..=FILTER_LAST => self.select_filter(id - FILTER_FIRST),
            FILTER_BAR => {
                let mut prefs = self.preferences.borrow().clone();
                prefs.show_filter_bar = !prefs.show_filter_bar;
                self.save_preferences(prefs);
                self.layout();
            }
            FOCUS_SEARCH => {
                let file = {
                    let tabs = self.tabs.borrow();
                    matches!(tabs.active().pane, Page::Tasks).then(|| {
                        tabs.items
                            .iter()
                            .rposition(|t| matches!(t.pane, Page::Browse(_) | Page::Search(_)))
                    })
                };
                if let Some(Some(i)) = file {
                    self.activate(i);
                } else if file.is_some() {
                    self.new_browse(None);
                }
                focus(self.query);
                send(self.query, EM_SETSEL, 0, -1);
            }
            SUBMIT => {
                self.pending_input.set(false);
                self.files_submit(true);
            }
            TREE | BREADCRUMBS | PREVIEW => self.change_visibility(id),
            SHOW => self.restore(),
            images::REBUILD_THUMBNAIL => self.rebuild_thumbnail(),
            images::KEEP_THUMBNAIL => self.keep_thumbnail(),
            id if (inspector::INSPECTOR_ACT_BASE..inspector::INSPECTOR_ACT_BASE + 3)
                .contains(&id) =>
            {
                self.trigger_inspector_action(id - inspector::INSPECTOR_ACT_BASE);
            }
            _ => {
                if !self.library_command(id) {
                    self.file_command(id);
                }
            }
        }
    }

    fn key(&self, msg: &MSG) -> bool {
        if ![WM_KEYDOWN, WM_SYSKEYDOWN].contains(&msg.message) {
            return false;
        }
        // SAFETY: Reading current thread key and focus state has no pointer arguments.
        let (ctrl, shift, alt, focus_is_edit) = unsafe {
            (
                GetKeyState(VK_CONTROL.0 as i32) < 0,
                GetKeyState(VK_SHIFT.0 as i32) < 0,
                GetKeyState(VK_MENU.0 as i32) < 0,
                GetFocus() == self.query,
            )
        };
        let key = msg.wParam.0 as u16;
        if focus_is_edit && self.composing.get() {
            return false;
        }
        let command = match (ctrl, shift, alt, key) {
            (true, _, false, k) if k == VK_TAB.0 => {
                let (active, count) = {
                    let t = self.tabs.borrow();
                    (t.active, t.items.len())
                };
                self.activate((active + if shift { count - 1 } else { 1 }) % count);
                return true;
            }
            (true, false, false, 84) => NEW_BROWSE,
            (true, true, false, 70) => NEW_SEARCH,
            (true, false, false, 70) => FOCUS_SEARCH,
            (true, false, false, 87) => CLOSE_TAB,
            (true, false, false, 80) => SETTINGS,
            (true, false, false, 81) => EXIT,
            (true, false, false, 83) => files::EXPORT,
            (true, false, false, 68) => files::BOOKMARK,
            (true, false, false, 73) => files::MATCH_CASE,
            (true, false, false, 66) => files::MATCH_WORD,
            (true, false, false, 85) => files::MATCH_PATH,
            (true, false, false, 82) => files::MATCH_REGEX,
            (true, true, false, 54) => files::DETAILS,
            (true, true, false, 52) => files::SMALL,
            (true, true, false, 51) => files::MEDIUM,
            (true, true, false, 50) => files::LARGE,
            (true, false, false, 65) if !focus_is_edit => files::SELECT_ALL,
            (true, false, false, 67) if !focus_is_edit => files::COPY,
            (true, true, false, 67) => files::COPY_PATH,
            (true, false, false, 86) if !focus_is_edit => files::PASTE,
            (true, false, false, 88) if !focus_is_edit => files::CUT,
            (false, false, false, k) if k == VK_F5.0 => REFRESH,
            (false, false, false, k) if k == VK_F1.0 => HELP,
            (false, false, true, 80) => PREVIEW,
            (false, false, true, k) if k == VK_LEFT.0 => BACK,
            (false, false, true, k) if k == VK_RIGHT.0 => FORWARD,
            (false, false, _, k) if msg.hwnd == self.scope && k == VK_DOWN.0 => SCOPE,
            (false, false, false, k)
                if msg.hwnd == self.scope && (k == VK_RETURN.0 || k == VK_F4.0) =>
            {
                SCOPE
            }
            (false, false, true, k) if k == VK_UP.0 => UP,
            (false, false, false, k)
                if k == VK_BACK.0
                    && !focus_is_edit
                    && msg.hwnd == self.list
                    && matches!(self.tabs.borrow().active().pane, Page::Browse(_)) =>
            {
                UP
            }
            (false, false, true, k) if !focus_is_edit && k == VK_RETURN.0 => files::PROPERTIES,
            (false, false, false, k) if focus_is_edit && k == VK_RETURN.0 => SUBMIT,
            (false, false, false, k) if msg.hwnd == self.list && k == VK_RETURN.0 => files::OPEN,
            (false, shift, false, k) if !focus_is_edit && k == VK_DELETE.0 => {
                if shift {
                    files::DELETE
                } else {
                    files::RECYCLE
                }
            }
            (false, false, false, k) if !focus_is_edit && k == VK_F2.0 => files::RENAME,
            (false, _, false, k) if msg.hwnd == self.list && k == VK_APPS.0 => files::CONTEXT_MENU,
            (false, true, false, k) if msg.hwnd == self.list && k == VK_F10.0 => {
                files::CONTEXT_MENU
            }
            (true, false, false, k) if msg.hwnd == self.list && k == VK_ADD.0 => files::FIT_COLUMNS,
            _ => return false,
        };
        self.command(command, 0);
        true
    }

    fn notification(&self, l: LPARAM) -> Option<isize> {
        // SAFETY: WM_NOTIFY borrows the notification for this call. The source and code determine its type.
        let hdr = unsafe { &*(l.0 as *const NMHDR) };
        if hdr.hwndFrom == self.status && hdr.code == NM_DBLCLK {
            // SAFETY: A status bar sends NMMOUSE with the double-clicked part index.
            if unsafe { &*(l.0 as *const NMMOUSE) }.dwItemSpec == 2 {
                self.select_filter(0);
            }
            return Some(0);
        }
        self.files_notify(hdr, l)
    }

    fn tick(&self) {
        self.files_tick();
        self.watch_indexes();
        self.images_tick();
        if self.preview_due.replace(false) {
            self.update_preview();
            self.update_menu();
        }
        let poll = self.task_refresh.get();
        if poll >= 19 {
            self.task_refresh.set(0);
            self.refresh_assets(false);
        } else {
            self.task_refresh.set(poll + 1);
            let fast_poll =
                matches!(self.tabs.borrow().active().pane, Page::Tasks) || self.has_active_tasks();
            if fast_poll && poll % 6 == 5 {
                self.refresh_tasks();
            }
        }
    }

    fn queue_query(&self) {
        if !self.changing.get()
            && !self.composing.get()
            && matches!(self.tabs.borrow().active().pane, Page::Search(_))
        {
            self.pending_input.set(true);
            // SAFETY: This timer debounces input on the workspace's thread.
            unsafe { SetTimer(Some(self.hwnd), DEBOUNCE, 220, None) };
        }
    }

    fn layout(&self) {
        let mut client = RECT::default();
        // SAFETY: Our root window and writable client rect belong to the current thread.
        if unsafe { GetClientRect(self.hwnd, &mut client) }.is_err() {
            return;
        }
        let (browse, search, home, tasks, tree, crumbs, preview) = {
            let tabs = self.tabs.borrow();
            let tab = tabs.active();
            let browse = match &tab.pane {
                Page::Browse(b) => Some(b),
                _ => None,
            };
            let search = matches!(tab.pane, Page::Search(_));
            let home = matches!(tab.pane, Page::Overview);
            let tasks = matches!(tab.pane, Page::Tasks);
            (
                browse.is_some(),
                search,
                home,
                tasks,
                browse.is_some_and(|b| b.tree),
                browse.is_some_and(|b| b.breadcrumbs),
                (browse.is_some() || search) && tab.preview || home || tasks,
            )
        };
        let toolbar = home || search || browse;
        let filter_bar = (search || browse) && self.preferences.borrow().show_filter_bar;
        let dpi = self.theme.borrow().dpi as i32;
        let px = |n: i32| n * dpi / 96;
        let width = client.right;
        let task_shortcuts = tasks && width >= px(780);

        // 1. Edge-to-edge unified Windows 11 tab strip (row 1).
        let tab_h = px(38);
        place(self.tab_strip, 0, 0, width, tab_h);
        self.ensure_active_tab_visible(self.tabs.borrow().active);

        // 2. Single-row page command bar (row 2).
        let cmd_h = px(44);
        let cmd_bottom = tab_h + cmd_h;
        let prev_cmd_bottom = self.command_bar_bottom.replace(cmd_bottom);
        let btn_h = px(30);
        let cy = tab_h + (cmd_h - btn_h) / 2;
        let pad_x = px(12);
        let gap = px(6);

        for (control, visible) in [
            (self.query, toolbar),
            (self.submit, home || search),
            (self.scope, search),
            (self.filter, search || browse),
            (self.quick_filter, filter_bar),
            (self.register, home),
            (self.group_assets, home),
            (self.partition_actions, home),
            (self.task_actions, tasks),
            (self.task_partition_picker, tasks),
            (self.task_cancel, task_shortcuts),
            (self.task_retry, task_shortcuts),
            (self.task_resume, task_shortcuts),
            (self.back, browse),
            (self.forward, browse),
            (self.up, browse),
            (self.path, browse && crumbs),
            (self.tree, tree),
            (self.splitter_tree, tree),
            (self.splitter_preview, preview),
            (self.preview, preview),
        ] {
            show(control, visible);
        }
        for group in self.task_groups {
            show(group, tasks);
        }

        let mut filter_left = width - pad_x;
        if search || browse {
            let advanced_w = px(100);
            filter_left -= advanced_w;
            place(self.filter, filter_left, cy, advanced_w, btn_h);
            if filter_bar {
                let picker_w = (width / 7).clamp(px(90), px(148));
                filter_left -= gap + picker_w;
                place(self.quick_filter, filter_left, cy, picker_w, btn_h);
            }
        }
        let mut query_frame = RECT::default();
        if home {
            let reg_w = if runtime::deferred() {
                px(144)
            } else {
                px(106)
            };
            let act_w = px(72);
            let grp_w = px(96);
            let sub_w = px(68);
            let mut rx = width - pad_x;
            rx -= reg_w;
            place(self.register, rx, cy, reg_w, btn_h);
            rx -= gap + act_w;
            place(self.partition_actions, rx, cy, act_w, btn_h);
            rx -= gap + grp_w;
            place(self.group_assets, rx, cy, grp_w, btn_h);
            rx -= px(10) + sub_w;
            place(self.submit, rx, cy, sub_w, btn_h);
            query_frame = RECT {
                left: pad_x,
                top: cy,
                right: (rx - gap).max(pad_x + px(120)),
                bottom: cy + btn_h,
            };
        } else if search {
            let scope_w = px(124);
            let sub_w = px(68);
            place(self.scope, pad_x, cy, scope_w, btn_h);
            let query_left = pad_x + scope_w + gap;
            let rx = filter_left - gap - sub_w;
            place(self.submit, rx, cy, sub_w, btn_h);
            query_frame = RECT {
                left: query_left,
                top: cy,
                right: (rx - gap).max(query_left + px(120)),
                bottom: cy + btn_h,
            };
        } else if browse {
            // Single-row Win11 File Explorer bar: [← → ↑] [Breadcrumbs Address Bar] [Search] [Filter]
            let nav_w = px(30);
            let nav_gap = px(2);
            let mut lx = pad_x;
            for btn in [self.back, self.forward, self.up] {
                place(btn, lx, cy, nav_w, btn_h);
                lx += nav_w + nav_gap;
            }
            lx += px(6);
            let mut rx = filter_left;
            let search_w = if crumbs {
                (width / 4)
                    .clamp(px(144), px(300))
                    .min(rx - lx - 2 * gap - px(120))
            } else {
                (rx - gap - lx).max(px(160))
            };
            rx -= gap + search_w;
            query_frame = RECT {
                left: rx.max(lx),
                top: cy,
                right: (rx + search_w).max(lx),
                bottom: cy + btn_h,
            };
            if crumbs {
                let path_w = (query_frame.left - gap - lx).max(px(120));
                place(self.path, lx, cy, path_w, btn_h);
            }
        } else if tasks {
            self.update_task_filter_controls();
            let widths = [px(104), px(74), px(88), px(74)];
            let mut lx = pad_x;
            for (i, group) in self.task_groups.into_iter().enumerate() {
                place(group, lx, cy, widths[i], btn_h);
                lx += widths[i] + px(2);
            }
            lx += px(8);
            let more_w = px(68);
            let res_w = px(82);
            let ret_w = px(56);
            let can_w = px(56);
            let mut rx = width - pad_x;
            rx -= more_w;
            place(self.task_actions, rx, cy, more_w, btn_h);
            if task_shortcuts {
                rx -= px(4) + res_w;
                place(self.task_resume, rx, cy, res_w, btn_h);
                rx -= px(4) + ret_w;
                place(self.task_retry, rx, cy, ret_w, btn_h);
                rx -= px(4) + can_w;
                place(self.task_cancel, rx, cy, can_w, btn_h);
            }
            let picker_w = (rx - px(10) - lx).clamp(px(110), px(200));
            place(self.task_partition_picker, lx, cy, picker_w, px(220));
            align_combo(self.task_partition_picker, btn_h);
        }

        let prev_query_frame = self.query_frame.replace(query_frame);
        if toolbar && query_frame.right > query_frame.left {
            // Vertically center single-line EDIT inside the Win11 rounded box with left icon padding.
            let edit_h = px(18);
            let edit_y = query_frame.top + (query_frame.bottom - query_frame.top - edit_h) / 2;
            place(
                self.query,
                query_frame.left + px(28),
                edit_y,
                (query_frame.right - query_frame.left - px(36)).max(px(40)),
                edit_h,
            );
        }

        // 3. Native multi-part status bar at the bottom.
        let show_status = self.preferences.borrow().show_status_bar;
        show(self.status, show_status);
        let status_h = if show_status { px(24) } else { 0 };
        if show_status {
            place(self.status, 0, client.bottom - status_h, width, status_h);
            if self.status_parts_width.replace(width) != width {
                let right_w = px(240).min((width / 3).max(px(120)));
                let filter = text(self.quick_filter);
                let filtered = (search || browse) && filter != "全部";
                let filter_w = if filtered { px(140).min(width / 5) } else { 0 };
                let parts = [
                    width - right_w - filter_w,
                    if filtered { width - filter_w } else { -1 },
                    -1,
                ];
                send(
                    self.status,
                    SB_SETPARTS,
                    if filtered { 3 } else { 2 },
                    parts.as_ptr() as isize,
                );
                if filtered {
                    let label = HSTRING::from(format!(" {filter}"));
                    send(self.status, SB_SETTEXTW, 2, label.as_ptr() as isize);
                }
                let left_text = self.status_left.borrow().clone();
                if !left_text.is_empty() {
                    let label = HSTRING::from(format!(" {left_text}"));
                    send(self.status, SB_SETTEXTW, 0, label.as_ptr() as isize);
                }
                let right_text = self.status_right.borrow().clone();
                if !right_text.is_empty() {
                    let label = HSTRING::from(format!(" {right_text}"));
                    send(self.status, SB_SETTEXTW, 1, label.as_ptr() as isize);
                }
            }
        } else {
            self.status_parts_width.set(0);
        }

        // 4. Content panes separated by draggable vertical splitters.
        let content_top = cmd_bottom;
        let content_bottom = (client.bottom - status_h).max(content_top);
        let content_h = content_bottom - content_top;
        let logical_w = width * 96 / dpi.max(96);
        let (logical_tree, logical_preview) = {
            let prefs = self.layout_prefs.borrow();
            theme::clamp_pane_widths(
                logical_w,
                tree,
                preview,
                prefs.tree_width,
                prefs.preview_width,
                5,
            )
        };
        let splitter_w = px(5);
        let tree_w = px(logical_tree);
        let preview_w = px(logical_preview);

        let mut list_left = 0;
        if tree {
            place(self.tree, 0, content_top, tree_w, content_h);
            place(
                self.splitter_tree,
                tree_w,
                content_top,
                splitter_w,
                content_h,
            );
            list_left = tree_w + splitter_w;
        }

        let mut list_right = width;
        let next_preview_area = if preview {
            let preview_left = (width - preview_w).max(list_left);
            place(
                self.splitter_preview,
                (preview_left - splitter_w).max(list_left),
                content_top,
                splitter_w,
                content_h,
            );
            list_right = (preview_left - splitter_w).max(list_left);
            RECT {
                left: preview_left,
                top: content_top,
                right: width,
                bottom: content_bottom,
            }
        } else {
            RECT::default()
        };
        let prev_preview_area = self.preview_area.replace(next_preview_area);
        self.layout_inspector_actions();

        place(
            self.list,
            list_left,
            content_top,
            (list_right - list_left).max(0),
            content_h,
        );
        if home || tasks {
            self.fit_summary_columns(tasks, list_right - list_left);
        }
        let center = (list_left + list_right) / 2;
        let text_top = content_top + (content_h / 2 - px(64)).max(px(34));
        place(
            self.empty_text,
            list_left + px(10),
            text_top,
            (list_right - list_left - px(20)).max(1),
            px(68),
        );
        place(
            self.retry_page,
            center - px(73),
            text_top + px(74),
            px(146),
            px(32),
        );
        if prev_cmd_bottom != cmd_bottom
            || prev_query_frame != query_frame
            || prev_preview_area != next_preview_area
        {
            chrome::invalidate(self.hwnd);
        }
    }

    pub(super) fn set_status_left(&self, text: &str) {
        let mut current = self.status_left.borrow_mut();
        if *current == text {
            return;
        }
        current.clear();
        current.push_str(text);
        drop(current);
        let label = HSTRING::from(format!(" {text}"));
        send(self.status, SB_SETTEXTW, 0, label.as_ptr() as isize);
    }

    pub(super) fn set_status_right(&self, text: &str) {
        let mut current = self.status_right.borrow_mut();
        if *current == text {
            return;
        }
        current.clear();
        current.push_str(text);
        drop(current);
        let label = HSTRING::from(format!(" {text}"));
        send(self.status, SB_SETTEXTW, 1, label.as_ptr() as isize);
    }

    fn show_empty_message(&self) {
        let tabs = self.tabs.borrow();
        let tab = tabs.active();
        let message = tab.empty_message();
        let deferred = runtime::deferred();
        if let Some((text, _)) = &message {
            set_text(
                self.empty_text,
                if deferred {
                    "索引后台尚未启动"
                } else {
                    text
                },
            );
            set_text(
                self.retry_page,
                if deferred {
                    "启动索引后台"
                } else {
                    "重试"
                },
            );
        }
        show(self.list, message.is_none());
        show(self.empty_text, message.is_some());
        show(
            self.retry_page,
            message.is_some_and(|(_, retry)| retry || deferred),
        );
        set_text(
            self.register,
            if deferred {
                "启动索引后台"
            } else {
                "登记分区"
            },
        );
    }

    fn start_backend(&self) -> Result<()> {
        let Some(session) = self
            .session
            .borrow_mut()
            .as_mut()
            .map(runtime::Session::resume)
        else {
            return Ok(());
        };
        if !session? {
            return Ok(());
        }
        let config = self.config_path.borrow().parent().unwrap().to_owned();
        let path = runtime::preferences_path(&config)?;
        let prefs = preferences::read(&path)?;
        *self.config_path.borrow_mut() = path;
        *self.preferences.borrow_mut() = prefs;
        self.apply_theme();
        self.show_empty_message();
        self.layout();
        self.refresh_assets(true);
        let retry = matches!(
            self.tabs.borrow().active().pane,
            Page::Search(_) | Page::Browse(_)
        );
        self.restore_browsers();
        if retry {
            self.refresh_current();
        }
        Ok(())
    }

    pub(super) fn refresh_status_right(&self) {
        if !self.images.batch_line.borrow().is_empty() {
            return;
        }
        let snapshot = self.snapshot.borrow();
        let count = snapshot.assets.len();
        let syncing =
            library::status_sync_count(&self.tasks.borrow(), stashfinder_core::assets::now());
        let summary = if runtime::deferred()
            || count == 0 && (snapshot.error.is_some() || snapshot.busy || snapshot.version == 0)
        {
            "登记数量未知".into()
        } else if count == 0 {
            "尚未登记分区".into()
        } else if syncing > 0 {
            format!("{syncing} 个分区同步中")
        } else {
            String::new()
        };
        self.set_status_right(&summary);
    }

    fn status(&self, text: &str) {
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        if tab.empty_message().is_none() {
            tab.status = text.into();
        }
        drop(tabs);
        self.set_status_left(text);
    }

    fn close(&self, force: bool) {
        if self.guard_close() {
            return;
        }
        // SAFETY: Capture normal placement before hiding or destroying the workspace.
        unsafe {
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if IsWindowVisible(self.hwnd).as_bool()
                && GetWindowPlacement(self.hwnd, &mut placement).is_ok()
            {
                let rect = placement.rcNormalPosition;
                if let Some(info) = monitor_info(MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST)) {
                    // Normal placement is in workspace coordinates; window creation uses screen coordinates.
                    let mut prefs = self.layout_prefs.borrow_mut();
                    prefs.window_x = Some(rect.left + (info.rcWork.left - info.rcMonitor.left));
                    prefs.window_y = Some(rect.top + (info.rcWork.top - info.rcMonitor.top));
                    prefs.window_width = Some(rect.right - rect.left);
                    prefs.window_height = Some(rect.bottom - rect.top);
                    prefs.maximized = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
                        || (placement.showCmd == SW_SHOWMINIMIZED.0 as u32
                            && placement.flags.contains(WPF_RESTORETOMAXIMIZED));
                    let _ = prefs.save();
                }
            }
        }
        if self.tray && !force {
            show(self.hwnd, false);
        } else {
            if !runtime::deferred() {
                let path = self.config_path.borrow().with_extension("tabs.json");
                let top = self.visible_range().0;
                self.tabs.borrow_mut().active_mut().top = top;
                let saved = self
                    .tabs
                    .borrow()
                    .save_workspace(&path, self.preferences.borrow().restore_tabs);
                if let Err(error) = saved {
                    info(self.hwnd, "无法保存浏览标签", &format!("{error:#}"));
                }
            }
            // SAFETY: The root window is owned by this thread.
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }

    fn tray_icon(&self, add: bool) -> Result<()> {
        use windows::Win32::UI::Shell::*;
        // SAFETY: The notification icon has a single owner and a same-process callback.
        unsafe {
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: TRAY,
                hIcon: LoadIconW(Some(instance()?), PCWSTR(32512_usize as *const _))
                    .or_else(|_| LoadIconW(None, IDI_APPLICATION))?,
                ..Default::default()
            };
            for (n, c) in data
                .szTip
                .iter_mut()
                .zip("StashFinder 便携版".encode_utf16())
            {
                *n = c;
            }
            Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data).ok()?;
        }
        Ok(())
    }

    fn restore(&self) {
        // SAFETY: Only our application's window is shown and brought forward.
        unsafe {
            let command = if IsIconic(self.hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(self.hwnd, command);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    fn toggle_pin(&self) {
        let pin = !self.pinned.get();
        // SAFETY: Only changes the z order of our own window.
        let result = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(if pin { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        match result {
            Ok(()) => self.pinned.set(pin),
            Err(e) => self.status(&format!("无法切换置顶：{e}")),
        }
    }

    fn context_menu(&self, items: &[(usize, &str)], point: Option<POINT>) {
        if let Some(id) = self.choose_context_menu(items, point) {
            self.command(id, 0);
        }
    }

    fn choose_context_menu(&self, items: &[(usize, &str)], point: Option<POINT>) -> Option<usize> {
        self.choose_menu(items, point, None)
    }

    fn choose_menu(
        &self,
        items: &[(usize, &str)],
        point: Option<POINT>,
        checked: Option<usize>,
    ) -> Option<usize> {
        if items.is_empty() {
            return None;
        }
        // SAFETY: The temporary menu and all labels live through the Win32 modal popup.
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            for &(id, name) in items {
                let flags = if id == 0 {
                    MF_SEPARATOR
                } else if Some(id) == checked {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                let _ = AppendMenuW(menu, flags, id, &HSTRING::from(name));
            }
            let point = point.unwrap_or_else(|| {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                p
            });
            let _ = SetForegroundWindow(self.hwnd);
            let result = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                self.hwnd,
                None,
            )
            .0;
            let _ = DestroyMenu(menu);
            (result > 0).then_some(result as usize)
        }
    }
}
