use super::{controls::*, dialogs, theme::*, *};
use crate::{
    preferences::{Category, FilterPreset, Preferences},
    visuals,
};
use anyhow::{Context, Result, ensure};
use stashfinder_core::{
    file_operations::ThumbnailTypes,
    search::{FileFilter, QueryOptions, Range, SortField},
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint,
    HFONT, PAINTSTRUCT, SelectObject, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};

// Shared control IDs for the unified Settings modal.
pub(super) const SETTINGS_NAV_ID: usize = 10;
const S_GEN_INCLUDE_PATH: usize = 100;
const S_GEN_ONLINE_ONLY: usize = 101;
const S_GEN_HISTORY: usize = 102;
const S_GEN_FILTER: usize = 103;
const S_GEN_STATUS: usize = 104;
const S_GEN_PREVIEW: usize = 105;
const S_GEN_VIEW: usize = 106;
const S_GEN_RESET: usize = 107;

const S_CAT_LIST: usize = 110;
const S_CAT_ADD: usize = 111;
const S_CAT_EDIT: usize = 112;
const S_CAT_REMOVE: usize = 113;
const S_CAT_RESET: usize = 114;

const S_PRE_LIST: usize = 120;
const S_PRE_ADD: usize = 121;
const S_PRE_EDIT: usize = 122;
const S_PRE_REMOVE: usize = 123;

const S_KEY_LIST: usize = 130;

const S_SYNC_AUTO: usize = 140;
const S_SYNC_NOTE: usize = 141;

const S_CACHE_STATS: usize = 150;
const S_CACHE_LIMIT: usize = 151;
const S_CACHE_UNLIMITED: usize = 152;
const S_CACHE_IMAGES: usize = 153;
const S_CACHE_VIDEOS: usize = 154;
const S_CACHE_DOCS: usize = 155;
const S_CACHE_EXTS: usize = 156;
const S_CACHE_CLEAR: usize = 157;

const S_ABOUT_TEXT: usize = 160;
const S_ABOUT_EXIT: usize = 161;

// Control IDs for the single-window Filter dialog.
const F_PRESET: usize = 200;
const F_SAVE_PRESET: usize = 201;
const F_CLEAR: usize = 202;
const F_KIND: usize = 203;
const F_EXT: usize = 204;
const F_VEXT: usize = 205;
const F_SIZE_MIN: usize = 206;
const F_SIZE_MAX: usize = 207;
const F_MOD_MIN: usize = 208;
const F_MOD_MAX: usize = 209;
const F_CRE_MIN: usize = 210;
const F_CRE_MAX: usize = 211;
const F_NAMES_ONLY: usize = 212;
const F_MATCH: usize = 213;
const F_CASE: usize = 214;
const F_DUP: usize = 215;
const F_ONLINE: usize = 216;
const F_HISTORY: usize = 217;
const F_SORT: usize = 218;
const F_DESC: usize = 219;

// Control IDs for Reference & Bookmark dialogs.
const REF_LIST: usize = 300;
const REF_COPY: usize = 301;
const BM_LIST: usize = 310;
const BM_OPEN: usize = 311;
const BM_RENAME: usize = 312;
const BM_REMOVE: usize = 313;

pub(super) const SETTINGS_PAGES: [&str; 7] = [
    "常用",
    "文件分类",
    "筛选预设",
    "快捷键",
    "索引与同步",
    "图片缓存",
    "关于与诊断",
];

#[derive(Clone)]
pub(super) struct CacheDraft {
    pub limit_gb_text: String,
    pub unlimited: bool,
    pub images: bool,
    pub videos: bool,
    pub documents: bool,
    pub extensions_text: String,
    pub initial_limit_bytes: Option<u64>,
    pub initial_types: ThumbnailTypes,
    pub summary: String,
}

#[derive(Clone)]
pub(super) struct SettingsInit {
    pub prefs: Preferences,
    pub auto_update: Result<bool, String>,
    pub cache: Result<CacheDraft, String>,
    pub about_lines: Vec<String>,
    pub initial_page: usize,
}

pub(super) struct SettingsOutcome {
    pub prefs_changed: bool,
    pub auto_changed: bool,
    pub cache_changed: bool,
    pub exit_requested: bool,
}

#[repr(C, align(4))]
struct DialogTemplate(DLGTEMPLATE, [u16; 3]);

fn blank_template() -> DialogTemplate {
    DialogTemplate(
        DLGTEMPLATE {
            style: WS_POPUP.0
                | WS_CAPTION.0
                | WS_SYSMENU.0
                | DS_MODALFRAME as u32
                | DS_CENTER as u32,
            dwExtendedStyle: 0,
            cdit: 0,
            x: 0,
            y: 0,
            cx: 320,
            cy: 220,
        },
        [0; 3],
    )
}

fn size_and_center_dialog(hwnd: HWND, logical_w: i32, logical_h: i32) -> (u32, i32, i32) {
    // SAFETY: Queries the live modal dialog's DPI and centers it over its owner window.
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96);
        let cw = logical_w * dpi as i32 / 96;
        let ch = logical_h * dpi as i32 / 96;
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
        let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        let _ = AdjustWindowRectExForDpi(&mut frame, style, false, ex, dpi);
        let win_w = frame.right - frame.left;
        let win_h = frame.bottom - frame.top;
        let mut x = 100;
        let mut y = 80;
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            let mut own = RECT::default();
            if GetWindowRect(owner, &mut own).is_ok() {
                x = own.left + ((own.right - own.left) - win_w) / 2;
                y = own.top + ((own.bottom - own.top) - win_h) / 2;
            }
        }
        let _ = SetWindowPos(hwnd, None, x.max(16), y.max(16), win_w, win_h, SWP_NOZORDER);
        (dpi, cw, ch)
    }
}

#[allow(clippy::too_many_arguments)]
fn make_ctrl(
    parent: HWND,
    id: usize,
    class: PCWSTR,
    label: &str,
    style: u32,
    font: HFONT,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<HWND> {
    let hwnd = child(parent, id, class, label, style, false)?;
    set_font(hwnd, font);
    place(hwnd, x, y, w, h);
    Ok(hwnd)
}

fn lv_insert_col(list: HWND, col: usize, title: &str, width: i32) {
    let text = HSTRING::from(title);
    let column = LVCOLUMNW {
        mask: LVCF_TEXT | LVCF_WIDTH,
        pszText: PWSTR(text.as_ptr().cast_mut()),
        cx: width,
        ..Default::default()
    };
    send(list, LVM_INSERTCOLUMNW, col, (&raw const column) as isize);
}

fn lv_add_row(list: HWND, row: usize, cols: &[&str]) {
    if cols.is_empty() {
        return;
    }
    let first = HSTRING::from(cols[0]);
    let mut item = LVITEMW {
        mask: LVIF_TEXT,
        iItem: row as i32,
        pszText: PWSTR(first.as_ptr().cast_mut()),
        ..Default::default()
    };
    send(list, LVM_INSERTITEMW, 0, (&raw const item) as isize);
    for (sub, value) in cols.iter().enumerate().skip(1) {
        let text = HSTRING::from(*value);
        item.iSubItem = sub as i32;
        item.pszText = PWSTR(text.as_ptr().cast_mut());
        send(list, LVM_SETITEMTEXTW, row, (&raw const item) as isize);
    }
}

fn lv_selected(list: HWND) -> Option<usize> {
    usize::try_from(send(
        list,
        LVM_GETNEXTITEM,
        usize::MAX,
        LVNI_SELECTED as isize,
    ))
    .ok()
}

// ---------------------------------------------------------------------------
// 1. Unified Multi-Page Settings Dialog (shared draft + atomic validation)
// ---------------------------------------------------------------------------

struct SettingsDialog<'a> {
    app: &'a Desktop,
    original_prefs: Preferences,
    draft_prefs: Preferences,
    auto_initial: Result<bool, String>,
    auto_draft: Option<bool>,
    cache_initial: Result<CacheDraft, String>,
    cache_draft: Option<CacheDraft>,
    about_lines: Vec<String>,
    active_page: usize,
    nav: HWND,
    page_title: HWND,
    pages: [Vec<HWND>; 7],
    filter_choices: Vec<(Option<String>, String)>,
    font: HFONT,
    title_font: HFONT,
    nav_width: i32,
    footer_top: i32,
    outcome: Option<SettingsOutcome>,
}

impl Desktop {
    pub(super) fn open_settings_dialog(&self, init: SettingsInit) -> Option<SettingsOutcome> {
        let auto_draft = init.auto_update.as_ref().ok().copied();
        let cache_draft = init.cache.as_ref().ok().cloned();
        let mut state = SettingsDialog {
            app: self,
            original_prefs: init.prefs.clone(),
            draft_prefs: init.prefs,
            auto_initial: init.auto_update,
            auto_draft,
            cache_initial: init.cache,
            cache_draft,
            about_lines: init.about_lines,
            active_page: init.initial_page.min(SETTINGS_PAGES.len() - 1),
            nav: HWND::default(),
            page_title: HWND::default(),
            pages: Default::default(),
            filter_choices: vec![],
            font: HFONT::default(),
            title_font: HFONT::default(),
            nav_width: 0,
            footer_top: 0,
            outcome: None,
        };
        let template = blank_template();
        let Ok(hinstance) = instance() else {
            return None;
        };
        // SAFETY: Stack template and `state` outlive the synchronous modal message loop.
        let result = unsafe {
            DialogBoxIndirectParamW(
                Some(hinstance),
                &template.0,
                Some(self.hwnd),
                Some(settings_proc),
                LPARAM((&raw mut state) as isize),
            )
        };
        if result == -1 {
            self.status("无法打开设置窗口");
            return None;
        }
        state.outcome
    }
}

