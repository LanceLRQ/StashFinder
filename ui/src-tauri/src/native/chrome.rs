use super::{controls::*, theme::*, *};
use std::cell::{Cell, RefCell};
use windows::Win32::{
    Foundation::{COLORREF, SIZE},
    Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DT_CENTER, DT_END_ELLIPSIS,
        DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW,
        EndPaint, GetTextExtentPoint32W, HDC, HFONT, IntersectClipRect, InvalidateRect,
        PAINTSTRUCT, RestoreDC, SRCCOPY, SaveDC, SelectObject, SetBkMode, SetTextColor,
        TRANSPARENT,
    },
    UI::Shell::{DefSubclassProc, SetWindowSubclass},
};

pub(super) const TAB_STRIP_CLASS: PCWSTR = w!("StashFinderTabStrip");
pub(super) const BREADCRUMBS_CLASS: PCWSTR = w!("StashFinderBreadcrumbs");
pub(super) const SPLITTER_CLASS: PCWSTR = w!("StashFinderSplitter");

pub(super) const SPLITTER_TREE_ID: usize = 238;
pub(super) const SPLITTER_PREVIEW_ID: usize = 239;

/// Custom query messages on `StashFinderTabStrip` for deterministic inspection in UI tests.
pub(super) const WM_TAB_IS_OVERVIEW: u32 = WM_APP + 40;
pub(super) const WM_TAB_ACTIVATE_OVERVIEW: u32 = WM_APP + 41;
pub(super) const WM_TAB_OVERVIEW_RECT: u32 = WM_APP + 42;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TabKind {
    Overview,
    Browse,
    Search,
    Tasks,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct TabItem {
    pub kind: TabKind,
    pub title: String,
    pub active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TabHit {
    Overview,
    Tab(usize),
    Close(usize),
    ScrollLeft,
    ScrollRight,
    Add,
}

#[derive(Default)]
pub(super) struct TabStripState {
    items: Vec<TabItem>,
    scroll_px: Cell<i32>,
    hover: Cell<Option<TabHit>>,
    pressed: Cell<Option<TabHit>>,
    tracking: Cell<bool>,
}

#[derive(Debug, PartialEq)]
struct TabLayout {
    overview: RECT,
    divider_x: i32,
    scroll_area: RECT,
    tabs: Vec<(usize, RECT, RECT)>,
    add: RECT,
    scroll_left: Option<(RECT, bool)>,
    scroll_right: Option<(RECT, bool)>,
    max_scroll: i32,
    clamped_scroll: i32,
}

#[derive(PartialEq, Eq)]
pub(super) struct CrumbSegment {
    pub label: String,
    pub command_id: usize,
}

#[derive(Default)]
pub(super) struct BreadcrumbsState {
    segments: RefCell<Vec<CrumbSegment>>,
    placeholder: RefCell<String>,
    hover: Cell<Option<CrumbHit>>,
    tracking: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CrumbHit {
    Segment(usize),
    Overflow,
    Dropdown,
    Blank,
}

#[derive(Debug, PartialEq)]
struct CrumbLayout {
    visible: Vec<(usize, RECT, String)>,
    overflow: Option<RECT>,
    dropdown: RECT,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SplitterKind {
    Tree,
    Preview,
}

#[derive(Default)]
pub(super) struct SplitterState {
    hover: Cell<bool>,
    dragging: Cell<bool>,
    drag_start_x: Cell<i32>,
    start_width: Cell<i32>,
    tracking: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ButtonKind {
    Primary,
    Toolbar,
    Outline,
    Dropdown,
    IconOnly,
    Toggle,
    Pivot,
}

struct ButtonData {
    kind: ButtonKind,
    icon: Option<fn(Glyphs) -> &'static str>,
    hover: bool,
    pressed: bool,
    tracking: bool,
}

pub(super) fn register_classes(hinstance: HINSTANCE) -> Result<()> {
    // SAFETY: Each custom class is registered once per process with valid static callbacks.
    unsafe {
        let arrow = LoadCursorW(None, IDC_ARROW)?;
        let size_we = LoadCursorW(None, IDC_SIZEWE)?;
        for (name, proc, cursor) in [
            (TAB_STRIP_CLASS, tab_strip_proc as WndprocFn, arrow),
            (BREADCRUMBS_CLASS, breadcrumbs_proc as WndprocFn, arrow),
            (SPLITTER_CLASS, splitter_proc as WndprocFn, size_we),
        ] {
            let atom = RegisterClassW(&WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                hInstance: hinstance,
                lpszClassName: name,
                lpfnWndProc: Some(proc),
                hCursor: cursor,
                ..Default::default()
            });
            if atom == 0 {
                let err = windows::core::Error::from_thread();
                // Ignore ERROR_CLASS_ALREADY_EXISTS (1410) when re-entering in tests.
                if err.code().0 != -2147023486_i32 {
                    return Err(err.into());
                }
            }
        }
    }
    Ok(())
}

type WndprocFn = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

pub(super) fn install_flat_button(
    hwnd: HWND,
    kind: ButtonKind,
    icon: Option<fn(Glyphs) -> &'static str>,
) -> Result<()> {
    let data = Box::into_raw(Box::new(ButtonData {
        kind,
        icon,
        hover: false,
        pressed: false,
        tracking: false,
    }));
    // SAFETY: `data` lives until `WM_NCDESTROY` frees it inside `flat_button_proc`.
    let ok = unsafe { SetWindowSubclass(hwnd, Some(flat_button_proc), 2, data as usize) };
    if !ok.as_bool() {
        // SAFETY: Reclaim `data` if subclassing failed.
        unsafe { drop(Box::from_raw(data)) };
        anyhow::bail!("无法安装原生扁平按钮样式");
    }
    Ok(())
}

pub(super) fn draw_dark_header(theme: &Theme, draw: &NMCUSTOMDRAW) -> LRESULT {
    let p = theme.palette;
    let header = draw.hdr.hwndFrom;
    let dc = draw.hdc;
    if draw.dwDrawStage == CDDS_PREPAINT {
        return LRESULT((CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as isize);
    }
    if draw.dwDrawStage == CDDS_POSTPAINT {
        let count = send(header, HDM_GETITEMCOUNT, 0, 0);
        let mut tail = draw.rc;
        if count > 0 {
            let last = send(header, HDM_ORDERTOINDEX, count as usize - 1, 0);
            let mut item = RECT::default();
            if send(
                header,
                HDM_GETITEMRECT,
                last as usize,
                (&raw mut item) as isize,
            ) != 0
            {
                tail.left = tail.left.max(item.right);
            }
        }
        if tail.left < tail.right {
            fill_solid(dc, tail, p.chrome_bg);
        }
    }
    if draw.dwDrawStage != CDDS_ITEMPREPAINT {
        return LRESULT(CDRF_DODEFAULT as isize);
    }
    let mut title = [0u16; 128];
    let mut item = HDITEMW {
        mask: HDI_TEXT | HDI_FORMAT,
        pszText: PWSTR(title.as_mut_ptr()),
        cchTextMax: title.len() as i32,
        ..Default::default()
    };
    if send(
        header,
        HDM_GETITEMW,
        draw.dwItemSpec,
        (&raw mut item) as isize,
    ) == 0
    {
        return LRESULT(CDRF_DODEFAULT as isize);
    }
    let mut rect = draw.rc;
    let bg = if draw.uItemState.contains(CDIS_SELECTED) {
        p.press_button
    } else if draw.uItemState.contains(CDIS_HOT) {
        p.hover_button
    } else {
        p.chrome_bg
    };
    fill_solid(dc, rect, bg);
    draw_line(
        dc,
        rect.right - 1,
        rect.top,
        rect.right - 1,
        rect.bottom,
        p.border,
    );
    let pad = scale_px(6, theme.dpi);
    rect.left += pad;
    rect.right -= pad;
    if item.fmt.0 & (HDF_SORTUP.0 | HDF_SORTDOWN.0) != 0 {
        let mut arrow = rect;
        arrow.left = (arrow.right - 2 * pad).max(rect.left);
        rect.right = arrow.left;
        draw_text(
            dc,
            theme.small,
            if item.fmt.0 & HDF_SORTUP.0 != 0 {
                "▴"
            } else {
                "▾"
            },
            arrow,
            p.text_muted,
            (DT_VCENTER | DT_CENTER | DT_SINGLELINE).0,
        );
    }
    let len = title.iter().position(|&c| c == 0).unwrap_or(title.len());
    draw_text(
        dc,
        theme.regular,
        &String::from_utf16_lossy(&title[..len]),
        rect,
        p.text,
        (DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS).0,
    );
    LRESULT(CDRF_SKIPDEFAULT as isize)
}

pub(super) unsafe extern "system" fn status_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if matches!(message, WM_PAINT | WM_ERASEBKGND)
        && let Some(app) = DESKTOP.with(|d| d.borrow().clone())
        && app.theme.borrow().appearance == Appearance::Dark
    {
        if message == WM_ERASEBKGND {
            return LRESULT(1);
        }
        with_double_buffer(hwnd, |dc, rect| {
            let theme = app.theme.borrow();
            let p = theme.palette;
            fill_solid(dc, rect, p.chrome_bg);
            draw_line(dc, rect.left, rect.top, rect.right, rect.top, p.border);
            let padding = scale_px(6, theme.dpi);
            for (index, label) in [&app.status_left, &app.status_right]
                .into_iter()
                .enumerate()
            {
                let mut part = RECT::default();
                if send(hwnd, SB_GETRECT, index, (&raw mut part) as isize) != 0 {
                    part.left += padding;
                    part.right -= padding;
                    draw_text(
                        dc,
                        theme.small,
                        &label.borrow(),
                        part,
                        p.text,
                        (DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX).0,
                    );
                }
            }
            // SAFETY: Query the live owner to match the native resize grip's visibility.
            if !unsafe { IsZoomed(app.hwnd) }.as_bool() {
                for offset in [4, 8, 12] {
                    let offset = scale_px(offset, theme.dpi);
                    draw_line(
                        dc,
                        rect.right - offset,
                        rect.bottom - 2,
                        rect.right - 2,
                        rect.bottom - offset,
                        p.control_border,
                    );
                }
            }
        });
        return LRESULT(0);
    }
    // SAFETY: Preserve native behavior for status messages, accessibility, and system contrast.
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

pub(super) fn invalidate(hwnd: HWND) {
    // SAFETY: Invalidating a child control on the UI thread requests a clean repaint.
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: `track` is valid for this call and targets a window on the UI thread.
    let _ = unsafe { TrackMouseEvent(&mut track) };
}

fn with_double_buffer(hwnd: HWND, paint: impl FnOnce(HDC, RECT)) {
    let mut ps = PAINTSTRUCT::default();
    let mut rect = RECT::default();
    // SAFETY: Standard Win32 double-buffered `BeginPaint`/`EndPaint` pair on our own window.
    unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        let _ = GetClientRect(hwnd, &mut rect);
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        let mem = CreateCompatibleDC(Some(dc));
        let bmp = CreateCompatibleBitmap(dc, width, height);
        if !mem.is_invalid() && !bmp.is_invalid() {
            let old = SelectObject(mem, bmp.into());
            paint(mem, rect);
            let _ = BitBlt(dc, 0, 0, width, height, Some(mem), 0, 0, SRCCOPY);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
        } else {
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp.into());
            }
            if !mem.is_invalid() {
                let _ = DeleteDC(mem);
            }
            paint(dc, rect);
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

pub(super) fn measure_text(dc: HDC, font: HFONT, label: &str) -> i32 {
    if label.is_empty() {
        return 0;
    }
    let wide: Vec<u16> = label.encode_utf16().collect();
    let mut size = SIZE::default();
    // SAFETY: Selects `font` temporarily on `dc` to measure UTF-16 text extent.
    unsafe {
        let old = SelectObject(dc, font.into());
        let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
        SelectObject(dc, old);
    }
    size.cx
}

fn draw_text(dc: HDC, font: HFONT, label: &str, mut rect: RECT, color: COLORREF, flags: u32) {
    if label.is_empty() || rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let mut wide: Vec<u16> = label.encode_utf16().collect();
    // SAFETY: Draws a valid UTF-16 buffer into `dc` using a live `font`.
    unsafe {
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        let _ = DrawTextW(
            dc,
            &mut wide,
            &mut rect,
            windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(flags),
        );
        SelectObject(dc, old);
    }
}

fn rect_contains(rect: RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

fn point_from_lparam(l: LPARAM) -> POINT {
    POINT {
        x: i32::from(l.0 as i16),
        y: i32::from((l.0 >> 16) as i16),
    }
}

// ---------------------------------------------------------------------------
// TabStrip: Unified Windows 11 File Explorer style tab bar
// ---------------------------------------------------------------------------

impl Desktop {
    pub(super) fn sync_tab_strip(&self) {
        let (items, active_index) = {
            let tabs = self.tabs.borrow();
            let active = tabs.active;
            let items = tabs
                .items
                .iter()
                .enumerate()
                .map(|(i, tab)| TabItem {
                    kind: match tab.pane {
                        Page::Overview => TabKind::Overview,
                        Page::Browse(_) => TabKind::Browse,
                        Page::Search(_) => TabKind::Search,
                        Page::Tasks => TabKind::Tasks,
                    },
                    title: tab.title(),
                    active: i == active,
                })
                .collect::<Vec<_>>();
            (items, active)
        };
        let changed = {
            let mut state = self.tab_strip_state.borrow_mut();
            if state.items == items {
                false
            } else {
                state.items = items;
                true
            }
        };
        if changed {
            self.ensure_active_tab_visible(active_index);
            invalidate(self.tab_strip);
        }
    }

    pub(super) fn ensure_active_tab_visible(&self, active_index: usize) {
        if active_index == 0 {
            return;
        }
        let mut rect = RECT::default();
        // SAFETY: Queries client rect of our live tab strip on the UI thread.
        if unsafe { GetClientRect(self.tab_strip, &mut rect) }.is_err() || rect.right <= 0 {
            return;
        }
        let dpi = self.theme.borrow().dpi as i32;
        let state = self.tab_strip_state.borrow();
        let widths = self.measure_tab_widths(&state.items);
        let layout =
            compute_tab_layout(rect.right, rect.bottom, dpi, &widths, state.scroll_px.get());
        let target_doc = active_index - 1;
        let doc_x: i32 = widths.iter().skip(1).take(target_doc).sum();
        let doc_w = widths.get(active_index).copied().unwrap_or(0);
        let view_w = (layout.scroll_area.right - layout.scroll_area.left).max(0);
        let mut scroll = layout.clamped_scroll;
        if doc_x < scroll {
            scroll = doc_x;
        } else if doc_x + doc_w > scroll + view_w {
            scroll = (doc_x + doc_w - view_w).max(0);
        }
        state.scroll_px.set(scroll.clamp(0, layout.max_scroll));
    }

    fn measure_tab_widths(&self, items: &[TabItem]) -> Vec<i32> {
        let theme = self.theme.borrow();
        let dpi = theme.dpi as i32;
        let px = |n: i32| n * dpi / 96;
        // SAFETY: Temporary memory DC for measuring tab titles without painting.
        let dc = unsafe { CreateCompatibleDC(None) };
        let widths = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let text_w = if dc.is_invalid() {
                    item.title.chars().count() as i32 * px(10)
                } else {
                    measure_text(
                        dc,
                        if item.active {
                            theme.semibold
                        } else {
                            theme.regular
                        },
                        &item.title,
                    )
                };
                if i == 0 {
                    // Pinned overview tab: icon + label + horizontal padding.
                    (text_w + px(42)).clamp(px(74), px(112))
                } else {
                    // Document tab: icon + title + close button + comfortable Win11 spacing.
                    (text_w + px(68)).clamp(px(108), px(216))
                }
            })
            .collect();
        if !dc.is_invalid() {
            // SAFETY: Temporary measurement DC owned by this function.
            let _ = unsafe { DeleteDC(dc) };
        }
        widths
    }

    fn tab_strip_layout(&self, rect: RECT) -> TabLayout {
        let dpi = self.theme.borrow().dpi as i32;
        let state = self.tab_strip_state.borrow();
        let widths = self.measure_tab_widths(&state.items);
        let layout =
            compute_tab_layout(rect.right, rect.bottom, dpi, &widths, state.scroll_px.get());
        state.scroll_px.set(layout.clamped_scroll);
        layout
    }
}

fn compute_tab_layout(
    width: i32,
    height: i32,
    dpi: i32,
    widths: &[i32],
    scroll_px: i32,
) -> TabLayout {
    let px = |n: i32| n * dpi / 96;
    let top_pad = px(6);
    let left_pad = px(8);
    let right_pad = px(8);
    let tab_top = top_pad;
    let tab_bottom = height;
    let overview_w = widths.first().copied().unwrap_or(px(78));
    let overview = RECT {
        left: left_pad,
        top: tab_top,
        right: (left_pad + overview_w).min(width - right_pad),
        bottom: tab_bottom,
    };
    let divider_x = overview.right + px(6);
    let docs_start = divider_x + px(7);
    let add_w = px(30);
    let add_gap = px(4);
    let total_docs_w: i32 = widths.iter().skip(1).sum();
    let max_docs_space = (width - right_pad - add_w - add_gap - docs_start).max(0);
    let overflowing = total_docs_w > max_docs_space && widths.len() > 1;
    let nav_btn = px(24);
    let nav_gap = px(2);
    let (scroll_area_right, scroll_left_rect, scroll_right_rect) = if overflowing {
        let right_x = width - right_pad - add_w - add_gap;
        let r_btn = RECT {
            left: (right_x - nav_btn).max(docs_start),
            top: tab_top + px(3),
            right: right_x.max(docs_start),
            bottom: tab_bottom - px(3),
        };
        let l_btn = RECT {
            left: (r_btn.left - nav_gap - nav_btn).max(docs_start),
            top: tab_top + px(3),
            right: (r_btn.left - nav_gap).max(docs_start),
            bottom: tab_bottom - px(3),
        };
        (
            (l_btn.left - px(4)).max(docs_start),
            Some(l_btn),
            Some(r_btn),
        )
    } else {
        (
            (width - right_pad - add_w - add_gap).max(docs_start),
            None,
            None,
        )
    };
    let scroll_area = RECT {
        left: docs_start,
        top: tab_top,
        right: scroll_area_right,
        bottom: tab_bottom,
    };
    let view_w = (scroll_area.right - scroll_area.left).max(0);
    let max_scroll = (total_docs_w - view_w).max(0);
    let clamped_scroll = scroll_px.clamp(0, max_scroll);

    let close_size = px(20);
    let close_margin = px(6);
    let mut tabs = Vec::with_capacity(widths.len().saturating_sub(1));
    let mut x = docs_start - clamped_scroll;
    for (offset, &w) in widths.iter().skip(1).enumerate() {
        let index = offset + 1;
        let tab_rect = RECT {
            left: x,
            top: tab_top,
            right: x + w,
            bottom: tab_bottom,
        };
        x += w;
        if tab_rect.right <= scroll_area.left || tab_rect.left >= scroll_area.right {
            continue;
        }
        let cy = (tab_top + tab_bottom) / 2;
        let close_rect = RECT {
            left: tab_rect.right - close_margin - close_size - px(2),
            top: cy - close_size / 2,
            right: tab_rect.right - close_margin - px(2),
            bottom: cy - close_size / 2 + close_size,
        };
        tabs.push((index, tab_rect, close_rect));
    }

    let add_left = if overflowing {
        width - right_pad - add_w
    } else {
        (docs_start + total_docs_w + add_gap).min(width - right_pad - add_w)
    }
    .max(docs_start);
    let add = RECT {
        left: add_left,
        top: tab_top + px(2),
        right: add_left + add_w,
        bottom: tab_bottom - px(2),
    };

    TabLayout {
        overview,
        divider_x,
        scroll_area,
        tabs,
        add,
        scroll_left: scroll_left_rect.map(|r| (r, clamped_scroll > 0)),
        scroll_right: scroll_right_rect.map(|r| (r, clamped_scroll < max_scroll)),
        max_scroll,
        clamped_scroll,
    }
}

fn hit_test_tab_strip(layout: &TabLayout, pt: POINT) -> Option<TabHit> {
    if rect_contains(layout.overview, pt.x, pt.y) {
        return Some(TabHit::Overview);
    }
    if rect_contains(layout.add, pt.x, pt.y) {
        return Some(TabHit::Add);
    }
    if let Some((r, _)) = layout.scroll_left
        && rect_contains(r, pt.x, pt.y)
    {
        return Some(TabHit::ScrollLeft);
    }
    if let Some((r, _)) = layout.scroll_right
        && rect_contains(r, pt.x, pt.y)
    {
        return Some(TabHit::ScrollRight);
    }
    if rect_contains(layout.scroll_area, pt.x, pt.y) {
        for &(index, tab_rect, close_rect) in &layout.tabs {
            if rect_contains(tab_rect, pt.x, pt.y) {
                if close_rect.right - close_rect.left >= 10 && rect_contains(close_rect, pt.x, pt.y)
                {
                    return Some(TabHit::Close(index));
                }
                return Some(TabHit::Tab(index));
            }
        }
    }
    None
}

unsafe extern "system" fn tab_strip_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    let Some(app) = DESKTOP.with(|d| d.borrow().clone()) else {
        // SAFETY: Forward messages during creation/destruction before Desktop is installed.
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    };
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        TCM_GETITEMCOUNT => {
            let count = app.tab_strip_state.borrow().items.len().saturating_sub(1);
            return LRESULT(count as isize);
        }
        TCM_GETROWCOUNT => return LRESULT(1),
        WM_TAB_IS_OVERVIEW => {
            let is_overview = app.tabs.borrow().active == 0;
            return LRESULT(isize::from(is_overview));
        }
        WM_TAB_ACTIVATE_OVERVIEW => {
            app.activate(0);
            return LRESULT(1);
        }
        WM_TAB_OVERVIEW_RECT => {
            if l.0 != 0 {
                let mut client = RECT::default();
                // SAFETY: Computes the overview tab rectangle in client coordinates for tests.
                if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                    let layout = app.tab_strip_layout(client);
                    // SAFETY: Caller passes a valid writable `RECT` pointer in-process.
                    unsafe { *(l.0 as *mut RECT) = layout.overview };
                    return LRESULT(1);
                }
            }
            return LRESULT(0);
        }
        WM_PAINT => {
            with_double_buffer(hwnd, |dc, rect| paint_tab_strip(&app, dc, rect));
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let mut client = RECT::default();
            // SAFETY: Queries client rect of our live tab strip.
            if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                let layout = app.tab_strip_layout(client);
                let hit = hit_test_tab_strip(&layout, point_from_lparam(l));
                let state = app.tab_strip_state.borrow();
                if !state.tracking.replace(true) {
                    track_leave(hwnd);
                }
                if state.hover.replace(hit) != hit {
                    invalidate(hwnd);
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            let state = app.tab_strip_state.borrow();
            state.tracking.set(false);
            if state.hover.replace(None).is_some() {
                invalidate(hwnd);
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = i16::from_ne_bytes(((w.0 >> 16) as u16).to_ne_bytes()) as i32;
            let mut client = RECT::default();
            // SAFETY: Queries client rect of our live tab strip.
            if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                let layout = app.tab_strip_layout(client);
                if layout.max_scroll > 0 {
                    let step = (app.theme.borrow().dpi as i32 * 64 / 96).max(32);
                    let next = if delta > 0 {
                        layout.clamped_scroll - step
                    } else {
                        layout.clamped_scroll + step
                    }
                    .clamp(0, layout.max_scroll);
                    app.tab_strip_state.borrow().scroll_px.set(next);
                    invalidate(hwnd);
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let mut client = RECT::default();
            // SAFETY: Queries client rect of our live tab strip.
            if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                let layout = app.tab_strip_layout(client);
                let hit = hit_test_tab_strip(&layout, point_from_lparam(l));
                match hit {
                    Some(TabHit::Overview) => app.activate(0),
                    Some(TabHit::Tab(i)) => app.activate(i),
                    Some(TabHit::ScrollLeft) => {
                        let step = (app.theme.borrow().dpi as i32 * 140 / 96).max(80);
                        let next = (layout.clamped_scroll - step).clamp(0, layout.max_scroll);
                        app.tab_strip_state.borrow().scroll_px.set(next);
                        invalidate(hwnd);
                    }
                    Some(TabHit::ScrollRight) => {
                        let step = (app.theme.borrow().dpi as i32 * 140 / 96).max(80);
                        let next = (layout.clamped_scroll + step).clamp(0, layout.max_scroll);
                        app.tab_strip_state.borrow().scroll_px.set(next);
                        invalidate(hwnd);
                    }
                    Some(target @ (TabHit::Close(_) | TabHit::Add)) => {
                        app.tab_strip_state.borrow().pressed.set(Some(target));
                        // SAFETY: Captures mouse until release so moving away cancels close/add.
                        let _ = unsafe { SetCapture(hwnd) };
                        invalidate(hwnd);
                    }
                    None => {}
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let pressed = app.tab_strip_state.borrow().pressed.take();
            if let Some(target) = pressed {
                // SAFETY: Matches the `SetCapture` acquired on `WM_LBUTTONDOWN`.
                let _ = unsafe { ReleaseCapture() };
                let mut client = RECT::default();
                // SAFETY: Queries client rect of our live tab strip.
                if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                    let layout = app.tab_strip_layout(client);
                    let hit = hit_test_tab_strip(&layout, point_from_lparam(l));
                    if hit == Some(target) {
                        match target {
                            TabHit::Close(index) => app.close_at(index),
                            TabHit::Add => app.new_browse(None),
                            _ => {}
                        }
                    }
                }
                invalidate(hwnd);
                return LRESULT(0);
            }
        }
        WM_MBUTTONUP => {
            let mut client = RECT::default();
            // SAFETY: Queries client rect of our live tab strip.
            if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                let layout = app.tab_strip_layout(client);
                if let Some(TabHit::Tab(i) | TabHit::Close(i)) =
                    hit_test_tab_strip(&layout, point_from_lparam(l))
                {
                    app.close_at(i);
                }
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let pt = point_from_lparam(l);
            let mut screen = pt;
            // SAFETY: Converts client coordinates to screen coordinates for popup placement.
            let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut screen) };
            let mut client = RECT::default();
            // SAFETY: Queries client rect of our live tab strip.
            if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                let layout = app.tab_strip_layout(client);
                match hit_test_tab_strip(&layout, pt) {
                    Some(TabHit::Tab(i) | TabHit::Close(i)) => {
                        app.activate(i);
                        app.context_menu(
                            &[
                                (CLOSE_TAB, "关闭标签页"),
                                (0, ""),
                                (NEW_BROWSE, "新建浏览标签页"),
                                (NEW_SEARCH, "新建搜索标签页"),
                            ],
                            Some(screen),
                        );
                    }
                    _ => {
                        app.context_menu(
                            &[
                                (NEW_BROWSE, "新建浏览标签页"),
                                (NEW_SEARCH, "新建搜索标签页"),
                            ],
                            Some(screen),
                        );
                    }
                }
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            if app.tab_strip_state.borrow().pressed.take().is_some() {
                invalidate(hwnd);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Standard fallback for unhandled messages.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

fn paint_tab_strip(app: &Desktop, dc: HDC, rect: RECT) {
    let layout = app.tab_strip_layout(rect);
    let theme = app.theme.borrow();
    let p = theme.palette;
    let dpi = theme.dpi as i32;
    let px = |n: i32| n * dpi / 96;
    let state = app.tab_strip_state.borrow();
    let hover = state.hover.get();
    let pressed = state.pressed.get();

    // Tab strip base background + bottom 1px hairline (active tab paints seamlessly over it).
    fill_solid(dc, rect, p.tab_strip_bg);
    draw_line(
        dc,
        rect.left,
        rect.bottom - 1,
        rect.right,
        rect.bottom - 1,
        p.border,
    );

    // 1. Pinned Overview tab.
    if let Some(home) = state.items.first() {
        paint_single_tab(
            dc,
            &theme,
            home,
            layout.overview,
            None,
            hover == Some(TabHit::Overview),
            false,
            false,
            px,
        );
    }

    // Subtle vertical separator between Overview and document tabs.
    draw_line(
        dc,
        layout.divider_x,
        layout.overview.top + px(6),
        layout.divider_x,
        layout.overview.bottom - px(7),
        p.control_border,
    );

    // 2. Scrollable document tabs clipped cleanly to `layout.scroll_area`.
    // SAFETY: Saves DC clipping state and restores it right after painting document tabs.
    let saved_dc = unsafe {
        let saved = SaveDC(dc);
        let _ = IntersectClipRect(
            dc,
            layout.scroll_area.left,
            rect.top,
            layout.scroll_area.right,
            rect.bottom,
        );
        saved
    };
    let active_idx = state.items.iter().position(|t| t.active);
    for (pos, &(index, tab_rect, close_rect)) in layout.tabs.iter().enumerate() {
        let Some(item) = state.items.get(index) else {
            continue;
        };
        let is_hover = matches!(hover, Some(TabHit::Tab(i) | TabHit::Close(i)) if i == index);
        let close_hover = hover == Some(TabHit::Close(index));
        let close_pressed = pressed == Some(TabHit::Close(index));
        paint_single_tab(
            dc,
            &theme,
            item,
            tab_rect,
            Some(close_rect),
            is_hover,
            close_hover,
            close_pressed,
            px,
        );
        // Subtle separator between adjacent inactive tabs (Windows 11 Explorer detail).
        let next_index = layout.tabs.get(pos + 1).map(|t| t.0);
        if !item.active
            && next_index.is_some_and(|n| active_idx != Some(n))
            && !is_hover
            && !matches!(hover, Some(TabHit::Tab(i) | TabHit::Close(i)) if Some(i) == next_index)
        {
            draw_line(
                dc,
                tab_rect.right - 1,
                tab_rect.top + px(7),
                tab_rect.right - 1,
                tab_rect.bottom - px(7),
                p.control_border,
            );
        }
    }
    if saved_dc != 0 {
        // SAFETY: Matches the `SaveDC` call directly above on the same DC.
        let _ = unsafe { RestoreDC(dc, saved_dc) };
    }

    // 3. Overflow scroll arrows when tabs exceed width.
    if let Some((r, enabled)) = layout.scroll_left {
        paint_strip_icon_btn(
            dc,
            &theme,
            r,
            theme.glyphs.chevron_left(),
            enabled,
            enabled && hover == Some(TabHit::ScrollLeft),
            false,
            px,
        );
    }
    if let Some((r, enabled)) = layout.scroll_right {
        paint_strip_icon_btn(
            dc,
            &theme,
            r,
            theme.glyphs.chevron_right(),
            enabled,
            enabled && hover == Some(TabHit::ScrollRight),
            false,
            px,
        );
    }

    // 4. New tab `+` button.
    paint_strip_icon_btn(
        dc,
        &theme,
        layout.add,
        theme.glyphs.add(),
        true,
        hover == Some(TabHit::Add),
        pressed == Some(TabHit::Add),
        px,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_single_tab(
    dc: HDC,
    theme: &Theme,
    item: &TabItem,
    tab_rect: RECT,
    close_rect: Option<RECT>,
    is_hover: bool,
    close_hover: bool,
    close_pressed: bool,
    px: impl Fn(i32) -> i32,
) {
    let p = theme.palette;
    if item.active {
        // Lifted Win11 tab card: rounded top corners, seamlessly merges into chrome_bg below.
        let card = RECT {
            left: tab_rect.left,
            top: tab_rect.top,
            right: tab_rect.right,
            bottom: tab_rect.bottom + px(6),
        };
        draw_rounded_box(dc, card, px(6), p.chrome_bg, Some(p.border));
        // Overpaint the bottom hairline so active tab fuses cleanly with the command bar.
        fill_solid(
            dc,
            RECT {
                left: tab_rect.left + 1,
                top: tab_rect.bottom - 2,
                right: tab_rect.right - 1,
                bottom: tab_rect.bottom,
            },
            p.chrome_bg,
        );
    } else if is_hover {
        let pill = RECT {
            left: tab_rect.left + px(2),
            top: tab_rect.top + px(2),
            right: tab_rect.right - px(2),
            bottom: tab_rect.bottom - px(3),
        };
        draw_rounded_box(dc, pill, px(5), p.hover_tab, None);
    }

    let glyph = match item.kind {
        TabKind::Overview => theme.glyphs.home(),
        TabKind::Browse => theme.glyphs.folder(),
        TabKind::Search => theme.glyphs.search(),
        TabKind::Tasks => theme.glyphs.tasks(),
    };
    let icon_rect = RECT {
        left: tab_rect.left + px(10),
        top: tab_rect.top + px(1),
        right: (tab_rect.left + px(26)).min(tab_rect.right),
        bottom: tab_rect.bottom - px(1),
    };
    let icon_color = if item.active && theme.appearance != Appearance::HighContrast {
        p.accent
    } else {
        p.text_muted
    };
    draw_text(
        dc,
        theme.icon,
        glyph,
        icon_rect,
        icon_color,
        (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
    );

    let text_right = close_rect.map_or(tab_rect.right - px(10), |c| c.left - px(4));
    let text_rect = RECT {
        left: icon_rect.right + px(6),
        top: tab_rect.top + px(1),
        right: text_right.max(icon_rect.right),
        bottom: tab_rect.bottom - px(1),
    };
    draw_text(
        dc,
        if item.active {
            theme.semibold
        } else {
            theme.regular
        },
        &item.title,
        text_rect,
        if item.active { p.text } else { p.text_muted },
        (DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX).0,
    );

    if let Some(close) = close_rect
        && close.right - close.left >= px(14)
    {
        if close_pressed {
            draw_rounded_box(dc, close, px(4), p.press_button, None);
        } else if close_hover {
            draw_rounded_box(dc, close, px(4), p.close_hover, None);
        }
        draw_text(
            dc,
            theme.icon_small,
            theme.glyphs.close(),
            close,
            if close_hover || item.active {
                p.text
            } else {
                p.text_muted
            },
            (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_strip_icon_btn(
    dc: HDC,
    theme: &Theme,
    rect: RECT,
    glyph: &str,
    enabled: bool,
    hover: bool,
    pressed: bool,
    px: impl Fn(i32) -> i32,
) {
    let p = theme.palette;
    if enabled && pressed {
        draw_rounded_box(dc, rect, px(4), p.press_button, None);
    } else if enabled && hover {
        draw_rounded_box(dc, rect, px(4), p.hover_tab, None);
    }
    draw_text(
        dc,
        theme.icon_small,
        glyph,
        rect,
        if enabled { p.text } else { p.text_disabled },
        (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
    );
}

// ---------------------------------------------------------------------------
// Breadcrumbs: Interactive Windows 11 Explorer Address Bar
// ---------------------------------------------------------------------------

impl Desktop {
    pub(super) fn sync_breadcrumbs(&self, segments: Vec<CrumbSegment>, placeholder: String) {
        let mut cur_segs = self.breadcrumbs_state.segments.borrow_mut();
        let mut cur_placeholder = self.breadcrumbs_state.placeholder.borrow_mut();
        if *cur_segs == segments && *cur_placeholder == placeholder {
            return;
        }
        *cur_segs = segments;
        *cur_placeholder = placeholder;
        drop(cur_segs);
        drop(cur_placeholder);
        invalidate(self.path);
    }

    pub(super) fn scope_path_label(&self, path: &str) -> String {
        let theme = self.theme.borrow();
        let frame = self.query_frame.get();
        let width = (frame.right - frame.left).min(scale_px(320, theme.dpi));
        // SAFETY: This temporary DC is used only to measure the menu text.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return compact_scope_path(path, |s| s.chars().count() <= 24);
        }
        let label = compact_scope_path(path, |s| measure_text(dc, theme.regular, s) <= width);
        // SAFETY: measure_text restored the original font before returning.
        let _ = unsafe { DeleteDC(dc) };
        label
    }

    fn measure_crumb_widths(&self, segments: &[CrumbSegment]) -> Vec<i32> {
        let theme = self.theme.borrow();
        let dpi = theme.dpi as i32;
        let px = |n: i32| n * dpi / 96;
        // SAFETY: Temporary memory DC for measuring breadcrumb labels.
        let dc = unsafe { CreateCompatibleDC(None) };
        let widths = segments
            .iter()
            .enumerate()
            .map(|(i, seg)| {
                let text_w = if dc.is_invalid() {
                    seg.label.chars().count() as i32 * px(9)
                } else {
                    measure_text(
                        dc,
                        if i + 1 == segments.len() {
                            theme.semibold
                        } else {
                            theme.regular
                        },
                        &seg.label,
                    )
                };
                (text_w + px(14)).clamp(px(32), px(220))
            })
            .collect();
        if !dc.is_invalid() {
            // SAFETY: Temporary measurement DC owned by this function.
            let _ = unsafe { DeleteDC(dc) };
        }
        widths
    }
}

fn compact_scope_path(path: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(path) {
        return path.to_owned();
    }
    let mut short = path.to_owned();
    if let Some((root, rest)) = path.split_once('\\')
        && let Some((parents, folder)) = rest.rsplit_once('\\')
    {
        short = format!(r"{root}\…\{folder}");
        if fits(&short) {
            for (i, _) in parents.rmatch_indices('\\') {
                let candidate = format!(r"{root}\…\{}", &rest[i + 1..]);
                if !fits(&candidate) {
                    break;
                }
                short = candidate;
            }
            return short;
        }
    }

    // Even the last folder is too wide. Keep both ends at Unicode character boundaries.
    let chars: Vec<_> = short.chars().collect();
    let mut label = "…".to_owned();
    for keep in 1..chars.len() {
        let mut candidate = String::from_iter(&chars[..keep.div_ceil(2)]);
        candidate.push('…');
        candidate.extend(&chars[chars.len() - keep / 2..]);
        if !fits(&candidate) {
            break;
        }
        label = candidate;
    }
    label
}

fn compute_crumb_layout(rect: RECT, dpi: i32, labels: &[String], widths: &[i32]) -> CrumbLayout {
    let px = |n: i32| n * dpi / 96;
    let dropdown_w = px(26);
    let dropdown = RECT {
        left: (rect.right - dropdown_w - px(2)).max(rect.left),
        top: rect.top + px(2),
        right: (rect.right - px(2)).max(rect.left),
        bottom: rect.bottom - px(2),
    };
    let start_x = rect.left + px(28);
    let max_right = (dropdown.left - px(4)).max(start_x);
    let sep_w = px(14);
    let ellipsis_w = px(24);
    let seg_top = rect.top + px(3);
    let seg_bottom = rect.bottom - px(3);

    if labels.is_empty() {
        return CrumbLayout {
            visible: vec![],
            overflow: None,
            dropdown,
        };
    }

    // Keep the volume (index 0) and as many trailing segments as fit cleanly.
    let total_all: i32 =
        widths.iter().sum::<i32>() + (labels.len().saturating_sub(1) as i32) * sep_w;
    let avail = (max_right - start_x).max(0);
    // On very narrow bars, the overflow menu provides the volume and all ancestors.
    let (included, has_overflow): (Vec<usize>, bool) =
        if total_all > avail && labels.len() > 1 && avail < px(112) {
            (vec![labels.len() - 1], true)
        } else if total_all <= avail || labels.len() <= 2 {
            ((0..labels.len()).collect(), false)
        } else {
            let mut kept_tail = vec![labels.len() - 1];
            let mut used = widths[0] + sep_w + ellipsis_w + sep_w + widths[labels.len() - 1];
            for idx in (1..labels.len() - 1).rev() {
                let add = widths[idx] + sep_w;
                if used + add <= avail {
                    used += add;
                    kept_tail.push(idx);
                } else {
                    break;
                }
            }
            kept_tail.reverse();
            let mut list = Vec::with_capacity(1 + kept_tail.len());
            list.push(0);
            list.extend(kept_tail);
            (list, true)
        };

    let mut visible = Vec::with_capacity(included.len());
    let mut overflow = None;
    let mut x = start_x;
    for (pos, &idx) in included.iter().enumerate() {
        if has_overflow && (pos == 1 || included.len() == 1) {
            let r = RECT {
                left: x,
                top: seg_top,
                right: (x + ellipsis_w).min(max_right),
                bottom: seg_bottom,
            };
            overflow = Some(r);
            x = r.right + sep_w;
        }
        let mut w = widths[idx];
        if idx == 0 && included.len() > 1 && total_all > avail {
            let separators = if has_overflow {
                2 * sep_w + ellipsis_w
            } else {
                sep_w
            };
            let reserve = widths[labels.len() - 1].min((avail - separators) * 2 / 3);
            w = w.min(avail - separators - reserve);
        }
        let right = (x + w).min(max_right);
        if right > x {
            visible.push((
                idx,
                RECT {
                    left: x,
                    top: seg_top,
                    right,
                    bottom: seg_bottom,
                },
                labels[idx].clone(),
            ));
        }
        x = right + sep_w;
        if x >= max_right {
            break;
        }
    }

    CrumbLayout {
        visible,
        overflow,
        dropdown,
    }
}

fn hit_test_crumbs(layout: &CrumbLayout, pt: POINT) -> CrumbHit {
    if rect_contains(layout.dropdown, pt.x, pt.y) {
        return CrumbHit::Dropdown;
    }
    if let Some(ov) = layout.overflow
        && rect_contains(ov, pt.x, pt.y)
    {
        return CrumbHit::Overflow;
    }
    for (idx, r, _) in &layout.visible {
        if rect_contains(*r, pt.x, pt.y) {
            return CrumbHit::Segment(*idx);
        }
    }
    CrumbHit::Blank
}

unsafe extern "system" fn breadcrumbs_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    let Some(app) = DESKTOP.with(|d| d.borrow().clone()) else {
        // SAFETY: Standard fallback before Desktop is installed.
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    };
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            with_double_buffer(hwnd, |dc, rect| paint_breadcrumbs(&app, dc, rect));
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let mut client = RECT::default();
            // SAFETY: Queries client rect of our live breadcrumbs control.
            if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                let segs = app.breadcrumbs_state.segments.borrow();
                let labels: Vec<String> = segs.iter().map(|s| s.label.clone()).collect();
                let widths = app.measure_crumb_widths(&segs);
                let layout =
                    compute_crumb_layout(client, app.theme.borrow().dpi as i32, &labels, &widths);
                let hit = Some(hit_test_crumbs(&layout, point_from_lparam(l)));
                if !app.breadcrumbs_state.tracking.replace(true) {
                    track_leave(hwnd);
                }
                if app.breadcrumbs_state.hover.replace(hit) != hit {
                    invalidate(hwnd);
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            app.breadcrumbs_state.tracking.set(false);
            if app.breadcrumbs_state.hover.replace(None).is_some() {
                invalidate(hwnd);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let mut client = RECT::default();
            // SAFETY: Queries client rect of our live breadcrumbs control.
            if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
                let (hit, cmd) = {
                    let segs = app.breadcrumbs_state.segments.borrow();
                    let labels: Vec<String> = segs.iter().map(|s| s.label.clone()).collect();
                    let widths = app.measure_crumb_widths(&segs);
                    let layout = compute_crumb_layout(
                        client,
                        app.theme.borrow().dpi as i32,
                        &labels,
                        &widths,
                    );
                    let hit = hit_test_crumbs(&layout, point_from_lparam(l));
                    let cmd = match hit {
                        CrumbHit::Segment(idx) => segs.get(idx).map(|s| s.command_id),
                        _ => None,
                    };
                    (hit, cmd)
                };
                if let Some(command_id) = cmd {
                    app.command(command_id, 0);
                } else if matches!(
                    hit,
                    CrumbHit::Overflow | CrumbHit::Dropdown | CrumbHit::Blank
                ) {
                    app.command(TAB_POPUP, 0);
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Standard fallback for unhandled messages.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

fn paint_breadcrumbs(app: &Desktop, dc: HDC, rect: RECT) {
    let theme = app.theme.borrow();
    let p = theme.palette;
    let dpi = theme.dpi as i32;
    let px = |n: i32| n * dpi / 96;
    let hover = app.breadcrumbs_state.hover.get();
    let segs = app.breadcrumbs_state.segments.borrow();
    let labels: Vec<String> = segs.iter().map(|s| s.label.clone()).collect();
    let widths = app.measure_crumb_widths(&segs);
    let layout = compute_crumb_layout(rect, dpi, &labels, &widths);

    // Outer chrome background + crisp Win11 rounded address box.
    fill_solid(dc, rect, p.chrome_bg);
    let border = if hover.is_some() {
        p.control_border_hover
    } else {
        p.control_border
    };
    draw_rounded_box(dc, rect, px(4), p.input_bg, Some(border));

    // Leading disk/folder icon.
    let lead_rect = RECT {
        left: rect.left + px(6),
        top: rect.top,
        right: rect.left + px(24),
        bottom: rect.bottom,
    };
    draw_text(
        dc,
        theme.icon,
        theme.glyphs.disk(),
        lead_rect,
        p.accent,
        (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
    );

    if layout.visible.is_empty() {
        let placeholder = app.breadcrumbs_state.placeholder.borrow();
        let text_rect = RECT {
            left: rect.left + px(28),
            top: rect.top,
            right: (layout.dropdown.left - px(4)).max(rect.left + px(28)),
            bottom: rect.bottom,
        };
        draw_text(
            dc,
            theme.regular,
            &placeholder,
            text_rect,
            p.text_muted,
            (DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX).0,
        );
    } else {
        let last_idx = labels.len().saturating_sub(1);
        let sep_w = px(14);
        for (pos, (idx, seg_rect, label)) in layout.visible.iter().enumerate() {
            if (pos == 1 || layout.visible.len() == 1)
                && let Some(ov) = layout.overflow
            {
                if hover == Some(CrumbHit::Overflow) {
                    draw_rounded_box(dc, ov, px(3), p.hover_button, None);
                }
                draw_text(
                    dc,
                    theme.regular,
                    "…",
                    ov,
                    p.text_muted,
                    (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
                );
                let sep_rect = RECT {
                    left: ov.right,
                    top: rect.top,
                    right: ov.right + sep_w,
                    bottom: rect.bottom,
                };
                draw_text(
                    dc,
                    theme.icon_small,
                    theme.glyphs.chevron_right(),
                    sep_rect,
                    p.text_muted,
                    (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
                );
            }
            if hover == Some(CrumbHit::Segment(*idx)) {
                draw_rounded_box(dc, *seg_rect, px(3), p.hover_button, None);
            }
            let is_last = *idx == last_idx;
            let inner = RECT {
                left: seg_rect.left + px(6),
                top: seg_rect.top,
                right: seg_rect.right - px(6),
                bottom: seg_rect.bottom,
            };
            draw_text(
                dc,
                if is_last {
                    theme.semibold
                } else {
                    theme.regular
                },
                label,
                inner,
                if is_last { p.text } else { p.text_muted },
                (DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX).0,
            );
            if pos + 1 < layout.visible.len() {
                let sep_rect = RECT {
                    left: seg_rect.right,
                    top: rect.top,
                    right: seg_rect.right + sep_w,
                    bottom: rect.bottom,
                };
                draw_text(
                    dc,
                    theme.icon_small,
                    theme.glyphs.chevron_right(),
                    sep_rect,
                    p.text_muted,
                    (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
                );
            }
        }
    }

    // Right dropdown chevron to switch volume or ancestors.
    if hover == Some(CrumbHit::Dropdown) {
        draw_rounded_box(dc, layout.dropdown, px(3), p.hover_button, None);
    }
    draw_text(
        dc,
        theme.icon_small,
        theme.glyphs.chevron_down(),
        layout.dropdown,
        p.text_muted,
        (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
    );
}

// ---------------------------------------------------------------------------
// Splitter: Draggable vertical pane divider
// ---------------------------------------------------------------------------

unsafe extern "system" fn splitter_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(app) = DESKTOP.with(|d| d.borrow().clone()) else {
        // SAFETY: Standard fallback before Desktop is installed.
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    };
    let kind = if hwnd == app.splitter_tree {
        SplitterKind::Tree
    } else {
        SplitterKind::Preview
    };
    let state = match kind {
        SplitterKind::Tree => &app.splitter_tree_state,
        SplitterKind::Preview => &app.splitter_preview_state,
    };
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            with_double_buffer(hwnd, |dc, rect| {
                let theme = app.theme.borrow();
                let p = theme.palette;
                fill_solid(dc, rect, p.content_bg);
                let cx = (rect.left + rect.right) / 2;
                if state.dragging.get() || state.hover.get() {
                    fill_solid(
                        dc,
                        RECT {
                            left: cx - 1,
                            top: rect.top,
                            right: cx + 1,
                            bottom: rect.bottom,
                        },
                        p.accent,
                    );
                } else {
                    draw_line(dc, cx, rect.top, cx, rect.bottom, p.border);
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            if !state.tracking.replace(true) {
                track_leave(hwnd);
            }
            if !state.hover.replace(true) {
                invalidate(hwnd);
            }
            if state.dragging.get() {
                let mut cursor = POINT::default();
                // SAFETY: Reads current pointer position during an active drag capture.
                if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                    let dpi = app.theme.borrow().dpi as i32;
                    let delta_logical = (cursor.x - state.drag_start_x.get()) * 96 / dpi.max(96);
                    let next = match kind {
                        SplitterKind::Tree => (state.start_width.get() + delta_logical)
                            .clamp(MIN_TREE_WIDTH, MAX_TREE_WIDTH),
                        SplitterKind::Preview => (state.start_width.get() - delta_logical)
                            .clamp(MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH),
                    };
                    let changed = {
                        let mut prefs = app.layout_prefs.borrow_mut();
                        let slot = match kind {
                            SplitterKind::Tree => &mut prefs.tree_width,
                            SplitterKind::Preview => &mut prefs.preview_width,
                        };
                        if *slot != next {
                            *slot = next;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        app.layout();
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            state.tracking.set(false);
            if state.hover.replace(false) {
                invalidate(hwnd);
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let mut cursor = POINT::default();
            // SAFETY: Reads pointer position to anchor drag delta and captures mouse.
            if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                state.dragging.set(true);
                state.drag_start_x.set(cursor.x);
                let width = {
                    let prefs = app.layout_prefs.borrow();
                    match kind {
                        SplitterKind::Tree => prefs.tree_width,
                        SplitterKind::Preview => prefs.preview_width,
                    }
                };
                state.start_width.set(width);
                // SAFETY: Captures pointer for smooth splitter dragging.
                let _ = unsafe { SetCapture(hwnd) };
                invalidate(hwnd);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if state.dragging.replace(false) {
                // SAFETY: Matches `SetCapture` acquired on `WM_LBUTTONDOWN`.
                let _ = unsafe { ReleaseCapture() };
                let _ = app.layout_prefs.borrow().save();
                invalidate(hwnd);
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            if state.dragging.replace(false) {
                invalidate(hwnd);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Standard fallback for unhandled messages.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

// ---------------------------------------------------------------------------
// FlatButton: Modern Windows 11 owner-draw subclass preserving native BUTTON semantics
// ---------------------------------------------------------------------------

unsafe extern "system" fn flat_button_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    ref_data: usize,
) -> LRESULT {
    // SAFETY: `ref_data` is the live `Box<ButtonData>` installed by `install_flat_button`.
    let data = unsafe { &mut *(ref_data as *mut ButtonData) };
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            if !data.tracking {
                data.tracking = true;
                track_leave(hwnd);
            }
            if !data.hover {
                data.hover = true;
                invalidate(hwnd);
            }
        }
        WM_MOUSELEAVE => {
            data.tracking = false;
            data.hover = false;
            data.pressed = false;
            invalidate(hwnd);
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            data.pressed = true;
            invalidate(hwnd);
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            if data.pressed {
                data.pressed = false;
                invalidate(hwnd);
            }
        }
        BM_SETCHECK | WM_ENABLE | WM_SETFOCUS | WM_KILLFOCUS | WM_SETTEXT => {
            // SAFETY: Let the standard button update its check/focus/text state first.
            let res = unsafe { DefSubclassProc(hwnd, message, w, l) };
            invalidate(hwnd);
            return res;
        }
        WM_PAINT => {
            if let Some(app) = DESKTOP.with(|d| d.borrow().clone()) {
                if app.theme.borrow().appearance == Appearance::HighContrast
                    && data.kind != ButtonKind::IconOnly
                {
                    // SAFETY: Let the original BUTTON paint the system's focus and selection colors.
                    return unsafe { DefSubclassProc(hwnd, message, w, l) };
                }
                with_double_buffer(hwnd, |dc, rect| {
                    paint_flat_button(&app, hwnd, data, dc, rect)
                });
                return LRESULT(0);
            }
        }
        WM_NCDESTROY => {
            // SAFETY: Final message for this control; forward first, then reclaim `ButtonData`.
            let res = unsafe { DefSubclassProc(hwnd, message, w, l) };
            // SAFETY: `ref_data` is no longer accessed after `WM_NCDESTROY`.
            unsafe { drop(Box::from_raw(ref_data as *mut ButtonData)) };
            return res;
        }
        _ => {}
    }
    // SAFETY: Forward all input, keyboard, BM_CLICK, and accessibility messages to native BUTTON.
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

fn paint_flat_button(app: &Desktop, hwnd: HWND, data: &ButtonData, dc: HDC, rect: RECT) {
    let theme = app.theme.borrow();
    let p = theme.palette;
    let dpi = theme.dpi as i32;
    let px = |n: i32| n * dpi / 96;
    // SAFETY: Standard queries against our own live child button.
    let (enabled, focused) = unsafe { (IsWindowEnabled(hwnd).as_bool(), GetFocus() == hwnd) };
    let is_checked = checked(hwnd);
    let label = text(hwnd);

    fill_solid(
        dc,
        rect,
        if data.kind == ButtonKind::Outline {
            p.preview_bg
        } else {
            p.chrome_bg
        },
    );
    let inner = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    let radius = px(4);

    let (fill, border, fg) = match data.kind {
        ButtonKind::Primary => {
            if !enabled {
                (p.hover_button, Some(p.border), p.text_disabled)
            } else if data.pressed {
                (p.accent_press, None, p.text_on_accent)
            } else if data.hover {
                (p.accent_hover, None, p.text_on_accent)
            } else {
                (p.accent, None, p.text_on_accent)
            }
        }
        ButtonKind::Toggle => {
            if !enabled {
                (p.chrome_bg, None, p.text_disabled)
            } else if is_checked {
                let bg = if data.pressed {
                    p.press_button
                } else {
                    p.accent_soft
                };
                (bg, Some(p.accent_soft_border), p.accent)
            } else if data.pressed {
                (p.press_button, Some(p.control_border), p.text)
            } else if data.hover {
                (p.hover_button, Some(p.border), p.text)
            } else {
                (p.chrome_bg, Some(p.border), p.text)
            }
        }
        ButtonKind::Pivot => {
            if !enabled {
                (p.chrome_bg, None, p.text_disabled)
            } else if data.pressed {
                (p.press_button, None, p.text)
            } else if data.hover {
                (p.hover_button, None, p.text)
            } else if is_checked {
                (p.chrome_bg, None, p.text)
            } else {
                (p.chrome_bg, None, p.text_muted)
            }
        }
        ButtonKind::Outline | ButtonKind::Dropdown => {
            if !enabled {
                (p.preview_bg, Some(p.border), p.text_disabled)
            } else if data.pressed {
                (p.press_button, Some(p.control_border), p.text)
            } else if data.hover {
                (p.hover_button, Some(p.control_border_hover), p.text)
            } else {
                (p.input_bg, Some(p.control_border), p.text)
            }
        }
        ButtonKind::IconOnly | ButtonKind::Toolbar => {
            if !enabled {
                (p.chrome_bg, None, p.text_disabled)
            } else if data.pressed {
                (p.press_button, Some(p.control_border), p.text)
            } else if data.hover {
                (p.hover_button, Some(p.border), p.text)
            } else {
                (p.chrome_bg, None, p.text)
            }
        }
    };

    if fill != p.chrome_bg || border.is_some() {
        draw_rounded_box(dc, inner, radius, fill, border);
    }

    if data.kind == ButtonKind::Pivot && is_checked && enabled {
        let bar_pad = px(8);
        let bar = RECT {
            left: (inner.left + bar_pad).min(inner.right),
            top: inner.bottom - px(2),
            right: (inner.right - bar_pad).max(inner.left),
            bottom: inner.bottom,
        };
        fill_solid(dc, bar, p.accent);
    }

    if focused && enabled {
        let focus_rect = RECT {
            left: inner.left + 1,
            top: inner.top + 1,
            right: inner.right - 1,
            bottom: inner.bottom - 1,
        };
        let focus_color = if data.kind == ButtonKind::Primary {
            p.text_on_accent
        } else {
            p.accent
        };
        draw_line(
            dc,
            focus_rect.left + px(3),
            focus_rect.bottom - 1,
            focus_rect.right - px(3),
            focus_rect.bottom - 1,
            focus_color,
        );
    }

    let font = match data.kind {
        ButtonKind::Primary => theme.semibold,
        ButtonKind::Pivot if is_checked => theme.semibold,
        _ => theme.regular,
    };

    match (data.kind, data.icon) {
        (ButtonKind::Dropdown, _) => {
            draw_text(
                dc,
                font,
                &label,
                RECT {
                    left: inner.left + px(10),
                    right: inner.right - px(28),
                    ..inner
                },
                fg,
                (DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX).0,
            );
            draw_text(
                dc,
                theme.icon,
                theme.glyphs.chevron_down(),
                RECT {
                    left: inner.right - px(26),
                    right: inner.right - px(6),
                    ..inner
                },
                p.text_muted,
                (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
            );
        }
        (ButtonKind::IconOnly, Some(glyph_fn)) => {
            draw_text(
                dc,
                theme.icon,
                glyph_fn(theme.glyphs),
                inner,
                fg,
                (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
            );
        }
        (_, Some(glyph_fn)) => {
            let glyph = glyph_fn(theme.glyphs);
            let icon_w = px(16);
            let gap = px(5);
            let text_w = measure_text(dc, font, &label);
            let total = icon_w + gap + text_w;
            let start =
                (inner.left + ((inner.right - inner.left) - total) / 2).max(inner.left + px(6));
            draw_text(
                dc,
                theme.icon,
                glyph,
                RECT {
                    left: start,
                    top: inner.top,
                    right: start + icon_w,
                    bottom: inner.bottom,
                },
                fg,
                (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX).0,
            );
            draw_text(
                dc,
                font,
                &label,
                RECT {
                    left: start + icon_w + gap,
                    top: inner.top,
                    right: inner.right - px(4),
                    bottom: inner.bottom,
                },
                fg,
                (DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX).0,
            );
        }
        _ => {
            draw_text(
                dc,
                font,
                &label,
                inner,
                fg,
                (DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_END_ELLIPSIS | DT_NOPREFIX).0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_path_fits_the_menu_and_keeps_the_directory_tail() {
        let fits = |s: &str| s.chars().count() <= 26;
        let short = r"D:\docker\镜像\disk";
        assert_eq!(compact_scope_path(short, fits), short);
        let deep = format!(r"D:\{}DockerDesktopWSL\disk", "项目资料\\".repeat(80));
        assert_eq!(
            compact_scope_path(&deep, fits),
            r"D:\…\DockerDesktopWSL\disk"
        );
        let long_name = format!(r"D:\项目\归档{}2026", "备份".repeat(100));
        let label = compact_scope_path(&long_name, fits);
        assert!(fits(&label));
        assert!(label.starts_with(r"D:\…\归档"));
        assert!(label.ends_with("2026"));
    }

    #[test]
    fn tab_layout_pins_overview_and_scrolls_on_overflow() {
        let mut widths = vec![80];
        widths.extend(std::iter::repeat_n(140, 20));
        let layout = compute_tab_layout(700, 36, 96, &widths, 0);
        assert_eq!(layout.overview.left, 8);
        assert_eq!(layout.overview.right, 88);
        assert!(layout.scroll_left.is_some());
        assert!(layout.scroll_right.is_some());
        assert!(!layout.scroll_left.unwrap().1);
        assert!(layout.scroll_right.unwrap().1);
        assert!(layout.max_scroll > 0);
        assert!(layout.overview.right < layout.scroll_area.left);
        assert!(layout.add.left >= layout.scroll_right.unwrap().0.right);

        // Scrolling to the end disables the right arrow and enables the left arrow.
        let scrolled = compute_tab_layout(700, 36, 96, &widths, 99_999);
        assert_eq!(scrolled.clamped_scroll, scrolled.max_scroll);
        assert!(scrolled.scroll_left.unwrap().1);
        assert!(!scrolled.scroll_right.unwrap().1);
        assert_eq!(scrolled.overview, layout.overview);
    }

    #[test]
    fn long_volume_label_does_not_hide_the_current_folder() {
        let labels = ["long volume name", "parent", "current"].map(String::from);
        for dpi in [96, 120, 144, 192] {
            let rect = RECT {
                right: 204 * dpi / 96,
                bottom: 30 * dpi / 96,
                ..Default::default()
            };
            let widths = [240, 80, 64].map(|n| n * dpi / 96);
            let layout = compute_crumb_layout(rect, dpi, &labels, &widths);
            let last = layout.visible.last().unwrap();
            assert_eq!(last.0, 2);
            assert!(last.1.left < last.1.right && last.1.right <= layout.dropdown.left);
            assert!(layout.overflow.is_some());
        }
    }

    #[test]
    fn breadcrumb_layout_elides_middle_segments_when_narrow() {
        let labels = ["资料盘", "Projects", "2026", "StashFinder", "Final"]
            .map(String::from)
            .to_vec();
        let widths = vec![70, 80, 56, 100, 64];
        let rect = RECT {
            left: 0,
            top: 0,
            right: 260,
            bottom: 30,
        };
        let layout = compute_crumb_layout(rect, 96, &labels, &widths);
        assert!(layout.overflow.is_some());
        assert_eq!(layout.visible.first().unwrap().0, 0);
        assert_eq!(layout.visible.last().unwrap().0, 4);
    }
}
