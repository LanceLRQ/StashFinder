use super::{chrome::*, controls::*, theme::*, *};
use std::cell::{Cell, RefCell};
use windows::Win32::{
    Foundation::COLORREF,
    Graphics::Gdi::{
        BITMAP, BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DT_CALCRECT,
        DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
        DeleteDC, DeleteObject, DrawTextW, EndPaint, GetObjectW, HALFTONE, HDC, HFONT, PAINTSTRUCT,
        SRCCOPY, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT,
    },
};

pub(super) const INSPECTOR_CLASS: PCWSTR = w!("StashFinderInspector");
pub(super) const INSPECTOR_ACT_BASE: usize = 2400;
/// Query message returning how many times the inspector has painted (used by idle-flicker tests).
pub(super) const WM_INSPECTOR_PAINT_COUNT: u32 = WM_APP + 43;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BadgeTone {
    Success,
    Muted,
    Accent,
    Warning,
    Danger,
}

#[derive(Clone, PartialEq)]
pub(super) struct CapacityInfo {
    pub ratio: f32,
    pub primary: String,
    pub detail: String,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct InspectorAction {
    pub command_id: usize,
    pub label: &'static str,
    pub enabled: bool,
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct InspectorModel {
    pub title: String,
    pub subtitle: Option<String>,
    pub badge: Option<(String, BadgeTone)>,
    pub capacity: Option<CapacityInfo>,
    pub thumbnail_caption: Option<String>,
    pub fields: Vec<(String, String)>,
    pub warnings: Vec<String>,
    pub copy_path: Option<String>,
    pub actions: Vec<InspectorAction>,
}

impl InspectorModel {
    pub fn plain_summary(&self) -> String {
        let mut lines = vec![self.title.clone()];
        if let Some(sub) = &self.subtitle {
            lines.push(sub.clone());
        }
        if let Some((badge, _)) = &self.badge {
            lines.push(format!("状态：{badge}"));
        }
        if let Some(cap) = &self.capacity {
            lines.push(format!("容量：{}（{}）", cap.primary, cap.detail));
        }
        for (k, v) in &self.fields {
            lines.push(format!("{k}：{v}"));
        }
        for w in &self.warnings {
            lines.push(format!("提示：{w}"));
        }
        lines.join("\r\n")
    }
}

#[derive(Default)]
pub(super) struct InspectorState {
    pub model: RefCell<InspectorModel>,
    pub scroll_y: Cell<i32>,
    bar: Cell<ScrollBar>,
    thumb_grab: Cell<Option<i32>>,
    pub paint_count: Cell<u32>,
}

#[derive(Clone, Copy, Default)]
struct ScrollBar {
    page: i32,
    max_scroll: i32,
    inset: i32,
    thumb_height: i32,
    travel: i32,
}

impl ScrollBar {
    fn new(page: i32, content: i32, dpi: u32) -> Self {
        let inset = scale_px(4, dpi);
        let track = (page - 2 * inset).max(0);
        let proportional = (i64::from(track) * i64::from(page) / i64::from(content.max(1))) as i32;
        let thumb_height = proportional.clamp(scale_px(28, dpi).min(track), track);
        Self {
            page,
            max_scroll: (content - page).max(0),
            inset,
            thumb_height,
            travel: track - thumb_height,
        }
    }

    fn thumb_top(self, scroll: i32) -> i32 {
        self.inset
            + (f64::from(scroll) * f64::from(self.travel) / f64::from(self.max_scroll.max(1)))
                .round() as i32
    }

    fn drag_offset(self, y: i32, grab: i32) -> i32 {
        if self.travel == 0 {
            return 0;
        }
        let position = (y - grab - self.inset).clamp(0, self.travel);
        (f64::from(position) * f64::from(self.max_scroll) / f64::from(self.travel)).round() as i32
    }
}

impl InspectorState {
    fn scroll_to(&self, hwnd: HWND, offset: i32) {
        let next = offset.clamp(0, self.bar.get().max_scroll);
        if self.scroll_y.replace(next) != next {
            invalidate(hwnd);
        }
    }
}

pub(super) fn register_inspector_class(hinstance: HINSTANCE) -> Result<()> {
    // SAFETY: Registers the inspector child window class once per process.
    unsafe {
        let atom = RegisterClassW(&WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            hInstance: hinstance,
            lpszClassName: INSPECTOR_CLASS,
            lpfnWndProc: Some(inspector_proc),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        if atom == 0 {
            let err = windows::core::Error::from_thread();
            if err.code().0 != -2147023486_i32 {
                return Err(err.into());
            }
        }
    }
    Ok(())
}

impl Desktop {
    pub(super) fn set_inspector(&self, model: InspectorModel) {
        if *self.inspector_state.model.borrow() == model {
            return;
        }
        let actions = model.actions.clone();
        *self.inspector_state.model.borrow_mut() = model;
        self.inspector_state.scroll_y.set(0);
        for (i, &btn) in self.inspector_buttons.iter().enumerate() {
            if let Some(act) = actions.get(i) {
                set_text(btn, act.label);
                enable(btn, act.enabled);
                show(btn, true);
            } else {
                show(btn, false);
            }
        }
        self.layout_inspector_actions();
        invalidate(self.preview);
    }

    pub(super) fn trigger_inspector_action(&self, index: usize) {
        let cmd = self
            .inspector_state
            .model
            .borrow()
            .actions
            .get(index)
            .filter(|a| a.enabled)
            .map(|a| a.command_id);
        if let Some(cmd) = cmd {
            self.command(cmd, 0);
        }
    }

    pub(super) fn layout_inspector_actions(&self) {
        let area = self.preview_area.get();
        if area.right <= area.left || area.bottom <= area.top {
            for btn in self.inspector_buttons {
                show(btn, false);
            }
            return;
        }
        let dpi = self.theme.borrow().dpi as i32;
        let px = |n: i32| n * dpi / 96;
        let count = self.inspector_state.model.borrow().actions.len().min(3);
        let footer_h = if count > 0 { px(46) } else { 0 };
        place(
            self.preview,
            area.left,
            area.top,
            area.right - area.left,
            (area.bottom - area.top - footer_h).max(0),
        );
        if count > 0 {
            let pad = px(12);
            let gap = px(6);
            let btn_h = px(28);
            let y = area.bottom - footer_h + (footer_h - btn_h) / 2;
            let total_w = (area.right - area.left - 2 * pad).max(0);
            let btn_w = ((total_w - gap * (count as i32 - 1)) / count as i32).max(px(48));
            for (i, &btn) in self.inspector_buttons.iter().enumerate() {
                if i < count {
                    show(btn, true);
                    place(
                        btn,
                        area.left + pad + i as i32 * (btn_w + gap),
                        y,
                        btn_w,
                        btn_h,
                    );
                } else {
                    show(btn, false);
                }
            }
        } else {
            for btn in self.inspector_buttons {
                show(btn, false);
            }
        }
    }
}

unsafe extern "system" fn inspector_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    let Some(app) = DESKTOP.with(|d| d.borrow().clone()) else {
        // SAFETY: Standard fallback before Desktop is installed.
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    };
    let state = &app.inspector_state;
    let bar = state.bar.get();
    let y = i32::from((l.0 >> 16) as i16);
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_INSPECTOR_PAINT_COUNT => {
            return LRESULT(app.inspector_state.paint_count.get() as isize);
        }
        WM_PAINT => {
            app.inspector_state
                .paint_count
                .set(app.inspector_state.paint_count.get().wrapping_add(1));
            paint_inspector_window(&app, hwnd);
            return LRESULT(0);
        }
        WM_GETDLGCODE => return LRESULT(DLGC_WANTARROWS as isize),
        WM_LBUTTONDOWN => {
            let mut client = RECT::default();
            // SAFETY: Focus and mouse capture are confined to this live child window.
            unsafe {
                let _ = SetFocus(Some(hwnd));
                if bar.max_scroll > 0
                    && GetClientRect(hwnd, &mut client).is_ok()
                    && i32::from(l.0 as i16) >= client.right - scale_px(12, app.theme.borrow().dpi)
                {
                    let current = state.scroll_y.get();
                    let top = bar.thumb_top(current);
                    if (top..top + bar.thumb_height).contains(&y) {
                        state.thumb_grab.set(Some(y - top));
                        SetCapture(hwnd);
                    } else {
                        state.scroll_to(
                            hwnd,
                            if y < top {
                                current - bar.page
                            } else {
                                current + bar.page
                            },
                        );
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            if let Some(grab) = state.thumb_grab.get() {
                state.scroll_to(hwnd, bar.drag_offset(y, grab));
                return LRESULT(0);
            }
        }
        WM_LBUTTONUP if state.thumb_grab.take().is_some() => {
            // SAFETY: Capture belongs to this drag until released or WM_CAPTURECHANGED arrives.
            let _ = unsafe { ReleaseCapture() };
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            state.thumb_grab.set(None);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = i32::from((w.0 >> 16) as i16);
            let step = scale_px(40, app.theme.borrow().dpi);
            state.scroll_to(
                hwnd,
                state.scroll_y.get() - delta * step / WHEEL_DELTA as i32,
            );
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let current = state.scroll_y.get();
            let line = scale_px(24, app.theme.borrow().dpi);
            let next = match VIRTUAL_KEY(w.0 as u16) {
                VK_UP => current - line,
                VK_DOWN => current + line,
                VK_PRIOR => current - bar.page,
                VK_NEXT => current + bar.page,
                VK_HOME => 0,
                VK_END => bar.max_scroll,
                // SAFETY: Preserve the standard handling of unrelated keyboard input.
                _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
            };
            state.scroll_to(hwnd, next);
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let mut pt = POINT {
                x: i32::from(l.0 as i16),
                y: i32::from((l.0 >> 16) as i16),
            };
            // SAFETY: Converts client point to screen coordinates for popup menu.
            let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt) };
            let (has_path, summary, path) = {
                let m = app.inspector_state.model.borrow();
                (
                    m.copy_path.is_some(),
                    m.plain_summary(),
                    m.copy_path.clone(),
                )
            };
            // SAFETY: Builds and displays a short context menu owned by the main workspace.
            unsafe {
                if let Ok(menu) = CreatePopupMenu() {
                    if has_path {
                        let _ = AppendMenuW(menu, MF_STRING, 1, w!("复制路径"));
                    }
                    let _ = AppendMenuW(menu, MF_STRING, 2, w!("复制全部详情"));
                    let _ = SetForegroundWindow(app.hwnd);
                    let picked = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        pt.x,
                        pt.y,
                        None,
                        app.hwnd,
                        None,
                    )
                    .0;
                    let _ = DestroyMenu(menu);
                    match picked {
                        1 => {
                            if let Some(p) = path {
                                let utf16: Vec<u16> = p.encode_utf16().collect();
                                if stashfinder_windows::shell::copy_text(
                                    &utf16,
                                    app.hwnd.0 as usize,
                                )
                                .is_ok()
                                {
                                    app.status("已复制路径");
                                }
                            }
                        }
                        2 => {
                            let utf16: Vec<u16> = summary.encode_utf16().collect();
                            if stashfinder_windows::shell::copy_text(&utf16, app.hwnd.0 as usize)
                                .is_ok()
                            {
                                app.status("已复制详情");
                            }
                        }
                        _ => {}
                    }
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Forward unhandled messages to Windows default procedure.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

fn paint_inspector_window(app: &Desktop, hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let mut rect = RECT::default();
    // SAFETY: Standard Win32 double-buffered paint sequence on our inspector window.
    unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        let _ = GetClientRect(hwnd, &mut rect);
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        let mem = CreateCompatibleDC(Some(dc));
        let bmp = CreateCompatibleBitmap(dc, width, height);
        if !mem.is_invalid() && !bmp.is_invalid() {
            let old = SelectObject(mem, bmp.into());
            paint_inspector_content(app, mem, rect);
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
            paint_inspector_content(app, dc, rect);
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

fn measure_wrapped(dc: HDC, font: HFONT, text: &str, width: i32) -> i32 {
    if text.is_empty() || width <= 4 {
        return 0;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut r = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: 0,
    };
    // SAFETY: Measures wrapped text height without painting via `DT_CALCRECT`.
    unsafe {
        let old = SelectObject(dc, font.into());
        let _ = DrawTextW(
            dc,
            &mut wide,
            &mut r,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT,
        );
        SelectObject(dc, old);
    }
    r.bottom.max(0)
}

fn draw_wrapped(dc: HDC, font: HFONT, text: &str, mut rect: RECT, color: COLORREF) {
    if text.is_empty() || rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: Draws wrapped UTF-16 text into `dc` using a live `font`.
    unsafe {
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        let _ = DrawTextW(
            dc,
            &mut wide,
            &mut rect,
            DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(dc, old);
    }
}

fn paint_inspector_content(app: &Desktop, dc: HDC, rect: RECT) {
    let theme = app.theme.borrow();
    let p = theme.palette;
    let dpi = theme.dpi as i32;
    let px = |n: i32| n * dpi / 96;
    let model = app.inspector_state.model.borrow();
    let scroll_y = app.inspector_state.scroll_y.get();

    fill_solid(dc, rect, p.preview_bg);
    let pad_x = px(16);
    let inner_w = (rect.right - rect.left - 2 * pad_x).max(px(60));
    let mut y = px(14) - scroll_y;

    // 1. Optional thumbnail card at the top.
    let bmp = app.current_preview_bitmap();
    if !bmp.is_invalid() {
        let card_h = px(164);
        let card = RECT {
            left: pad_x,
            top: y,
            right: pad_x + inner_w,
            bottom: y + card_h,
        };
        draw_rounded_box(dc, card, px(6), p.content_bg, Some(p.border));
        // SAFETY: Queries dimensions of the owned HBITMAP and blits it smoothly centered.
        unsafe {
            let mut bm = BITMAP::default();
            if GetObjectW(
                bmp.into(),
                size_of::<BITMAP>() as i32,
                Some((&raw mut bm).cast()),
            ) > 0
                && bm.bmWidth > 0
                && bm.bmHeight > 0
            {
                let max_w = (inner_w - px(16)).max(1);
                let max_h = (card_h - px(16)).max(1);
                let scale = (max_w as f32 / bm.bmWidth as f32)
                    .min(max_h as f32 / bm.bmHeight as f32)
                    .min(1.0);
                let dst_w = ((bm.bmWidth as f32 * scale).round() as i32).max(1);
                let dst_h = ((bm.bmHeight as f32 * scale).round() as i32).max(1);
                let dst_x = card.left + (inner_w - dst_w) / 2;
                let dst_y = card.top + (card_h - dst_h) / 2;
                let src_dc = CreateCompatibleDC(Some(dc));
                if !src_dc.is_invalid() {
                    let old = SelectObject(src_dc, bmp.into());
                    SetStretchBltMode(dc, HALFTONE);
                    let _ = StretchBlt(
                        dc,
                        dst_x,
                        dst_y,
                        dst_w,
                        dst_h,
                        Some(src_dc),
                        0,
                        0,
                        bm.bmWidth,
                        bm.bmHeight,
                        SRCCOPY,
                    );
                    SelectObject(src_dc, old);
                    let _ = DeleteDC(src_dc);
                }
            }
        }
        y += card_h + px(8);
    }
    if let Some(caption) = &model.thumbnail_caption {
        let h = measure_wrapped(dc, theme.small, caption, inner_w).max(px(16));
        draw_wrapped(
            dc,
            theme.small,
            caption,
            RECT {
                left: pad_x,
                top: y,
                right: pad_x + inner_w,
                bottom: y + h,
            },
            p.text_muted,
        );
        y += h + px(8);
    }

    // 2. Title + subtitle + semantic status badge pill.
    if !model.title.is_empty() {
        let th = measure_wrapped(dc, theme.title, &model.title, inner_w).min(px(46));
        draw_wrapped(
            dc,
            theme.title,
            &model.title,
            RECT {
                left: pad_x,
                top: y,
                right: pad_x + inner_w,
                bottom: y + th,
            },
            p.text,
        );
        y += th + px(4);
    }
    if let Some(sub) = &model.subtitle {
        let sh = measure_wrapped(dc, theme.small, sub, inner_w).min(px(34));
        draw_wrapped(
            dc,
            theme.small,
            sub,
            RECT {
                left: pad_x,
                top: y,
                right: pad_x + inner_w,
                bottom: y + sh,
            },
            p.text_muted,
        );
        y += sh + px(6);
    }
    if let Some((label, tone)) = &model.badge {
        let (bg, fg) = badge_colors(p, *tone);
        let mut wide: Vec<u16> = label.encode_utf16().collect();
        let mut sz = windows::Win32::Foundation::SIZE::default();
        // SAFETY: Measures single-line badge label width.
        unsafe {
            let old = SelectObject(dc, theme.small.into());
            let _ = windows::Win32::Graphics::Gdi::GetTextExtentPoint32W(dc, &wide, &mut sz);
            SelectObject(dc, old);
        }
        let pill_w = (sz.cx + px(22)).min(inner_w);
        let pill_h = px(22);
        let pill = RECT {
            left: pad_x,
            top: y,
            right: pad_x + pill_w,
            bottom: y + pill_h,
        };
        draw_rounded_box(dc, pill, px(10), bg, None);
        draw_dot(dc, pill.left + px(9), pill.top + pill_h / 2, px(3), fg);
        let mut text_rect = RECT {
            left: pill.left + px(16),
            top: pill.top,
            right: pill.right - px(6),
            bottom: pill.bottom,
        };
        // SAFETY: Draws badge label inside the pill.
        unsafe {
            let old = SelectObject(dc, theme.small.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, fg);
            let _ = DrawTextW(
                dc,
                &mut wide,
                &mut text_rect,
                DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(dc, old);
        }
        y += pill_h + px(12);
    }

    // 3. Optional real capacity card.
    if let Some(cap) = &model.capacity {
        let card_h = px(56);
        let card = RECT {
            left: pad_x,
            top: y,
            right: pad_x + inner_w,
            bottom: y + card_h,
        };
        draw_rounded_box(dc, card, px(6), p.content_bg, Some(p.border));
        let cp = px(10);
        draw_wrapped(
            dc,
            theme.semibold,
            &cap.primary,
            RECT {
                left: card.left + cp,
                top: card.top + px(8),
                right: card.right - cp,
                bottom: card.top + px(24),
            },
            p.text,
        );
        draw_capacity_bar(
            dc,
            RECT {
                left: card.left + cp,
                top: card.top + px(29),
                right: card.right - cp,
                bottom: card.top + px(35),
            },
            cap.ratio,
            p,
        );
        draw_wrapped(
            dc,
            theme.small,
            &cap.detail,
            RECT {
                left: card.left + cp,
                top: card.top + px(38),
                right: card.right - cp,
                bottom: card.bottom - px(4),
            },
            p.text_muted,
        );
        y += card_h + px(12);
    }

    // 4. Optional error/warning callout box.
    for warn in &model.warnings {
        let wh = measure_wrapped(dc, theme.small, warn, inner_w - px(18)).max(px(18));
        let box_h = wh + px(14);
        let wbox = RECT {
            left: pad_x,
            top: y,
            right: pad_x + inner_w,
            bottom: y + box_h,
        };
        draw_rounded_box(dc, wbox, px(5), p.danger_soft, Some(p.danger_border));
        draw_wrapped(
            dc,
            theme.small,
            warn,
            RECT {
                left: wbox.left + px(9),
                top: wbox.top + px(7),
                right: wbox.right - px(9),
                bottom: wbox.bottom - px(7),
            },
            p.danger,
        );
        y += box_h + px(10);
    }

    // 5. Divider + structured metadata key-value rows.
    if !model.fields.is_empty() {
        draw_line(dc, pad_x, y, pad_x + inner_w, y, p.border);
        y += px(10);
        for (k, v) in &model.fields {
            let offset = if inner_w >= px(232)
                && chrome::measure_text(dc, theme.regular, v) <= inner_w - px(82)
            {
                px(82)
            } else {
                0
            };
            let kh = px(18);
            draw_wrapped(
                dc,
                theme.small,
                k,
                RECT {
                    left: pad_x,
                    top: y,
                    right: pad_x + inner_w,
                    bottom: y + kh,
                },
                p.text_muted,
            );
            if offset == 0 {
                y += kh + px(1);
            }
            let vh = measure_wrapped(dc, theme.regular, v, inner_w - offset).max(px(18));
            draw_wrapped(
                dc,
                theme.regular,
                v,
                RECT {
                    left: pad_x + offset,
                    top: y,
                    right: pad_x + inner_w,
                    bottom: y + vh,
                },
                p.text,
            );
            y += vh + px(8);
        }
    }

    let total_content = (y + scroll_y + px(10)).max(0);
    let bar = ScrollBar::new((rect.bottom - rect.top).max(0), total_content, theme.dpi);
    app.inspector_state.bar.set(bar);
    app.inspector_state.scroll_to(app.preview, scroll_y);
    if bar.max_scroll > 0 && bar.thumb_height > 0 {
        let thumb_y = bar.thumb_top(app.inspector_state.scroll_y.get());
        draw_rounded_box(
            dc,
            RECT {
                left: rect.right - px(6),
                top: thumb_y,
                right: rect.right - px(2),
                bottom: thumb_y + bar.thumb_height,
            },
            px(2),
            p.control_border,
            None,
        );
    }

    // Subtle bottom divider above contextual action strip when actions exist.
    if !model.actions.is_empty() {
        draw_line(
            dc,
            rect.left,
            rect.bottom - 1,
            rect.right,
            rect.bottom - 1,
            p.border,
        );
    }
}

fn badge_colors(p: Palette, tone: BadgeTone) -> (COLORREF, COLORREF) {
    match tone {
        BadgeTone::Success => (p.success_soft, p.success),
        BadgeTone::Muted => (p.hover_button, p.text_muted),
        BadgeTone::Accent => (p.accent_soft, p.accent),
        BadgeTone::Warning => (p.warning_soft, p.warning),
        BadgeTone::Danger => (p.danger_soft, p.danger),
    }
}

// ---------------------------------------------------------------------------
// ListView NM_CUSTOMDRAW: Disk headers, capacity bars, status dots, dupe groups
// ---------------------------------------------------------------------------

impl Desktop {
    pub(super) fn list_custom_draw(&self, l: LPARAM) -> Option<isize> {
        if self.theme.borrow().appearance == Appearance::HighContrast {
            return Some(CDRF_DODEFAULT as isize);
        }
        // SAFETY: Called only on `NM_CUSTOMDRAW` sent by our live `self.list`.
        let cd = unsafe { &mut *(l.0 as *mut NMLVCUSTOMDRAW) };
        let stage = cd.nmcd.dwDrawStage;
        if stage == CDDS_PREPAINT {
            return Some(CDRF_NOTIFYITEMDRAW as isize);
        }
        let row = cd.nmcd.dwItemSpec;
        if stage == CDDS_ITEMPREPAINT {
            let pane_kind = {
                let tabs = self.tabs.borrow();
                match &tabs.active().pane {
                    Page::Overview => 0,
                    Page::Tasks => 1,
                    Page::Search(s) if s.groups > 0 => 2,
                    _ => 3,
                }
            };
            return match pane_kind {
                0 => {
                    if let Some(header) = self.disk_group_header(row) {
                        paint_disk_group_row(self, cd.nmcd.hdc, cd.nmcd.rc, &header);
                        Some(CDRF_SKIPDEFAULT as isize)
                    } else {
                        Some(CDRF_NOTIFYSUBITEMDRAW as isize)
                    }
                }
                1 => Some(CDRF_NOTIFYSUBITEMDRAW as isize),
                2 => {
                    let selected = send(self.list, LVM_GETITEMSTATE, row, LVIS_SELECTED.0 as isize)
                        & LVIS_SELECTED.0 as isize
                        != 0;
                    if !selected
                        && let Some(group) = self.search_row_group(row)
                        && group % 2 == 1
                    {
                        cd.clrTextBk = self.theme.borrow().palette.dupe_alt_bg;
                        return Some(CDRF_NEWFONT as isize);
                    }
                    Some(CDRF_DODEFAULT as isize)
                }
                _ => Some(CDRF_DODEFAULT as isize),
            };
        }
        if stage.0 == (CDDS_ITEMPREPAINT.0 | CDDS_SUBITEM.0) {
            let col = cd.iSubItem.max(0) as usize;
            let is_overview = matches!(self.tabs.borrow().active().pane, Page::Overview);
            let is_tasks = matches!(self.tabs.borrow().active().pane, Page::Tasks);
            if is_overview && matches!(col, 1..=3) {
                let Some(sub_rect) = subitem_rect(self.list, row, col as i32) else {
                    return Some(CDRF_DODEFAULT as isize);
                };
                let selected = send(self.list, LVM_GETITEMSTATE, row, LVIS_SELECTED.0 as isize)
                    & LVIS_SELECTED.0 as isize
                    != 0;
                match col {
                    1 => {
                        let (label, tone) = self.asset_connection_badge(row);
                        paint_status_cell(self, cd.nmcd.hdc, sub_rect, &label, tone, selected);
                        return Some(CDRF_SKIPDEFAULT as isize);
                    }
                    3 => {
                        let (label, ratio) = self.asset_capacity_cell(row);
                        paint_capacity_cell(self, cd.nmcd.hdc, sub_rect, &label, ratio, selected);
                        return Some(CDRF_SKIPDEFAULT as isize);
                    }
                    2 => {
                        let (label, tone) = self.asset_index_badge(row);
                        paint_status_cell(self, cd.nmcd.hdc, sub_rect, &label, tone, selected);
                        return Some(CDRF_SKIPDEFAULT as isize);
                    }
                    _ => {}
                }
            } else if is_tasks && col == 2 {
                let Some(sub_rect) = subitem_rect(self.list, row, col as i32) else {
                    return Some(CDRF_DODEFAULT as isize);
                };
                let selected = send(self.list, LVM_GETITEMSTATE, row, LVIS_SELECTED.0 as isize)
                    & LVIS_SELECTED.0 as isize
                    != 0;
                let (label, tone) = self.task_status_badge(row);
                paint_status_cell(self, cd.nmcd.hdc, sub_rect, &label, tone, selected);
                return Some(CDRF_SKIPDEFAULT as isize);
            }
        }
        Some(CDRF_DODEFAULT as isize)
    }

    fn search_row_group(&self, row: usize) -> Option<u32> {
        let tabs = self.tabs.borrow();
        let Page::Search(s) = &tabs.active().pane else {
            return None;
        };
        s.rows.get(&row).and_then(|hit| hit.duplicate_group)
    }
}

fn subitem_rect(list: HWND, row: usize, subitem: i32) -> Option<RECT> {
    let mut rect = RECT {
        top: subitem,
        left: LVIR_BOUNDS as i32,
        ..Default::default()
    };
    let ok = send(list, LVM_GETSUBITEMRECT, row, (&raw mut rect) as isize) != 0;
    (ok && rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

fn paint_disk_group_row(app: &Desktop, dc: HDC, rect: RECT, title: &str) {
    let theme = app.theme.borrow();
    let p = theme.palette;
    let dpi = theme.dpi as i32;
    let px = |n: i32| n * dpi / 96;
    fill_solid(dc, rect, p.group_header_bg);
    draw_line(
        dc,
        rect.left,
        rect.bottom - 1,
        rect.right,
        rect.bottom - 1,
        p.border,
    );
    let mut icon_rect = RECT {
        left: rect.left + px(8),
        top: rect.top,
        right: rect.left + px(26),
        bottom: rect.bottom,
    };
    let mut glyph: Vec<u16> = theme.glyphs.disk().encode_utf16().collect();
    // SAFETY: Draws group disk icon into the ListView's custom-draw DC.
    unsafe {
        let old = SelectObject(dc, theme.icon.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, p.accent);
        let _ = DrawTextW(
            dc,
            &mut glyph,
            &mut icon_rect,
            DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
        );
        SelectObject(dc, old);
    }
    let mut text_rect = RECT {
        left: icon_rect.right + px(4),
        top: rect.top,
        right: rect.right - px(8),
        bottom: rect.bottom,
    };
    let mut wide: Vec<u16> = title.encode_utf16().collect();
    // SAFETY: Draws semibold group title into the ListView's custom-draw DC.
    unsafe {
        let old = SelectObject(dc, theme.semibold.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, p.text);
        let _ = DrawTextW(
            dc,
            &mut wide,
            &mut text_rect,
            DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(dc, old);
    }
}

fn paint_status_cell(
    app: &Desktop,
    dc: HDC,
    rect: RECT,
    label: &str,
    tone: BadgeTone,
    selected: bool,
) {
    let theme = app.theme.borrow();
    let p = theme.palette;
    let dpi = theme.dpi as i32;
    let px = |n: i32| n * dpi / 96;
    fill_solid(
        dc,
        rect,
        if selected {
            p.accent_soft
        } else {
            p.content_bg
        },
    );
    // Column resizing can request a paint before the new page has populated its rows.
    if label.is_empty() {
        return;
    }
    let (_, fg) = badge_colors(p, tone);
    let cy = (rect.top + rect.bottom) / 2;
    draw_dot(dc, rect.left + px(10), cy, px(3), fg);
    let mut text_rect = RECT {
        left: rect.left + px(19),
        top: rect.top,
        right: rect.right - px(4),
        bottom: rect.bottom,
    };
    let mut wide: Vec<u16> = label.encode_utf16().collect();
    // SAFETY: Draws status text into the ListView subitem rect.
    unsafe {
        let old = SelectObject(dc, theme.regular.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(
            dc,
            if tone == BadgeTone::Muted {
                p.text_muted
            } else {
                fg
            },
        );
        let _ = DrawTextW(
            dc,
            &mut wide,
            &mut text_rect,
            DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(dc, old);
    }
}

fn paint_capacity_cell(
    app: &Desktop,
    dc: HDC,
    rect: RECT,
    label: &str,
    ratio: Option<f32>,
    selected: bool,
) {
    let theme = app.theme.borrow();
    let p = theme.palette;
    let dpi = theme.dpi as i32;
    let px = |n: i32| n * dpi / 96;
    fill_solid(
        dc,
        rect,
        if selected {
            p.accent_soft
        } else {
            p.content_bg
        },
    );
    if label.is_empty() {
        return;
    }
    let pad = px(6);
    if let Some(ratio) = ratio {
        let bar_w = px(44).min(((rect.right - rect.left) / 3).max(px(24)));
        let cy = (rect.top + rect.bottom) / 2;
        let bar_h = px(5).max(4);
        let bar_rect = RECT {
            left: rect.left + pad,
            top: cy - bar_h / 2,
            right: (rect.left + pad + bar_w).min(rect.right - pad),
            bottom: cy - bar_h / 2 + bar_h,
        };
        draw_capacity_bar(dc, bar_rect, ratio, p);
        let mut text_rect = RECT {
            left: bar_rect.right + px(6),
            top: rect.top,
            right: rect.right - pad,
            bottom: rect.bottom,
        };
        let mut wide: Vec<u16> = label.encode_utf16().collect();
        // SAFETY: Draws numeric capacity text beside the progress bar.
        unsafe {
            let old = SelectObject(dc, theme.small.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, p.text);
            let _ = DrawTextW(
                dc,
                &mut wide,
                &mut text_rect,
                DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(dc, old);
        }
    } else {
        let mut text_rect = RECT {
            left: rect.left + pad,
            top: rect.top,
            right: rect.right - pad,
            bottom: rect.bottom,
        };
        let mut wide: Vec<u16> = label.encode_utf16().collect();
        // SAFETY: Draws explicit unknown capacity text without a misleading zero bar.
        unsafe {
            let old = SelectObject(dc, theme.regular.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, p.text_muted);
            let _ = DrawTextW(
                dc,
                &mut wide,
                &mut text_rect,
                DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(dc, old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_drag_preserves_grab_point_and_reaches_both_ends() {
        let bar = ScrollBar::new(100, 400, 96);
        assert_eq!(bar.max_scroll, 300);
        assert_eq!(bar.drag_offset(bar.thumb_top(150) + 7, 7), 150);
        assert_eq!(bar.drag_offset(-20, 7), 0);
        assert_eq!(bar.drag_offset(150, 7), 300);
        assert_eq!(ScrollBar::new(200, 80, 96).max_scroll, 0);
        assert_eq!(ScrollBar::new(5, 800, 96).drag_offset(2, 1), 0);
    }

    #[test]
    fn inspector_plain_summary_includes_structured_fields_and_warnings() {
        let model = InspectorModel {
            title: "工作盘".into(),
            subtitle: Some("Samsung SSD 990 PRO".into()),
            badge: Some(("在线".into(), BadgeTone::Success)),
            capacity: Some(CapacityInfo {
                ratio: 0.5,
                primary: "500.0 GiB / 1.0 TiB".into(),
                detail: "剩余 500.0 GiB".into(),
            }),
            thumbnail_caption: None,
            fields: vec![("文件系统".into(), "NTFS".into())],
            warnings: vec!["容量读取超时".into()],
            copy_path: None,
            actions: vec![],
        };
        let text = model.plain_summary();
        assert!(text.contains("工作盘"));
        assert!(text.contains("状态：在线"));
        assert!(text.contains("文件系统：NTFS"));
        assert!(text.contains("提示：容量读取超时"));
    }
}