unsafe extern "system" fn settings_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    // SAFETY: `GWLP_USERDATA` stores the live `&mut SettingsDialog` for this modal session.
    unsafe {
        match message {
            WM_INITDIALOG => {
                let dlg = &mut *(l.0 as *mut SettingsDialog<'_>);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0);
                if init_settings_dialog(hwnd, dlg).is_err() {
                    let _ = EndDialog(hwnd, 0);
                }
                1
            }
            WM_PAINT => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsDialog<'_>;
                if !ptr.is_null() {
                    let dlg = &*ptr;
                    let mut ps = PAINTSTRUCT::default();
                    let mut client = RECT::default();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let _ = GetClientRect(hwnd, &mut client);
                    let p = LIGHT;
                    fill_solid(
                        dc,
                        RECT {
                            left: 0,
                            top: 0,
                            right: dlg.nav_width,
                            bottom: dlg.footer_top,
                        },
                        p.tab_strip_bg,
                    );
                    fill_solid(
                        dc,
                        RECT {
                            left: dlg.nav_width,
                            top: 0,
                            right: client.right,
                            bottom: dlg.footer_top,
                        },
                        p.content_bg,
                    );
                    fill_solid(
                        dc,
                        RECT {
                            left: 0,
                            top: dlg.footer_top,
                            right: client.right,
                            bottom: client.bottom,
                        },
                        p.chrome_bg,
                    );
                    draw_line(
                        dc,
                        dlg.nav_width,
                        0,
                        dlg.nav_width,
                        dlg.footer_top,
                        p.border,
                    );
                    draw_line(
                        dc,
                        0,
                        dlg.footer_top,
                        client.right,
                        dlg.footer_top,
                        p.border,
                    );
                    let _ = EndPaint(hwnd, &ps);
                    return 1;
                }
                0
            }
            WM_CTLCOLORSTATIC => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsDialog<'_>;
                if !ptr.is_null() {
                    let dlg = &*ptr;
                    let dc = windows::Win32::Graphics::Gdi::HDC(w.0 as *mut _);
                    let theme = dlg.app.theme.borrow();
                    SetTextColor(dc, theme.palette.text);
                    SetBkColor(dc, theme.palette.content_bg);
                    return theme.content_brush.0 as isize;
                }
                0
            }
            WM_DRAWITEM => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsDialog<'_>;
                if !ptr.is_null() && w.0 == SETTINGS_NAV_ID {
                    let dlg = &*ptr;
                    let dis = &*(l.0 as *const DRAWITEMSTRUCT);
                    let index = dis.itemID as usize;
                    if let Some(&label) = SETTINGS_PAGES.get(index) {
                        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                        let px = |n: i32| n * dpi / 96;
                        let p = LIGHT;
                        let selected = (dis.itemState.0 & ODS_SELECTED.0) != 0;
                        fill_solid(dis.hDC, dis.rcItem, p.tab_strip_bg);
                        if selected {
                            let pill = RECT {
                                left: dis.rcItem.left + px(2),
                                top: dis.rcItem.top + px(2),
                                right: dis.rcItem.right - px(2),
                                bottom: dis.rcItem.bottom - px(2),
                            };
                            draw_rounded_box(dis.hDC, pill, px(5), p.hover_tab, None);
                            let bar = RECT {
                                left: pill.left + px(2),
                                top: pill.top + px(7),
                                right: pill.left + px(5),
                                bottom: pill.bottom - px(7),
                            };
                            draw_rounded_box(dis.hDC, bar, px(1), p.accent, None);
                        }
                        let mut text_rect = RECT {
                            left: dis.rcItem.left + px(16),
                            top: dis.rcItem.top,
                            right: dis.rcItem.right - px(8),
                            bottom: dis.rcItem.bottom,
                        };
                        let mut wide: Vec<u16> = label.encode_utf16().collect();
                        let font = if selected {
                            dlg.app.theme.borrow().semibold
                        } else {
                            dlg.font
                        };
                        let old = SelectObject(dis.hDC, font.into());
                        SetBkMode(dis.hDC, TRANSPARENT);
                        SetTextColor(dis.hDC, if selected { p.text } else { p.text_muted });
                        let _ = DrawTextW(
                            dis.hDC,
                            &mut wide,
                            &mut text_rect,
                            DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX,
                        );
                        SelectObject(dis.hDC, old);
                    }
                    return 1;
                }
                0
            }
            WM_CTLCOLORLISTBOX => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsDialog<'_>;
                if !ptr.is_null() && HWND(l.0 as *mut _) == (*ptr).nav {
                    let dlg = &*ptr;
                    let dc = windows::Win32::Graphics::Gdi::HDC(w.0 as *mut _);
                    let theme = dlg.app.theme.borrow();
                    SetTextColor(dc, theme.palette.text);
                    SetBkColor(dc, theme.palette.tab_strip_bg);
                    return theme.tab_strip_brush.0 as isize;
                }
                0
            }
            WM_COMMAND => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsDialog<'_>;
                if ptr.is_null() {
                    return 0;
                }
                let dlg = &mut *ptr;
                let id = w.0 & 0xffff;
                let event = w.0 >> 16;
                if id == SETTINGS_NAV_ID && event == LBN_SELCHANGE as usize {
                    let sel = send(dlg.nav, LB_GETCURSEL, 0, 0).max(0) as usize;
                    if sel < SETTINGS_PAGES.len() && sel != dlg.active_page {
                        sync_settings_from_controls(hwnd, dlg);
                        switch_settings_page(dlg, sel);
                    }
                    return 1;
                }
                match id {
                    x if x == IDOK.0 as usize => {
                        sync_settings_from_controls(hwnd, dlg);
                        if commit_settings_draft(hwnd, dlg) {
                            let _ = EndDialog(hwnd, 1);
                        }
                        1
                    }
                    x if x == IDCANCEL.0 as usize => {
                        let _ = EndDialog(hwnd, 0);
                        1
                    }
                    S_GEN_RESET => {
                        let defaults = Preferences::default();
                        dlg.draft_prefs = Preferences {
                            categories: dlg.draft_prefs.categories.clone(),
                            filter_presets: dlg.draft_prefs.filter_presets.clone(),
                            search_bookmarks: dlg.draft_prefs.search_bookmarks.clone(),
                            collapsed: dlg.draft_prefs.collapsed,
                            start_page: dlg.draft_prefs.start_page.clone(),
                            ..defaults
                        };
                        load_general_controls(hwnd, dlg);
                        1
                    }
                    S_CAT_ADD => {
                        edit_category_in_draft(hwnd, dlg, None);
                        1
                    }
                    S_CAT_EDIT => {
                        if let Ok(list) = GetDlgItem(Some(hwnd), S_CAT_LIST as i32)
                            && let Some(row) = lv_selected(list)
                        {
                            edit_category_in_draft(hwnd, dlg, Some(row));
                        }
                        1
                    }
                    S_CAT_REMOVE => {
                        if let Ok(list) = GetDlgItem(Some(hwnd), S_CAT_LIST as i32)
                            && let Some(row) = lv_selected(list)
                            && row < dlg.draft_prefs.categories.len()
                            && confirm(
                                hwnd,
                                "移除分类",
                                &format!("移除「{}」？", dlg.draft_prefs.categories[row].name),
                            )
                        {
                            dlg.draft_prefs.categories.remove(row);
                            refresh_category_list(hwnd, dlg);
                            refresh_general_filter_choices(hwnd, dlg);
                        }
                        1
                    }
                    S_CAT_RESET => {
                        dlg.draft_prefs.categories = Preferences::default().categories;
                        refresh_category_list(hwnd, dlg);
                        refresh_general_filter_choices(hwnd, dlg);
                        1
                    }
                    S_PRE_ADD => {
                        edit_preset_in_draft(hwnd, dlg, None);
                        1
                    }
                    S_PRE_EDIT => {
                        if let Ok(list) = GetDlgItem(Some(hwnd), S_PRE_LIST as i32)
                            && let Some(row) = lv_selected(list)
                        {
                            edit_preset_in_draft(hwnd, dlg, Some(row));
                        }
                        1
                    }
                    S_PRE_REMOVE => {
                        if let Ok(list) = GetDlgItem(Some(hwnd), S_PRE_LIST as i32)
                            && let Some(row) = lv_selected(list)
                            && row < dlg.draft_prefs.filter_presets.len()
                            && confirm(
                                hwnd,
                                "移除预设",
                                &format!("移除「{}」？", dlg.draft_prefs.filter_presets[row].name),
                            )
                        {
                            dlg.draft_prefs.filter_presets.remove(row);
                            refresh_preset_list(hwnd, dlg);
                            refresh_general_filter_choices(hwnd, dlg);
                        }
                        1
                    }
                    S_CACHE_UNLIMITED => {
                        if let (Ok(chk), Ok(edit)) = (
                            GetDlgItem(Some(hwnd), S_CACHE_UNLIMITED as i32),
                            GetDlgItem(Some(hwnd), S_CACHE_LIMIT as i32),
                        ) {
                            enable(edit, !checked(chk));
                        }
                        1
                    }
                    S_CACHE_CLEAR => {
                        if confirm(
                            hwnd,
                            "清空图片缓存",
                            "删除图片缓存中的缩略图？离线图片需要重新生成后才能预览。",
                        ) {
                            let visuals = dlg.app.visuals.clone();
                            let paths = dlg.app.visual_paths();
                            let res = dlg.app.runtime.block_on(async move {
                                visuals::cache_clear(&visuals, paths, |_| {}).await
                            });
                            match res {
                                Ok(_) => {
                                    if let Ok(st) = GetDlgItem(Some(hwnd), S_CACHE_STATS as i32) {
                                        set_text(st, "已清空本地图片缓存（0 项 · 0.00 GB）");
                                    }
                                    if let Some(c) = dlg.cache_draft.as_mut() {
                                        c.summary = "已清空本地图片缓存（0 项 · 0.00 GB）".into();
                                    }
                                }
                                Err(e) => info(hwnd, "清空图片缓存失败", &e),
                            }
                        }
                        1
                    }
                    S_ABOUT_EXIT => {
                        dlg.outcome = Some(SettingsOutcome {
                            prefs_changed: false,
                            auto_changed: false,
                            cache_changed: false,
                            exit_requested: true,
                        });
                        let _ = EndDialog(hwnd, 1);
                        1
                    }
                    _ => 0,
                }
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsDialog<'_>;
                if !ptr.is_null() {
                    let dlg = &mut *ptr;
                    for f in [dlg.font, dlg.title_font] {
                        if !f.is_invalid() {
                            let _ = DeleteObject(f.into());
                        }
                    }
                    dlg.font = HFONT::default();
                    dlg.title_font = HFONT::default();
                }
                0
            }
            _ => 0,
        }
    }
}

fn init_settings_dialog(hwnd: HWND, dlg: &mut SettingsDialog<'_>) -> Result<()> {
    set_text(hwnd, "设置 · StashFinder");
    let (dpi, cw, ch) = size_and_center_dialog(hwnd, 760, 520);
    let px = |n: i32| n * dpi as i32 / 96;
    dlg.font = create_message_font(dpi);
    dlg.title_font = {
        let mut lf = windows::Win32::Graphics::Gdi::LOGFONTW::default();
        // SAFETY: Reads font descriptor from our freshly created message font.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::GetObjectW(
                dlg.font.into(),
                size_of::<windows::Win32::Graphics::Gdi::LOGFONTW>() as i32,
                Some((&raw mut lf).cast()),
            );
            lf.lfWeight = 600;
            lf.lfHeight = -((16 * dpi as i32 + 48) / 96);
            windows::Win32::Graphics::Gdi::CreateFontIndirectW(&lf)
        }
    };
    let font = dlg.font;
    dlg.nav_width = px(174);
    dlg.footer_top = ch - px(52);

    // Left Navigation Rail (owner-draw Win11 LISTBOX ID 10 with 7 items).
    dlg.nav = make_ctrl(
        hwnd,
        SETTINGS_NAV_ID,
        w!("LISTBOX"),
        "",
        WS_TABSTOP.0
            | LBS_NOTIFY as u32
            | LBS_NOINTEGRALHEIGHT as u32
            | LBS_OWNERDRAWFIXED as u32
            | LBS_HASSTRINGS as u32,
        font,
        px(10),
        px(14),
        dlg.nav_width - px(20),
        dlg.footer_top - px(28),
    )?;
    send(dlg.nav, LB_SETITEMHEIGHT, 0, px(36) as isize);
    for label in SETTINGS_PAGES {
        let wide = HSTRING::from(label);
        send(dlg.nav, LB_ADDSTRING, 0, wide.as_ptr() as isize);
    }
    send(dlg.nav, LB_SETCURSEL, dlg.active_page, 0);

    // Right page title header.
    let rx = dlg.nav_width + px(22);
    let rw = cw - rx - px(22);
    dlg.page_title = make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        SETTINGS_PAGES[dlg.active_page],
        0,
        dlg.title_font,
        rx,
        px(16),
        rw,
        px(28),
    )?;

    let top_y = px(54);

    // --- Page 0: General ---
    {
        let mut y = top_y;
        let mut add_chk = |id, label| -> Result<HWND> {
            let h = make_ctrl(
                hwnd,
                id,
                w!("BUTTON"),
                label,
                WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
                font,
                rx,
                y,
                rw,
                px(24),
            )?;
            y += px(30);
            Ok(h)
        };
        let p0 = &mut dlg.pages[0];
        p0.push(add_chk(S_GEN_INCLUDE_PATH, "搜索默认包含完整路径")?);
        p0.push(add_chk(S_GEN_ONLINE_ONLY, "新搜索默认仅显示在线分区")?);
        p0.push(add_chk(S_GEN_HISTORY, "新搜索默认包含历史记录")?);
        p0.push(add_chk(S_GEN_STATUS, "显示底部状态栏")?);
        p0.push(add_chk(
            S_GEN_PREVIEW,
            "新标签页默认显示右侧详情与预览窗格",
        )?);
        y += px(8);
        p0.push(make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "浏览与新搜索默认筛选",
            0,
            font,
            rx,
            y + px(4),
            px(168),
            px(22),
        )?);
        let flt_cb = make_ctrl(
            hwnd,
            S_GEN_FILTER,
            w!("COMBOBOX"),
            "",
            WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
            font,
            rx + px(174),
            y,
            rw - px(174),
            px(200),
        )?;
        send(flt_cb, CB_SETITEMHEIGHT, usize::MAX, px(22) as isize);
        p0.push(flt_cb);
        y += px(36);
        p0.push(make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "新标签页默认视图布局",
            0,
            font,
            rx,
            y + px(4),
            px(168),
            px(22),
        )?);
        let view_cb = make_ctrl(
            hwnd,
            S_GEN_VIEW,
            w!("COMBOBOX"),
            "",
            WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
            font,
            rx + px(174),
            y,
            rw - px(174),
            px(160),
        )?;
        send(view_cb, CB_SETITEMHEIGHT, usize::MAX, px(22) as isize);
        let layout_names: Vec<String> = dialogs::LAYOUTS.iter().map(|(_, s)| (*s).into()).collect();
        combo_fill(view_cb, &layout_names, 0);
        p0.push(view_cb);
        y += px(48);
        p0.push(make_ctrl(
            hwnd,
            S_GEN_RESET,
            w!("BUTTON"),
            "恢复常用默认设置",
            WS_TABSTOP.0,
            font,
            rx,
            y,
            px(148),
            px(28),
        )?);
    }

    // --- Page 1: Categories ---
    {
        let list_h = dlg.footer_top - top_y - px(52);
        let list = make_ctrl(
            hwnd,
            S_CAT_LIST,
            WC_LISTVIEWW,
            "文件分类",
            WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SINGLESEL,
            font,
            rx,
            top_y,
            rw,
            list_h,
        )?;
        send(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            0,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
        );
        apply_explorer_theme(list);
        lv_insert_col(list, 0, "分类名称", px(120));
        lv_insert_col(list, 1, "扩展名", rw - px(142));
        let by = top_y + list_h + px(12);
        let p1 = &mut dlg.pages[1];
        p1.push(list);
        p1.push(make_ctrl(
            hwnd,
            S_CAT_ADD,
            w!("BUTTON"),
            "新增分类…",
            WS_TABSTOP.0,
            font,
            rx,
            by,
            px(92),
            px(28),
        )?);
        p1.push(make_ctrl(
            hwnd,
            S_CAT_EDIT,
            w!("BUTTON"),
            "编辑…",
            WS_TABSTOP.0,
            font,
            rx + px(98),
            by,
            px(76),
            px(28),
        )?);
        p1.push(make_ctrl(
            hwnd,
            S_CAT_REMOVE,
            w!("BUTTON"),
            "移除",
            WS_TABSTOP.0,
            font,
            rx + px(180),
            by,
            px(72),
            px(28),
        )?);
        p1.push(make_ctrl(
            hwnd,
            S_CAT_RESET,
            w!("BUTTON"),
            "恢复默认分类",
            WS_TABSTOP.0,
            font,
            rx + rw - px(116),
            by,
            px(116),
            px(28),
        )?);
    }

    // --- Page 2: Filter Presets ---
    {
        let list_h = dlg.footer_top - top_y - px(52);
        let list = make_ctrl(
            hwnd,
            S_PRE_LIST,
            WC_LISTVIEWW,
            "筛选预设",
            WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SINGLESEL,
            font,
            rx,
            top_y,
            rw,
            list_h,
        )?;
        send(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            0,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
        );
        apply_explorer_theme(list);
        lv_insert_col(list, 0, "预设名称", px(150));
        lv_insert_col(list, 1, "筛选条件摘要", rw - px(172));
        let by = top_y + list_h + px(12);
        let p2 = &mut dlg.pages[2];
        p2.push(list);
        p2.push(make_ctrl(
            hwnd,
            S_PRE_ADD,
            w!("BUTTON"),
            "新建预设…",
            WS_TABSTOP.0,
            font,
            rx,
            by,
            px(96),
            px(28),
        )?);
        p2.push(make_ctrl(
            hwnd,
            S_PRE_EDIT,
            w!("BUTTON"),
            "编辑…",
            WS_TABSTOP.0,
            font,
            rx + px(102),
            by,
            px(76),
            px(28),
        )?);
        p2.push(make_ctrl(
            hwnd,
            S_PRE_REMOVE,
            w!("BUTTON"),
            "移除",
            WS_TABSTOP.0,
            font,
            rx + px(184),
            by,
            px(72),
            px(28),
        )?);
    }

    // --- Page 3: Shortcuts ---
    {
        let list_h = dlg.footer_top - top_y - px(16);
        let list = make_ctrl(
            hwnd,
            S_KEY_LIST,
            WC_LISTVIEWW,
            "快捷键",
            WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SINGLESEL,
            font,
            rx,
            top_y,
            rw,
            list_h,
        )?;
        send(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            0,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
        );
        apply_explorer_theme(list);
        lv_insert_col(list, 0, "快捷键", px(190));
        lv_insert_col(list, 1, "功能说明", rw - px(214));
        for (i, &(k, desc)) in dialogs::SHORTCUT_ROWS.iter().enumerate() {
            lv_add_row(list, i, &[k, desc]);
        }
        dlg.pages[3].push(list);
    }

    // --- Page 4: Index & Sync ---
    {
        let auto_chk = make_ctrl(
            hwnd,
            S_SYNC_AUTO,
            w!("BUTTON"),
            "自动更新已登记分区的索引（USN 日志与目录变更监控）",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            font,
            rx,
            top_y,
            rw,
            px(24),
        )?;
        let note_text = match &dlg.auto_initial {
            Ok(enabled) => {
                check(auto_chk, *enabled);
                "开启后，已登记的在线分区会在文件变化时自动增量更新；关闭后仍可手动触发索引和搜索已有记录。".to_owned()
            }
            Err(err) => {
                enable(auto_chk, false);
                format!("无法读取后台自动更新状态：{err}")
            }
        };
        let note = make_ctrl(
            hwnd,
            S_SYNC_NOTE,
            w!("STATIC"),
            &note_text,
            0,
            font,
            rx,
            top_y + px(36),
            rw,
            px(72),
        )?;
        dlg.pages[4].extend([auto_chk, note]);
    }

    // --- Page 5: Image Cache ---
    {
        let mut y = top_y;
        let summary = match &dlg.cache_initial {
            Ok(c) => c.summary.clone(),
            Err(e) => format!("图片缓存状态读取失败：{e}"),
        };
        let p5 = &mut dlg.pages[5];
        p5.push(make_ctrl(
            hwnd,
            S_CACHE_STATS,
            w!("STATIC"),
            &summary,
            0,
            font,
            rx,
            y,
            rw,
            px(40),
        )?);
        y += px(46);
        let ok = dlg.cache_draft.is_some();
        let draft = dlg.cache_draft.clone();
        p5.push(make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "容量上限（GB）",
            0,
            font,
            rx,
            y + px(4),
            px(120),
            px(22),
        )?);
        let lim = make_ctrl(
            hwnd,
            S_CACHE_LIMIT,
            w!("EDIT"),
            draft.as_ref().map_or("", |d| d.limit_gb_text.as_str()),
            WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
            font,
            rx + px(126),
            y,
            px(130),
            px(26),
        )?;
        let unl = make_ctrl(
            hwnd,
            S_CACHE_UNLIMITED,
            w!("BUTTON"),
            "不限容量",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            font,
            rx + px(270),
            y + px(2),
            px(110),
            px(22),
        )?;
        let unlimited = draft.as_ref().is_some_and(|d| d.unlimited);
        check(unl, unlimited);
        enable(lim, ok && !unlimited);
        enable(unl, ok);
        p5.extend([lim, unl]);
        y += px(38);
        p5.push(make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "预生成缩略图类型",
            0,
            font,
            rx,
            y,
            rw,
            px(20),
        )?);
        y += px(26);
        let img = make_ctrl(
            hwnd,
            S_CACHE_IMAGES,
            w!("BUTTON"),
            "图片",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            font,
            rx,
            y,
            px(84),
            px(24),
        )?;
        let vid = make_ctrl(
            hwnd,
            S_CACHE_VIDEOS,
            w!("BUTTON"),
            "视频",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            font,
            rx + px(92),
            y,
            px(84),
            px(24),
        )?;
        let doc = make_ctrl(
            hwnd,
            S_CACHE_DOCS,
            w!("BUTTON"),
            "文档",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            font,
            rx + px(184),
            y,
            px(84),
            px(24),
        )?;
        if let Some(d) = &draft {
            check(img, d.images);
            check(vid, d.videos);
            check(doc, d.documents);
        }
        for c in [img, vid, doc] {
            enable(c, ok);
            p5.push(c);
        }
        y += px(34);
        p5.push(make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "自定义扩展名",
            0,
            font,
            rx,
            y + px(4),
            px(120),
            px(22),
        )?);
        let exts = make_ctrl(
            hwnd,
            S_CACHE_EXTS,
            w!("EDIT"),
            draft.as_ref().map_or("", |d| d.extensions_text.as_str()),
            WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
            font,
            rx + px(126),
            y,
            rw - px(126),
            px(26),
        )?;
        enable(exts, ok);
        p5.push(exts);
        y += px(42);
        let clear = make_ctrl(
            hwnd,
            S_CACHE_CLEAR,
            w!("BUTTON"),
            "清空本地图片缓存…",
            WS_TABSTOP.0,
            font,
            rx,
            y,
            px(152),
            px(28),
        )?;
        enable(clear, ok);
        p5.push(clear);
    }

    // --- Page 6: About & Diagnostics ---
    {
        let body = dlg.about_lines.join("\r\n");
        let text_h = if dlg.app.tray { px(190) } else { px(240) };
        let info_box = make_ctrl(
            hwnd,
            S_ABOUT_TEXT,
            w!("EDIT"),
            &body,
            WS_BORDER.0 | ES_MULTILINE as u32 | ES_READONLY as u32 | WS_VSCROLL.0,
            font,
            rx,
            top_y,
            rw,
            text_h,
        )?;
        dlg.pages[6].push(info_box);
        if dlg.app.tray {
            let exit_btn = make_ctrl(
                hwnd,
                S_ABOUT_EXIT,
                w!("BUTTON"),
                "退出便携版 StashFinder",
                WS_TABSTOP.0,
                font,
                rx,
                top_y + text_h + px(16),
                px(176),
                px(30),
            )?;
            dlg.pages[6].push(exit_btn);
        }
    }

    // Footer buttons (`确定` + `取消`).
    let btn_w = px(92);
    let btn_h = px(30);
    let btn_y = dlg.footer_top + (ch - dlg.footer_top - btn_h) / 2;
    let _ok = make_ctrl(
        hwnd,
        IDOK.0 as usize,
        w!("BUTTON"),
        "确定",
        WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
        font,
        cw - px(18) - 2 * btn_w - px(8),
        btn_y,
        btn_w,
        btn_h,
    )?;
    let _cancel = make_ctrl(
        hwnd,
        IDCANCEL.0 as usize,
        w!("BUTTON"),
        "取消",
        WS_TABSTOP.0,
        font,
        cw - px(18) - btn_w,
        btn_y,
        btn_w,
        btn_h,
    )?;
    send(hwnd, DM_SETDEFID, IDOK.0 as usize, 0);

    load_general_controls(hwnd, dlg);
    refresh_category_list(hwnd, dlg);
    refresh_preset_list(hwnd, dlg);
    switch_settings_page(dlg, dlg.active_page);
    Ok(())
}

fn switch_settings_page(dlg: &mut SettingsDialog<'_>, page: usize) {
    dlg.active_page = page;
    set_text(dlg.page_title, SETTINGS_PAGES[page]);
    for (i, controls) in dlg.pages.iter().enumerate() {
        let visible = i == page;
        for &h in controls {
            show(h, visible);
        }
    }
}

fn refresh_general_filter_choices(hwnd: HWND, dlg: &mut SettingsDialog<'_>) {
    let entries = dialogs::entries(&dlg.draft_prefs);
    dlg.filter_choices = entries
        .iter()
        .map(|(id, name, _)| (id.clone(), name.clone()))
        .collect();
    let selected = dlg
        .filter_choices
        .iter()
        .position(|(id, _)| id == &dlg.draft_prefs.browse_filter)
        .unwrap_or(0);
    // SAFETY: Looks up our dialog's live combo box.
    if let Ok(cb) = unsafe { GetDlgItem(Some(hwnd), S_GEN_FILTER as i32) } {
        let names: Vec<String> = dlg.filter_choices.iter().map(|(_, n)| n.clone()).collect();
        combo_fill(cb, &names, selected);
    }
}

fn load_general_controls(hwnd: HWND, dlg: &mut SettingsDialog<'_>) {
    refresh_general_filter_choices(hwnd, dlg);
    // SAFETY: Looks up live controls created by `init_settings_dialog`.
    unsafe {
        for (id, value) in [
            (S_GEN_INCLUDE_PATH, dlg.draft_prefs.include_path),
            (S_GEN_ONLINE_ONLY, dlg.draft_prefs.search_online_only),
            (S_GEN_HISTORY, dlg.draft_prefs.search_include_history),
            (S_GEN_STATUS, dlg.draft_prefs.show_status_bar),
            (S_GEN_PREVIEW, dlg.draft_prefs.default_preview),
        ] {
            if let Ok(h) = GetDlgItem(Some(hwnd), id as i32) {
                check(h, value);
            }
        }
        if let Ok(cb) = GetDlgItem(Some(hwnd), S_GEN_VIEW as i32) {
            let idx = dialogs::LAYOUTS
                .iter()
                .position(|(v, _)| v == &dlg.draft_prefs.default_view)
                .unwrap_or(0);
            send(cb, CB_SETCURSEL, idx, 0);
        }
    }
}

fn refresh_category_list(hwnd: HWND, dlg: &SettingsDialog<'_>) {
    // SAFETY: Queries our dialog's live category list control.
    let Ok(list) = (unsafe { GetDlgItem(Some(hwnd), S_CAT_LIST as i32) }) else {
        return;
    };
    send(list, LVM_DELETEALLITEMS, 0, 0);
    for (i, cat) in dlg.draft_prefs.categories.iter().enumerate() {
        let ext = cat.extensions.join(", ");
        lv_add_row(list, i, &[&cat.name, &ext]);
    }
}

fn refresh_preset_list(hwnd: HWND, dlg: &SettingsDialog<'_>) {
    // SAFETY: Queries our dialog's live filter preset list control.
    let Ok(list) = (unsafe { GetDlgItem(Some(hwnd), S_PRE_LIST as i32) }) else {
        return;
    };
    send(list, LVM_DELETEALLITEMS, 0, 0);
    for (i, preset) in dlg.draft_prefs.filter_presets.iter().enumerate() {
        let summary = summarize_rule(&preset.rule);
        lv_add_row(list, i, &[&preset.name, &summary]);
    }
}

fn summarize_rule(rule: &FileFilter) -> String {
    let mut parts = vec![];
    if let Some(kind) = &rule.kind {
        parts.push(
            if kind == "folder" {
                "仅文件夹"
            } else {
                "仅文件"
            }
            .into(),
        );
    } else if rule.include_folders {
        parts.push("含文件夹".into());
    }
    if !rule.extensions.is_empty() {
        parts.push(format!("扩展名: {}", rule.extensions.join(",")));
    }
    if !rule.video_extensions.is_empty() {
        parts.push(format!("视频: {}", rule.video_extensions.join(",")));
    }
    if rule.size.min.is_some() || rule.size.max.is_some() {
        parts.push("大小范围".into());
    }
    if rule.modified.min.is_some() || rule.modified.max.is_some() {
        parts.push("修改日期".into());
    }
    if rule.created.min.is_some() || rule.created.max.is_some() {
        parts.push("创建日期".into());
    }
    if parts.is_empty() {
        "无限制".into()
    } else {
        parts.join(" · ")
    }
}

fn edit_category_in_draft(hwnd: HWND, dlg: &mut SettingsDialog<'_>, index: Option<usize>) {
    let old = index.and_then(|i| dlg.draft_prefs.categories.get(i));
    let Ok(Some(mut data)) = form(
        hwnd,
        if old.is_some() {
            "编辑文件分类"
        } else {
            "新增文件分类"
        },
        &[
            Field::Edit("分类名称", old.map(|c| c.name.clone()).unwrap_or_default()),
            Field::Edit(
                "扩展名（逗号分隔）",
                old.map(|c| c.extensions.join(",")).unwrap_or_default(),
            ),
        ],
    ) else {
        return;
    };
    let name = data.text().trim().to_owned();
    let ext = match dialogs::extensions(&data.text()) {
        Ok(ext) if !ext.is_empty() => ext,
        Ok(_) => {
            info(hwnd, "扩展名无效", "请至少填写一个扩展名。");
            return;
        }
        Err(e) => {
            info(hwnd, "扩展名无效", &e.to_string());
            return;
        }
    };
    if name.is_empty() {
        info(hwnd, "分类名称无效", "分类名称不能为空。");
        return;
    }
    let category = Category {
        name,
        extensions: ext,
    };
    if let Some(i) = index
        && i < dlg.draft_prefs.categories.len()
    {
        dlg.draft_prefs.categories[i] = category;
    } else {
        dlg.draft_prefs.categories.push(category);
    }
    refresh_category_list(hwnd, dlg);
    refresh_general_filter_choices(hwnd, dlg);
}

fn edit_preset_in_draft(hwnd: HWND, dlg: &mut SettingsDialog<'_>, index: Option<usize>) {
    let old = index.and_then(|i| dlg.draft_prefs.filter_presets.get(i));
    let Ok(Some(mut name_form)) = form(
        hwnd,
        if old.is_some() {
            "重命名筛选预设"
        } else {
            "新建筛选预设"
        },
        &[Field::Edit(
            "预设名称",
            old.map(|p| p.name.clone()).unwrap_or_default(),
        )],
    ) else {
        return;
    };
    let name = name_form.text().trim().to_owned();
    if name.is_empty() {
        info(hwnd, "预设名称无效", "预设名称不能为空。");
        return;
    }
    let empty = FileFilter::default();
    let base_rule = old.map_or(&empty, |p| &p.rule);
    let Some((rule, _)) = open_filter_modal(hwnd, &dlg.draft_prefs, base_rule, None, false) else {
        return;
    };
    let preset = FilterPreset {
        id: old
            .map(|p| p.id.clone())
            .unwrap_or_else(|| dialogs::next_id("user:")),
        name,
        rule,
    };
    if let Some(i) = index
        && i < dlg.draft_prefs.filter_presets.len()
    {
        dlg.draft_prefs.filter_presets[i] = preset;
    } else {
        dlg.draft_prefs.filter_presets.push(preset);
    }
    refresh_preset_list(hwnd, dlg);
    refresh_general_filter_choices(hwnd, dlg);
}

fn sync_settings_from_controls(hwnd: HWND, dlg: &mut SettingsDialog<'_>) {
    // SAFETY: Reads values from our dialog's live child controls.
    unsafe {
        if let Ok(h) = GetDlgItem(Some(hwnd), S_GEN_INCLUDE_PATH as i32) {
            dlg.draft_prefs.include_path = checked(h);
        }
        if let Ok(h) = GetDlgItem(Some(hwnd), S_GEN_ONLINE_ONLY as i32) {
            dlg.draft_prefs.search_online_only = checked(h);
        }
        if let Ok(h) = GetDlgItem(Some(hwnd), S_GEN_HISTORY as i32) {
            dlg.draft_prefs.search_include_history = checked(h);
        }
        if let Ok(h) = GetDlgItem(Some(hwnd), S_GEN_STATUS as i32) {
            dlg.draft_prefs.show_status_bar = checked(h);
        }
        if let Ok(h) = GetDlgItem(Some(hwnd), S_GEN_PREVIEW as i32) {
            dlg.draft_prefs.default_preview = checked(h);
        }
        if let Ok(cb) = GetDlgItem(Some(hwnd), S_GEN_FILTER as i32) {
            let idx = send(cb, CB_GETCURSEL, 0, 0).max(0) as usize;
            if let Some((id, _)) = dlg.filter_choices.get(idx) {
                dlg.draft_prefs.browse_filter = id.clone();
            }
        }
        if let Ok(cb) = GetDlgItem(Some(hwnd), S_GEN_VIEW as i32) {
            let idx = send(cb, CB_GETCURSEL, 0, 0).max(0) as usize;
            if let Some((v, _)) = dialogs::LAYOUTS.get(idx) {
                dlg.draft_prefs.default_view = v.clone();
            }
        }
        if dlg.auto_draft.is_some()
            && let Ok(h) = GetDlgItem(Some(hwnd), S_SYNC_AUTO as i32)
        {
            dlg.auto_draft = Some(checked(h));
        }
        if let Some(cache) = dlg.cache_draft.as_mut() {
            if let Ok(h) = GetDlgItem(Some(hwnd), S_CACHE_LIMIT as i32) {
                cache.limit_gb_text = text(h);
            }
            if let Ok(h) = GetDlgItem(Some(hwnd), S_CACHE_UNLIMITED as i32) {
                cache.unlimited = checked(h);
            }
            if let Ok(h) = GetDlgItem(Some(hwnd), S_CACHE_IMAGES as i32) {
                cache.images = checked(h);
            }
            if let Ok(h) = GetDlgItem(Some(hwnd), S_CACHE_VIDEOS as i32) {
                cache.videos = checked(h);
            }
            if let Ok(h) = GetDlgItem(Some(hwnd), S_CACHE_DOCS as i32) {
                cache.documents = checked(h);
            }
            if let Ok(h) = GetDlgItem(Some(hwnd), S_CACHE_EXTS as i32) {
                cache.extensions_text = text(h);
            }
        }
    }
}

fn parse_cache_commit(cache: &CacheDraft) -> Result<(Option<u64>, ThumbnailTypes)> {
    let mut types = ThumbnailTypes {
        images: cache.images,
        videos: cache.videos,
        documents: cache.documents,
        extensions: dialogs::extensions(&cache.extensions_text)?,
    };
    types.normalize()?;
    let limit = if cache.unlimited {
        None
    } else {
        let bytes = cache
            .limit_gb_text
            .trim()
            .parse::<f64>()
            .context("图片缓存容量上限需要填写数字")?
            * 1_000_000_000.0;
        ensure!(
            bytes.is_finite() && (1.0..=u64::MAX as f64).contains(&bytes),
            "图片缓存容量上限超出有效范围"
        );
        Some(bytes.round() as u64)
    };
    Ok((limit, types))
}

fn commit_settings_draft(hwnd: HWND, dlg: &mut SettingsDialog<'_>) -> bool {
    let prefs_dirty = dlg.draft_prefs != dlg.original_prefs;
    let auto_dirty = match (&dlg.auto_initial, dlg.auto_draft) {
        (Ok(old), Some(new)) if *old != new => Some(new),
        _ => None,
    };
    let parsed_cache = match &dlg.cache_draft {
        Some(draft) => match parse_cache_commit(draft) {
            Ok((limit, types)) => {
                let dirty = limit != draft.initial_limit_bytes || types != draft.initial_types;
                dirty.then_some((limit, types, draft.initial_limit_bytes))
            }
            Err(e) => {
                info(hwnd, "图片缓存设置无效", &format!("{e:#}"));
                return false;
            }
        },
        None => None,
    };

    if auto_dirty == Some(false)
        && !confirm(
            hwnd,
            "关闭自动更新",
            "文件变化将不再自动进入索引。已有任务会继续，离线记录仍可搜索。",
        )
    {
        return false;
    }

    let mut prefs_changed = false;
    if prefs_dirty {
        match preferences::write(&dlg.app.config_path, &dlg.draft_prefs)
            .and_then(|_| preferences::read(&dlg.app.config_path))
        {
            Ok(saved) => {
                *dlg.app.preferences.borrow_mut() = saved.clone();
                dlg.original_prefs = saved.clone();
                dlg.draft_prefs = saved;
                prefs_changed = true;
            }
            Err(e) => {
                info(hwnd, "偏好设置未保存（草稿已保留）", &format!("{e:#}"));
                return false;
            }
        }
    }

    let mut auto_changed = false;
    if let Some(enabled) = auto_dirty {
        let res = dlg
            .app
            .runtime
            .block_on(library::accepted(Action::AutoUpdate { enabled }));
        match res {
            Ok(()) => {
                dlg.auto_initial = Ok(enabled);
                auto_changed = true;
            }
            Err(e) => {
                info(hwnd, "自动更新设置未保存（草稿已保留）", &format!("{e:#}"));
                return false;
            }
        }
    }

    let mut cache_changed = false;
    if let Some((limit, types, prev_limit)) = parsed_cache {
        let visuals = dlg.app.visuals.clone();
        let paths = dlg.app.visual_paths();
        let res = dlg.app.runtime.block_on(async move {
            if prev_limit != limit {
                visuals::cache_limit(&visuals, paths.clone(), limit, |_| {})
                    .await
                    .map_err(anyhow::Error::msg)?;
            }
            visuals::thumbnail_types(&visuals, paths, types)
                .await
                .map_err(anyhow::Error::msg)
        });
        match res {
            Ok(_) => cache_changed = true,
            Err(e) => {
                info(hwnd, "图片缓存设置未保存（草稿已保留）", &format!("{e:#}"));
                return false;
            }
        }
    }

    dlg.outcome = Some(SettingsOutcome {
        prefs_changed,
        auto_changed,
        cache_changed,
        exit_requested: false,
    });
    true
}

// ---------------------------------------------------------------------------
// 2. Single-Window Advanced Filter Dialog
// ---------------------------------------------------------------------------

struct FilterModal<'a> {
    prefs: &'a Preferences,
    presets: Vec<(Option<String>, String, FileFilter)>,
    initial_rule: FileFilter,
    options: Option<(bool, QueryOptions)>,
    allow_save_preset: bool,
    saved_preset: Option<FilterPreset>,
    font: HFONT,
    result: Option<(FileFilter, Option<(bool, QueryOptions)>)>,
}

pub(super) type FilterResult = (FileFilter, Option<(bool, QueryOptions)>);

pub(super) fn open_filter_modal(
    owner: HWND,
    prefs: &Preferences,
    rule: &FileFilter,
    options: Option<(bool, &QueryOptions)>,
    allow_save_preset: bool,
) -> Option<FilterResult> {
    open_filter_modal_with_preset(owner, prefs, rule, options, allow_save_preset).0
}

pub(super) fn open_filter_modal_with_preset(
    owner: HWND,
    prefs: &Preferences,
    rule: &FileFilter,
    options: Option<(bool, &QueryOptions)>,
    allow_save_preset: bool,
) -> (Option<FilterResult>, Option<FilterPreset>) {
    let mut state = FilterModal {
        prefs,
        presets: dialogs::entries(prefs),
        initial_rule: rule.clone(),
        options: options.map(|(n, o)| (n, o.clone())),
        allow_save_preset,
        saved_preset: None,
        font: HFONT::default(),
        result: None,
    };
    let template = blank_template();
    let Ok(hinstance) = instance() else {
        return (None, None);
    };
    // SAFETY: Stack template and `state` remain live throughout the modal message loop.
    let res = unsafe {
        DialogBoxIndirectParamW(
            Some(hinstance),
            &template.0,
            Some(owner),
            Some(filter_proc),
            LPARAM((&raw mut state) as isize),
        )
    };
    if res == -1 {
        return (None, None);
    }
    (state.result, state.saved_preset)
}

unsafe extern "system" fn filter_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    // SAFETY: `GWLP_USERDATA` points to the live `FilterModal` during this modal session.
    unsafe {
        match message {
            WM_INITDIALOG => {
                let modal = &mut *(l.0 as *mut FilterModal<'_>);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0);
                if init_filter_modal(hwnd, modal).is_err() {
                    let _ = EndDialog(hwnd, 0);
                }
                1
            }
            WM_COMMAND => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FilterModal<'_>;
                if ptr.is_null() {
                    return 0;
                }
                let modal = &mut *ptr;
                let id = w.0 & 0xffff;
                let event = w.0 >> 16;
                if id == F_PRESET && event == CBN_SELCHANGE as usize {
                    if let Ok(cb) = GetDlgItem(Some(hwnd), F_PRESET as i32) {
                        let sel = send(cb, CB_GETCURSEL, 0, 0);
                        if let Some((_, _, rule)) = usize::try_from(sel - 1)
                            .ok()
                            .and_then(|i| modal.presets.get(i))
                        {
                            fill_filter_rule_controls(hwnd, rule);
                        }
                    }
                    return 1;
                }
                match id {
                    F_CLEAR => {
                        fill_filter_rule_controls(hwnd, &FileFilter::default());
                        if let Ok(cb) = GetDlgItem(Some(hwnd), F_PRESET as i32) {
                            send(cb, CB_SETCURSEL, 0, 0);
                        }
                        if let Ok(cb) = GetDlgItem(Some(hwnd), F_DUP as i32) {
                            send(cb, CB_SETCURSEL, 0, 0);
                        }
                        if let Ok(cb) = GetDlgItem(Some(hwnd), F_SORT as i32)
                            && send(cb, CB_GETCURSEL, 0, 0) as usize == dialogs::SORTS.len() - 1
                        {
                            send(cb, CB_SETCURSEL, 0, 0);
                        }
                        1
                    }
                    F_SAVE_PRESET => {
                        match parse_filter_rule_controls(hwnd) {
                            Ok(rule) => {
                                if let Ok(Some(mut val)) = form(
                                    hwnd,
                                    "另存为筛选预设",
                                    &[Field::Edit("预设名称", "".into())],
                                ) {
                                    let name = val.text().trim().to_owned();
                                    if name.is_empty() {
                                        info(hwnd, "预设名称无效", "预设名称不能为空。");
                                    } else {
                                        modal.saved_preset = Some(FilterPreset {
                                            id: dialogs::next_id("user:"),
                                            name,
                                            rule,
                                        });
                                        info(hwnd, "筛选预设", "已暂存预设，点击「应用」后生效。");
                                    }
                                }
                            }
                            Err(e) => info(hwnd, "筛选条件无效", &format!("{e:#}")),
                        }
                        1
                    }
                    x if x == IDOK.0 as usize => {
                        match parse_filter_modal(hwnd, modal) {
                            Ok(parsed) => {
                                modal.result = Some(parsed);
                                let _ = EndDialog(hwnd, 1);
                            }
                            Err(e) => info(hwnd, "筛选条件无效", &format!("{e:#}")),
                        }
                        1
                    }
                    x if x == IDCANCEL.0 as usize => {
                        let _ = EndDialog(hwnd, 0);
                        1
                    }
                    _ => 0,
                }
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FilterModal<'_>;
                if !ptr.is_null() && !(*ptr).font.is_invalid() {
                    let _ = DeleteObject((*ptr).font.into());
                    (*ptr).font = HFONT::default();
                }
                0
            }
            _ => 0,
        }
    }
}

fn init_filter_modal(hwnd: HWND, modal: &mut FilterModal<'_>) -> Result<()> {
    set_text(
        hwnd,
        if modal.options.is_some() {
            "搜索筛选器"
        } else {
            "文件筛选条件"
        },
    );
    let has_search = modal.options.is_some();
    let (dpi, cw, ch) = size_and_center_dialog(hwnd, 592, if has_search { 488 } else { 338 });
    let px = |n: i32| n * dpi as i32 / 96;
    let font = create_message_font(dpi);
    modal.font = font;
    let pad = px(16);
    let mut y = px(14);

    // Preset quick-fill bar.
    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "筛选预设",
        0,
        font,
        pad,
        y + px(4),
        px(72),
        px(22),
    )?;
    let preset_cb = make_ctrl(
        hwnd,
        F_PRESET,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
        font,
        pad + px(76),
        y,
        px(240),
        px(200),
    )?;
    send(preset_cb, CB_SETITEMHEIGHT, usize::MAX, px(22) as isize);
    let mut preset_names = vec!["当前自定义条件".into()];
    preset_names.extend(modal.presets.iter().map(|(_, n, _)| n.clone()));
    combo_fill(preset_cb, &preset_names, 0);
    if modal.allow_save_preset {
        make_ctrl(
            hwnd,
            F_SAVE_PRESET,
            w!("BUTTON"),
            "另存为预设…",
            WS_TABSTOP.0,
            font,
            cw - pad - px(188),
            y,
            px(102),
            px(26),
        )?;
    }
    make_ctrl(
        hwnd,
        F_CLEAR,
        w!("BUTTON"),
        "清除条件",
        WS_TABSTOP.0,
        font,
        cw - pad - px(80),
        y,
        px(80),
        px(26),
    )?;
    y += px(38);

    // Group 1: File conditions.
    let g1_h = px(220);
    make_ctrl(
        hwnd,
        0,
        w!("BUTTON"),
        "文件条件",
        BS_GROUPBOX as u32,
        font,
        pad,
        y,
        cw - 2 * pad,
        g1_h,
    )?;
    let gx = pad + px(14);
    let col2 = pad + (cw - 2 * pad) / 2 + px(6);
    let lw = px(92);
    let fw = (cw - 2 * pad) / 2 - lw - px(24);
    let mut gy = y + px(24);

    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "文件类型",
        0,
        font,
        gx,
        gy + px(4),
        lw,
        px(22),
    )?;
    let kind_cb = make_ctrl(
        hwnd,
        F_KIND,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
        font,
        gx + lw,
        gy,
        fw,
        px(160),
    )?;
    send(kind_cb, CB_SETITEMHEIGHT, usize::MAX, px(22) as isize);
    combo_fill(
        kind_cb,
        &["不限", "仅文件", "仅文件夹", "同时保留文件夹"].map(str::to_string),
        0,
    );

    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "扩展名",
        0,
        font,
        col2,
        gy + px(4),
        lw,
        px(22),
    )?;
    make_ctrl(
        hwnd,
        F_EXT,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        col2 + lw,
        gy,
        fw,
        px(25),
    )?;
    gy += px(34);

    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "视频扩展名",
        0,
        font,
        gx,
        gy + px(4),
        lw,
        px(22),
    )?;
    make_ctrl(
        hwnd,
        F_VEXT,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        gx + lw,
        gy,
        cw - 2 * pad - lw - px(28),
        px(25),
    )?;
    gy += px(34);

    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "最小字节数",
        0,
        font,
        gx,
        gy + px(4),
        lw,
        px(22),
    )?;
    make_ctrl(
        hwnd,
        F_SIZE_MIN,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        gx + lw,
        gy,
        fw,
        px(25),
    )?;
    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "最大字节数",
        0,
        font,
        col2,
        gy + px(4),
        lw,
        px(22),
    )?;
    make_ctrl(
        hwnd,
        F_SIZE_MAX,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        col2 + lw,
        gy,
        fw,
        px(25),
    )?;
    gy += px(34);

    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "修改起始",
        0,
        font,
        gx,
        gy + px(4),
        lw,
        px(22),
    )?;
    let mmin = make_ctrl(
        hwnd,
        F_MOD_MIN,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        gx + lw,
        gy,
        fw,
        px(25),
    )?;
    send(mmin, EM_SETCUEBANNER, 1, w!("YYYY-MM-DD").as_ptr() as isize);
    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "修改结束",
        0,
        font,
        col2,
        gy + px(4),
        lw,
        px(22),
    )?;
    let mmax = make_ctrl(
        hwnd,
        F_MOD_MAX,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        col2 + lw,
        gy,
        fw,
        px(25),
    )?;
    send(mmax, EM_SETCUEBANNER, 1, w!("YYYY-MM-DD").as_ptr() as isize);
    gy += px(34);

    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "创建起始",
        0,
        font,
        gx,
        gy + px(4),
        lw,
        px(22),
    )?;
    let cmin = make_ctrl(
        hwnd,
        F_CRE_MIN,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        gx + lw,
        gy,
        fw,
        px(25),
    )?;
    send(cmin, EM_SETCUEBANNER, 1, w!("YYYY-MM-DD").as_ptr() as isize);
    make_ctrl(
        hwnd,
        0,
        w!("STATIC"),
        "创建结束",
        0,
        font,
        col2,
        gy + px(4),
        lw,
        px(22),
    )?;
    let cmax = make_ctrl(
        hwnd,
        F_CRE_MAX,
        w!("EDIT"),
        "",
        WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
        font,
        col2 + lw,
        gy,
        fw,
        px(25),
    )?;
    send(cmax, EM_SETCUEBANNER, 1, w!("YYYY-MM-DD").as_ptr() as isize);

    fill_filter_rule_controls(hwnd, &modal.initial_rule);
    y += g1_h + px(12);

    // Group 2: Search options (only on Search tabs).
    if let Some((names_only, opts)) = &modal.options {
        let g2_h = px(142);
        make_ctrl(
            hwnd,
            0,
            w!("BUTTON"),
            "搜索匹配、查重与排序",
            BS_GROUPBOX as u32,
            font,
            pad,
            y,
            cw - 2 * pad,
            g2_h,
        )?;
        let mut sy = y + px(24);
        make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "匹配方式",
            0,
            font,
            gx,
            sy + px(4),
            lw,
            px(22),
        )?;
        let match_cb = make_ctrl(
            hwnd,
            F_MATCH,
            w!("COMBOBOX"),
            "",
            WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
            font,
            gx + lw,
            sy,
            fw,
            px(180),
        )?;
        send(match_cb, CB_SETITEMHEIGHT, usize::MAX, px(22) as isize);
        let match_sel = dialogs::MATCHES
            .iter()
            .position(|(m, _)| *m == opts.mode)
            .unwrap_or(0);
        combo_fill(
            match_cb,
            &dialogs::MATCHES
                .iter()
                .map(|(_, s)| (*s).into())
                .collect::<Vec<_>>(),
            match_sel,
        );

        make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "重复项",
            0,
            font,
            col2,
            sy + px(4),
            lw,
            px(22),
        )?;
        let dup_cb = make_ctrl(
            hwnd,
            F_DUP,
            w!("COMBOBOX"),
            "",
            WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
            font,
            col2 + lw,
            sy,
            fw,
            px(180),
        )?;
        send(dup_cb, CB_SETITEMHEIGHT, usize::MAX, px(22) as isize);
        let dup_sel = dialogs::DUPLICATES
            .iter()
            .position(|(d, _)| *d == opts.duplicate.as_slice())
            .unwrap_or(0);
        combo_fill(
            dup_cb,
            &dialogs::DUPLICATES
                .iter()
                .map(|(_, s)| (*s).into())
                .collect::<Vec<_>>(),
            dup_sel,
        );
        sy += px(34);

        make_ctrl(
            hwnd,
            0,
            w!("STATIC"),
            "搜索排序",
            0,
            font,
            gx,
            sy + px(4),
            lw,
            px(22),
        )?;
        let sort_cb = make_ctrl(
            hwnd,
            F_SORT,
            w!("COMBOBOX"),
            "",
            WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
            font,
            gx + lw,
            sy,
            fw,
            px(200),
        )?;
        send(sort_cb, CB_SETITEMHEIGHT, usize::MAX, px(22) as isize);
        let sort_sel = dialogs::SORTS
            .iter()
            .position(|(s, _)| *s == opts.sort)
            .unwrap_or(0);
        combo_fill(
            sort_cb,
            &dialogs::SORTS
                .iter()
                .map(|(_, s)| (*s).into())
                .collect::<Vec<_>>(),
            sort_sel,
        );

        let desc = make_ctrl(
            hwnd,
            F_DESC,
            w!("BUTTON"),
            "降序排列",
            WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
            font,
            col2,
            sy + px(2),
            px(120),
            px(22),
        )?;
        check(desc, opts.descending);
        sy += px(36);

        let chk_w = (cw - 2 * pad - px(28)) / 4;
        for (i, (id, label, val)) in [
            (F_NAMES_ONLY, "仅文件名", *names_only),
            (F_CASE, "区分大小写", opts.case_sensitive),
            (F_ONLINE, "仅在线", opts.online_only),
            (F_HISTORY, "包含历史记录", opts.include_history),
        ]
        .into_iter()
        .enumerate()
        {
            let h = make_ctrl(
                hwnd,
                id,
                w!("BUTTON"),
                label,
                WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
                font,
                gx + i as i32 * chk_w,
                sy,
                chk_w,
                px(22),
            )?;
            check(h, val);
        }
    }

    // Footer buttons.
    let btn_y = ch - px(42);
    let btn_w = px(92);
    let btn_h = px(28);
    make_ctrl(
        hwnd,
        IDOK.0 as usize,
        w!("BUTTON"),
        "应用",
        WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
        font,
        cw - pad - 2 * btn_w - px(8),
        btn_y,
        btn_w,
        btn_h,
    )?;
    make_ctrl(
        hwnd,
        IDCANCEL.0 as usize,
        w!("BUTTON"),
        "取消",
        WS_TABSTOP.0,
        font,
        cw - pad - btn_w,
        btn_y,
        btn_w,
        btn_h,
    )?;
    send(hwnd, DM_SETDEFID, IDOK.0 as usize, 0);
    let _ = modal.prefs;
    Ok(())
}

fn fill_filter_rule_controls(hwnd: HWND, rule: &FileFilter) {
    let kind = if rule.include_folders {
        3
    } else {
        match rule.kind.as_deref() {
            Some("file") => 1,
            Some("folder") => 2,
            _ => 0,
        }
    };
    // SAFETY: Populates live controls owned by the filter modal.
    unsafe {
        if let Ok(cb) = GetDlgItem(Some(hwnd), F_KIND as i32) {
            send(cb, CB_SETCURSEL, kind, 0);
        }
        for (id, val) in [
            (F_EXT, rule.extensions.join(",")),
            (F_VEXT, rule.video_extensions.join(",")),
            (F_SIZE_MIN, rule.size.min.clone().unwrap_or_default()),
            (F_SIZE_MAX, rule.size.max.clone().unwrap_or_default()),
            (F_MOD_MIN, dialogs::date_input(rule.modified.min.as_deref())),
            (F_MOD_MAX, dialogs::date_input(rule.modified.max.as_deref())),
            (F_CRE_MIN, dialogs::date_input(rule.created.min.as_deref())),
            (F_CRE_MAX, dialogs::date_input(rule.created.max.as_deref())),
        ] {
            if let Ok(h) = GetDlgItem(Some(hwnd), id as i32) {
                set_text(h, &val);
            }
        }
    }
}

fn parse_filter_rule_controls(hwnd: HWND) -> Result<FileFilter> {
    let read_text = |id: usize| -> String {
        // SAFETY: Reads text from a live child EDIT inside this dialog.
        unsafe { GetDlgItem(Some(hwnd), id as i32) }
            .map(text)
            .unwrap_or_default()
    };
    // SAFETY: Reads current selection from the file kind ComboBox.
    let kind_ctrl = unsafe { GetDlgItem(Some(hwnd), F_KIND as i32) };
    let kind = kind_ctrl
        .map(|cb| send(cb, CB_GETCURSEL, 0, 0).max(0) as usize)
        .unwrap_or(0)
        .min(3);
    let rule = FileFilter {
        extensions: dialogs::extensions(&read_text(F_EXT))?,
        video_extensions: dialogs::extensions(&read_text(F_VEXT))?,
        include_folders: kind == 3,
        kind: [None, Some("file".into()), Some("folder".into()), None][kind].clone(),
        size: Range {
            min: dialogs::optional(read_text(F_SIZE_MIN)),
            max: dialogs::optional(read_text(F_SIZE_MAX)),
        },
        modified: Range {
            min: dialogs::date_boundary(read_text(F_MOD_MIN), false)?,
            max: dialogs::date_boundary(read_text(F_MOD_MAX), true)?,
        },
        created: Range {
            min: dialogs::date_boundary(read_text(F_CRE_MIN), false)?,
            max: dialogs::date_boundary(read_text(F_CRE_MAX), true)?,
        },
    };
    rule.compile()?;
    Ok(rule)
}

fn parse_filter_modal(
    hwnd: HWND,
    modal: &FilterModal<'_>,
) -> Result<(FileFilter, Option<(bool, QueryOptions)>)> {
    let rule = parse_filter_rule_controls(hwnd)?;
    let changes = modal.options.as_ref().map(|(_, previous)| {
        let get_chk = |id: usize| -> bool {
            // SAFETY: Reads checkbox state from our live filter modal.
            unsafe { GetDlgItem(Some(hwnd), id as i32) }.is_ok_and(checked)
        };
        let get_cb = |id: usize| -> usize {
            // SAFETY: Reads combobox selection from our live filter modal.
            unsafe { GetDlgItem(Some(hwnd), id as i32) }
                .map(|cb| send(cb, CB_GETCURSEL, 0, 0).max(0) as usize)
                .unwrap_or(0)
        };
        let names_only = get_chk(F_NAMES_ONLY);
        let mode = dialogs::MATCHES
            .get(get_cb(F_MATCH))
            .map_or(previous.mode, |(m, _)| *m);
        let duplicate = dialogs::DUPLICATES
            .get(get_cb(F_DUP))
            .map_or_else(|| previous.duplicate.clone(), |(d, _)| d.to_vec());
        let mut sort = dialogs::SORTS
            .get(get_cb(F_SORT))
            .map_or(previous.sort, |(s, _)| *s);
        if !duplicate.is_empty() && duplicate != previous.duplicate && sort == previous.sort {
            sort = SortField::Group;
        }
        if duplicate.is_empty() && sort == SortField::Group {
            sort = SortField::Name;
        }
        (
            names_only,
            QueryOptions {
                mode,
                case_sensitive: get_chk(F_CASE),
                duplicate,
                online_only: get_chk(F_ONLINE),
                include_history: get_chk(F_HISTORY),
                sort,
                descending: get_chk(F_DESC),
                ..previous.clone()
            },
        )
    });
    Ok((rule, changes))
}

// ---------------------------------------------------------------------------
// 3. Scrollable Reference Dialog (Search Syntax & Shortcuts)
// ---------------------------------------------------------------------------

struct ReferenceModal<'a> {
    title: &'a str,
    intro: &'a str,
    col1: &'a str,
    col2: &'a str,
    rows: &'a [(&'a str, &'a str)],
    font: HFONT,
}

pub(super) fn open_reference_dialog(
    owner: HWND,
    title: &str,
    intro: &str,
    col1: &str,
    col2: &str,
    rows: &[(&str, &str)],
) {
    let mut state = ReferenceModal {
        title,
        intro,
        col1,
        col2,
        rows,
        font: HFONT::default(),
    };
    let template = blank_template();
    let Ok(hinstance) = instance() else {
        return;
    };
    // SAFETY: Stack template and `state` outlive the modal message loop.
    let _ = unsafe {
        DialogBoxIndirectParamW(
            Some(hinstance),
            &template.0,
            Some(owner),
            Some(reference_proc),
            LPARAM((&raw mut state) as isize),
        )
    };
}

unsafe extern "system" fn reference_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    // SAFETY: `GWLP_USERDATA` points to the live `ReferenceModal` during this modal session.
    unsafe {
        match message {
            WM_INITDIALOG => {
                let dlg = &mut *(l.0 as *mut ReferenceModal<'_>);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0);
                set_text(hwnd, dlg.title);
                let (dpi, cw, ch) = size_and_center_dialog(hwnd, 620, 440);
                let px = |n: i32| n * dpi as i32 / 96;
                let font = create_message_font(dpi);
                dlg.font = font;
                let pad = px(16);
                let _ = make_ctrl(
                    hwnd,
                    0,
                    w!("STATIC"),
                    dlg.intro,
                    0,
                    font,
                    pad,
                    px(12),
                    cw - 2 * pad,
                    px(24),
                );
                if let Ok(list) = make_ctrl(
                    hwnd,
                    REF_LIST,
                    WC_LISTVIEWW,
                    dlg.title,
                    WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SINGLESEL,
                    font,
                    pad,
                    px(42),
                    cw - 2 * pad,
                    ch - px(96),
                ) {
                    send(
                        list,
                        LVM_SETEXTENDEDLISTVIEWSTYLE,
                        0,
                        (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
                    );
                    apply_explorer_theme(list);
                    lv_insert_col(list, 0, dlg.col1, px(215));
                    lv_insert_col(list, 1, dlg.col2, cw - 2 * pad - px(240));
                    for (i, &(a, b)) in dlg.rows.iter().enumerate() {
                        lv_add_row(list, i, &[a, b]);
                    }
                }
                let by = ch - px(42);
                let _ = make_ctrl(
                    hwnd,
                    REF_COPY,
                    w!("BUTTON"),
                    "复制选中项",
                    WS_TABSTOP.0,
                    font,
                    pad,
                    by,
                    px(108),
                    px(28),
                );
                let _ = make_ctrl(
                    hwnd,
                    IDCANCEL.0 as usize,
                    w!("BUTTON"),
                    "关闭",
                    WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
                    font,
                    cw - pad - px(88),
                    by,
                    px(88),
                    px(28),
                );
                send(hwnd, DM_SETDEFID, IDCANCEL.0 as usize, 0);
                1
            }
            WM_COMMAND => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ReferenceModal<'_>;
                if ptr.is_null() {
                    return 0;
                }
                let dlg = &*ptr;
                let id = w.0 & 0xffff;
                if id == REF_COPY {
                    if let Ok(list) = GetDlgItem(Some(hwnd), REF_LIST as i32)
                        && let Some(row) = lv_selected(list)
                        && let Some(&(sample, _)) = dlg.rows.get(row)
                    {
                        let utf16: Vec<u16> = sample.encode_utf16().collect();
                        let _ = stashfinder_windows::shell::copy_text(&utf16, hwnd.0 as usize);
                    }
                    return 1;
                }
                if id == IDCANCEL.0 as usize || id == IDOK.0 as usize {
                    let _ = EndDialog(hwnd, 0);
                    return 1;
                }
                0
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ReferenceModal<'_>;
                if !ptr.is_null() && !(*ptr).font.is_invalid() {
                    let _ = DeleteObject((*ptr).font.into());
                    (*ptr).font = HFONT::default();
                }
                0
            }
            _ => 0,
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Single-Window Bookmark Manager Dialog
// ---------------------------------------------------------------------------

struct BookmarkModal<'a> {
    app: &'a Desktop,
    manage: bool,
    font: HFONT,
    open_index: Option<usize>,
}

pub(super) fn open_bookmarks_modal(app: &Desktop, manage: bool) -> Option<usize> {
    let mut state = BookmarkModal {
        app,
        manage,
        font: HFONT::default(),
        open_index: None,
    };
    let template = blank_template();
    let Ok(hinstance) = instance() else {
        return None;
    };
    // SAFETY: Stack template and `state` remain live throughout the modal message loop.
    let _ = unsafe {
        DialogBoxIndirectParamW(
            Some(hinstance),
            &template.0,
            Some(app.hwnd),
            Some(bookmark_proc),
            LPARAM((&raw mut state) as isize),
        )
    };
    state.open_index
}

fn fill_bookmark_list(hwnd: HWND, app: &Desktop) {
    // SAFETY: Queries our dialog's live bookmark ListView.
    let Ok(list) = (unsafe { GetDlgItem(Some(hwnd), BM_LIST as i32) }) else {
        return;
    };
    send(list, LVM_DELETEALLITEMS, 0, 0);
    let prefs = app.preferences.borrow();
    for (i, bm) in prefs.search_bookmarks.iter().enumerate() {
        let q = if bm.query.text.is_empty() {
            "（无关键词）"
        } else {
            bm.query.text.as_str()
        };
        let scope = if bm.query.scope.is_some() {
            "指定分区/目录"
        } else {
            "全部已登记分区"
        };
        lv_add_row(list, i, &[&bm.name, q, scope]);
    }
}

unsafe extern "system" fn bookmark_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    // SAFETY: `GWLP_USERDATA` points to the live `BookmarkModal` during this modal session.
    unsafe {
        match message {
            WM_INITDIALOG => {
                let dlg = &mut *(l.0 as *mut BookmarkModal<'_>);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0);
                set_text(
                    hwnd,
                    if dlg.manage {
                        "管理搜索书签"
                    } else {
                        "打开搜索书签"
                    },
                );
                let (dpi, cw, ch) = size_and_center_dialog(hwnd, 560, 376);
                let px = |n: i32| n * dpi as i32 / 96;
                let font = create_message_font(dpi);
                dlg.font = font;
                let pad = px(16);
                if let Ok(list) = make_ctrl(
                    hwnd,
                    BM_LIST,
                    WC_LISTVIEWW,
                    "搜索书签",
                    WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SINGLESEL,
                    font,
                    pad,
                    px(14),
                    cw - 2 * pad,
                    ch - px(68),
                ) {
                    send(
                        list,
                        LVM_SETEXTENDEDLISTVIEWSTYLE,
                        0,
                        (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
                    );
                    apply_explorer_theme(list);
                    lv_insert_col(list, 0, "书签名称", px(156));
                    lv_insert_col(list, 1, "查询内容", px(220));
                    lv_insert_col(list, 2, "范围", px(120));
                    fill_bookmark_list(hwnd, dlg.app);
                }
                let by = ch - px(42);
                if dlg.manage {
                    let _ = make_ctrl(
                        hwnd,
                        BM_RENAME,
                        w!("BUTTON"),
                        "重命名…",
                        WS_TABSTOP.0,
                        font,
                        pad,
                        by,
                        px(84),
                        px(28),
                    );
                    let _ = make_ctrl(
                        hwnd,
                        BM_REMOVE,
                        w!("BUTTON"),
                        "移除",
                        WS_TABSTOP.0,
                        font,
                        pad + px(90),
                        by,
                        px(72),
                        px(28),
                    );
                }
                let _ = make_ctrl(
                    hwnd,
                    BM_OPEN,
                    w!("BUTTON"),
                    "打开",
                    WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
                    font,
                    cw - pad - px(176),
                    by,
                    px(84),
                    px(28),
                );
                let _ = make_ctrl(
                    hwnd,
                    IDCANCEL.0 as usize,
                    w!("BUTTON"),
                    "关闭",
                    WS_TABSTOP.0,
                    font,
                    cw - pad - px(84),
                    by,
                    px(84),
                    px(28),
                );
                send(hwnd, DM_SETDEFID, BM_OPEN, 0);
                1
            }
            WM_NOTIFY if w.0 == BM_LIST => {
                let hdr = &*(l.0 as *const NMHDR);
                if hdr.code == NM_DBLCLK {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BookmarkModal<'_>;
                    if !ptr.is_null()
                        && let Some(row) = lv_selected(hdr.hwndFrom)
                    {
                        (*ptr).open_index = Some(row);
                        let _ = EndDialog(hwnd, 1);
                    }
                    return 1;
                }
                0
            }
            WM_COMMAND => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BookmarkModal<'_>;
                if ptr.is_null() {
                    return 0;
                }
                let dlg = &mut *ptr;
                let id = w.0 & 0xffff;
                match id {
                    BM_OPEN | 1 => {
                        if let Ok(list) = GetDlgItem(Some(hwnd), BM_LIST as i32)
                            && let Some(row) = lv_selected(list)
                        {
                            dlg.open_index = Some(row);
                            let _ = EndDialog(hwnd, 1);
                        }
                        1
                    }
                    BM_RENAME => {
                        if let Ok(list) = GetDlgItem(Some(hwnd), BM_LIST as i32)
                            && let Some(row) = lv_selected(list)
                        {
                            let mut prefs = dlg.app.preferences.borrow().clone();
                            if let Some(bm) = prefs.search_bookmarks.get_mut(row)
                                && let Ok(Some(mut val)) = form(
                                    hwnd,
                                    "重命名搜索书签",
                                    &[Field::Edit("名称", bm.name.clone())],
                                )
                            {
                                bm.name = val.text();
                                if dlg.app.save_preferences(prefs) {
                                    fill_bookmark_list(hwnd, dlg.app);
                                }
                            }
                        }
                        1
                    }
                    BM_REMOVE => {
                        if let Ok(list) = GetDlgItem(Some(hwnd), BM_LIST as i32)
                            && let Some(row) = lv_selected(list)
                        {
                            let mut prefs = dlg.app.preferences.borrow().clone();
                            if row < prefs.search_bookmarks.len()
                                && confirm(
                                    hwnd,
                                    "移除书签",
                                    &format!("移除「{}」？", prefs.search_bookmarks[row].name),
                                )
                            {
                                prefs.search_bookmarks.remove(row);
                                if dlg.app.save_preferences(prefs) {
                                    fill_bookmark_list(hwnd, dlg.app);
                                }
                            }
                        }
                        1
                    }
                    x if x == IDCANCEL.0 as usize => {
                        let _ = EndDialog(hwnd, 0);
                        1
                    }
                    _ => 0,
                }
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BookmarkModal<'_>;
                if !ptr.is_null() && !(*ptr).font.is_invalid() {
                    let _ = DeleteObject((*ptr).font.into());
                    (*ptr).font = HFONT::default();
                }
                0
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_draft_validation_rejects_non_numeric_limit_and_accepts_unlimited() {
        let base = CacheDraft {
            limit_gb_text: "not-a-number".into(),
            unlimited: false,
            images: true,
            videos: true,
            documents: false,
            extensions_text: "psd, heic".into(),
            initial_limit_bytes: Some(2_000_000_000),
            initial_types: ThumbnailTypes::default(),
            summary: String::new(),
        };
        assert!(parse_cache_commit(&base).is_err());

        let mut unlimited = base.clone();
        unlimited.unlimited = true;
        let (limit, types) = parse_cache_commit(&unlimited).unwrap();
        assert_eq!(limit, None);
        assert_eq!(types.extensions, vec!["psd", "heic"]);

        let mut numeric = base;
        numeric.limit_gb_text = "3.5".into();
        let (limit, _) = parse_cache_commit(&numeric).unwrap();
        assert_eq!(limit, Some(3_500_000_000));
    }

    #[test]
    fn summarize_rule_describes_active_filters_concisely() {
        assert_eq!(summarize_rule(&FileFilter::default()), "无限制");
        let rule = FileFilter {
            extensions: vec!["mkv".into(), "mp4".into()],
            size: Range {
                min: Some("1024".into()),
                max: None,
            },
            ..Default::default()
        };
        let summary = summarize_rule(&rule);
        assert!(summary.contains("mkv,mp4"));
        assert!(summary.contains("大小范围"));
    }
}
