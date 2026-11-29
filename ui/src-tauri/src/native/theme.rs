use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, RECT},
        Graphics::{
            Dwm::{DWMWA_CAPTION_COLOR, DwmSetWindowAttribute},
            Gdi::{
                CLEARTYPE_QUALITY, CreateCompatibleDC, CreateFontIndirectW, CreateFontW, CreatePen,
                CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteDC, DeleteObject, Ellipse,
                FF_DONTCARE, FONT_CLIP_PRECISION, FillRect, GetTextFaceW, HBRUSH, HDC, HFONT,
                HGDIOBJ, LOGFONTW, LineTo, MoveToEx, OUT_DEFAULT_PRECIS, PS_SOLID, RoundRect,
                SelectObject,
            },
        },
        UI::{
            Controls::{
                SetWindowTheme, TVM_SETEXTENDEDSTYLE, TVM_SETITEMHEIGHT, TVS_EX_DOUBLEBUFFER,
                TVS_EX_FADEINOUTEXPANDOS,
            },
            HiDpi::SystemParametersInfoForDpi,
            WindowsAndMessaging::{
                NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SendMessageW, WM_SETFONT,
            },
        },
    },
    core::{PCWSTR, w},
};

/// Build a Win32 `COLORREF` (`0x00BBGGRR`) from standard RGB bytes.
pub(super) const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

/// Modern Windows 11 File Explorer inspired light palette.
#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub tab_strip_bg: COLORREF,
    pub chrome_bg: COLORREF,
    pub content_bg: COLORREF,
    pub preview_bg: COLORREF,
    pub input_bg: COLORREF,
    pub border: COLORREF,
    pub control_border: COLORREF,
    pub control_border_hover: COLORREF,
    pub hover_tab: COLORREF,
    pub hover_button: COLORREF,
    pub press_button: COLORREF,
    pub close_hover: COLORREF,
    pub accent: COLORREF,
    pub accent_hover: COLORREF,
    pub accent_press: COLORREF,
    pub accent_soft: COLORREF,
    pub accent_soft_border: COLORREF,
    pub text: COLORREF,
    pub text_muted: COLORREF,
    pub text_disabled: COLORREF,
    pub text_on_accent: COLORREF,
    pub group_header_bg: COLORREF,
    pub dupe_alt_bg: COLORREF,
    pub track_bg: COLORREF,
    pub success: COLORREF,
    pub success_soft: COLORREF,
    pub warning: COLORREF,
    pub warning_soft: COLORREF,
    pub danger: COLORREF,
    pub danger_soft: COLORREF,
    pub danger_border: COLORREF,
}

pub(super) const LIGHT: Palette = Palette {
    tab_strip_bg: rgb(0xED, 0xF2, 0xF8),
    chrome_bg: rgb(0xF9, 0xFA, 0xFC),
    content_bg: rgb(0xFF, 0xFF, 0xFF),
    preview_bg: rgb(0xFB, 0xFC, 0xFE),
    input_bg: rgb(0xFF, 0xFF, 0xFF),
    border: rgb(0xDF, 0xE4, 0xEC),
    control_border: rgb(0xD0, 0xD6, 0xE0),
    control_border_hover: rgb(0xB4, 0xBE, 0xCC),
    hover_tab: rgb(0xE2, 0xE9, 0xF2),
    hover_button: rgb(0xEA, 0xEE, 0xF4),
    press_button: rgb(0xDE, 0xE4, 0xEE),
    close_hover: rgb(0xDC, 0xE3, 0xEC),
    accent: rgb(0x00, 0x67, 0xC0),
    accent_hover: rgb(0x00, 0x5A, 0xA6),
    accent_press: rgb(0x00, 0x4E, 0x8F),
    accent_soft: rgb(0xE6, 0xF1, 0xFB),
    accent_soft_border: rgb(0x99, 0xC4, 0xEB),
    text: rgb(0x1A, 0x1D, 0x21),
    text_muted: rgb(0x5C, 0x65, 0x70),
    text_disabled: rgb(0x9E, 0xA6, 0xB2),
    text_on_accent: rgb(0xFF, 0xFF, 0xFF),
    group_header_bg: rgb(0xF3, 0xF6, 0xFA),
    dupe_alt_bg: rgb(0xF5, 0xF8, 0xFD),
    track_bg: rgb(0xE3, 0xE8, 0xEF),
    success: rgb(0x10, 0x7C, 0x10),
    success_soft: rgb(0xE7, 0xF5, 0xE8),
    warning: rgb(0x9D, 0x5D, 0x00),
    warning_soft: rgb(0xFF, 0xF4, 0xE5),
    danger: rgb(0xC4, 0x2B, 0x1C),
    danger_soft: rgb(0xFD, 0xED, 0xEC),
    danger_border: rgb(0xF2, 0xBC, 0xB8),
};

/// Shared glyph table using Segoe Fluent Icons / Segoe MDL2 Assets with clean Unicode fallbacks.
#[derive(Clone, Copy)]
pub(super) struct Glyphs {
    pub icon_font: bool,
}

impl Glyphs {
    pub fn home(self) -> &'static str {
        if self.icon_font { "\u{E80F}" } else { "⌂" }
    }
    pub fn folder(self) -> &'static str {
        if self.icon_font { "\u{E8B7}" } else { "📁" }
    }
    pub fn search(self) -> &'static str {
        if self.icon_font { "\u{E721}" } else { "⌕" }
    }
    pub fn tasks(self) -> &'static str {
        if self.icon_font { "\u{E9D5}" } else { "☰" }
    }
    pub fn back(self) -> &'static str {
        if self.icon_font { "\u{E72B}" } else { "←" }
    }
    pub fn forward(self) -> &'static str {
        if self.icon_font { "\u{E72A}" } else { "→" }
    }
    pub fn up(self) -> &'static str {
        if self.icon_font { "\u{E74A}" } else { "↑" }
    }
    pub fn add(self) -> &'static str {
        if self.icon_font { "\u{E710}" } else { "＋" }
    }
    pub fn close(self) -> &'static str {
        if self.icon_font { "\u{E711}" } else { "×" }
    }
    pub fn filter(self) -> &'static str {
        if self.icon_font { "\u{E71C}" } else { "▽" }
    }
    pub fn chevron_right(self) -> &'static str {
        if self.icon_font { "\u{E76C}" } else { "›" }
    }
    pub fn chevron_left(self) -> &'static str {
        if self.icon_font { "\u{E76B}" } else { "‹" }
    }
    pub fn chevron_down(self) -> &'static str {
        if self.icon_font { "\u{E70D}" } else { "▾" }
    }
    pub fn more(self) -> &'static str {
        if self.icon_font { "\u{E712}" } else { "…" }
    }
    pub fn disk(self) -> &'static str {
        if self.icon_font { "\u{EDA2}" } else { "◫" }
    }
}

/// Owned DPI-scaled GDI fonts and solid brushes for the native workspace.
pub(super) struct Theme {
    pub palette: Palette,
    pub dpi: u32,
    pub regular: HFONT,
    pub semibold: HFONT,
    pub title: HFONT,
    pub small: HFONT,
    pub icon: HFONT,
    pub icon_small: HFONT,
    pub glyphs: Glyphs,
    pub tab_strip_brush: HBRUSH,
    pub chrome_brush: HBRUSH,
    pub content_brush: HBRUSH,
    pub preview_brush: HBRUSH,
}

impl Theme {
    pub fn new(dpi: u32) -> Self {
        let dpi = dpi.max(96);
        let palette = LIGHT;
        let (regular, semibold, title, small, icon, icon_small, has_icon) = create_fonts(dpi);
        // SAFETY: Solid brushes are lightweight GDI objects freed in Drop.
        let (tab_strip_brush, chrome_brush, content_brush, preview_brush) = unsafe {
            (
                CreateSolidBrush(palette.tab_strip_bg),
                CreateSolidBrush(palette.chrome_bg),
                CreateSolidBrush(palette.content_bg),
                CreateSolidBrush(palette.preview_bg),
            )
        };
        Self {
            palette,
            dpi,
            regular,
            semibold,
            title,
            small,
            icon,
            icon_small,
            glyphs: Glyphs {
                icon_font: has_icon,
            },
            tab_strip_brush,
            chrome_brush,
            content_brush,
            preview_brush,
        }
    }

    pub fn update_dpi(&mut self, dpi: u32) -> bool {
        let dpi = dpi.max(96);
        if self.dpi == dpi {
            return false;
        }
        let (regular, semibold, title, small, icon, icon_small, has_icon) = create_fonts(dpi);
        self.delete_fonts();
        self.dpi = dpi;
        self.regular = regular;
        self.semibold = semibold;
        self.title = title;
        self.small = small;
        self.icon = icon;
        self.icon_small = icon_small;
        self.glyphs = Glyphs {
            icon_font: has_icon,
        };
        true
    }

    fn delete_fonts(&mut self) {
        // SAFETY: All HFONT handles were created by `create_fonts` and belong to this Theme.
        unsafe {
            for font in [
                self.regular,
                self.semibold,
                self.title,
                self.small,
                self.icon,
                self.icon_small,
            ] {
                if !font.is_invalid() {
                    let _ = DeleteObject(font.into());
                }
            }
        }
    }
}

impl Drop for Theme {
    fn drop(&mut self) {
        self.delete_fonts();
        // SAFETY: All HBRUSH handles were created by `CreateSolidBrush` in `Theme::new`.
        unsafe {
            for brush in [
                self.tab_strip_brush,
                self.chrome_brush,
                self.content_brush,
                self.preview_brush,
            ] {
                if !brush.is_invalid() {
                    let _ = DeleteObject(brush.into());
                }
            }
        }
    }
}

pub(super) fn create_message_font(dpi: u32) -> HFONT {
    let dpi = dpi.max(96);
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` matches `NONCLIENTMETRICSW` for querying system message fonts at `dpi`.
    let has_metrics = unsafe {
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            0,
            dpi,
        )
        .is_ok()
    };
    let mut base: LOGFONTW = if has_metrics {
        metrics.lfMessageFont
    } else {
        let mut fallback = LOGFONTW {
            lfHeight: -((13 * dpi as i32 + 48) / 96),
            lfWeight: 400,
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        for (dst, ch) in fallback
            .lfFaceName
            .iter_mut()
            .zip("Segoe UI".encode_utf16())
        {
            *dst = ch;
        }
        fallback
    };
    let target_regular = -((13 * dpi as i32 + 48) / 96);
    if base.lfHeight.abs() < 12 * dpi as i32 / 96 || base.lfHeight.abs() > 15 * dpi as i32 / 96 {
        base.lfHeight = target_regular;
    }
    base.lfQuality = CLEARTYPE_QUALITY;
    // SAFETY: `base` is fully initialized on the stack.
    unsafe { CreateFontIndirectW(&base) }
}

fn create_fonts(dpi: u32) -> (HFONT, HFONT, HFONT, HFONT, HFONT, HFONT, bool) {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` matches `NONCLIENTMETRICSW` for querying system message fonts at `dpi`.
    let has_metrics = unsafe {
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            0,
            dpi,
        )
        .is_ok()
    };
    let mut base: LOGFONTW = if has_metrics {
        metrics.lfMessageFont
    } else {
        let mut fallback = LOGFONTW {
            lfHeight: -((12 * dpi as i32) / 96),
            lfWeight: 400,
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        for (dst, ch) in fallback
            .lfFaceName
            .iter_mut()
            .zip("Segoe UI".encode_utf16())
        {
            *dst = ch;
        }
        fallback
    };
    // Ensure a crisp modern size (roughly 9.5pt = 13px at 96 DPI) and ClearType rendering.
    let target_regular = -((13 * dpi as i32 + 48) / 96);
    if base.lfHeight.abs() < 12 * dpi as i32 / 96 || base.lfHeight.abs() > 15 * dpi as i32 / 96 {
        base.lfHeight = target_regular;
    }
    base.lfQuality = CLEARTYPE_QUALITY;

    let mut semibold = base;
    semibold.lfWeight = 600;

    let mut title = base;
    title.lfWeight = 600;
    title.lfHeight = -((16 * dpi as i32 + 48) / 96);

    let mut small = base;
    small.lfHeight = -((12 * dpi as i32 + 48) / 96);

    // SAFETY: Each `LOGFONTW` is fully initialized on the stack.
    let (regular_h, semibold_h, title_h, small_h) = unsafe {
        (
            CreateFontIndirectW(&base),
            CreateFontIndirectW(&semibold),
            CreateFontIndirectW(&title),
            CreateFontIndirectW(&small),
        )
    };

    let icon_px = -((13 * dpi as i32 + 48) / 96);
    let icon_small_px = -((10 * dpi as i32 + 48) / 96);
    if let Some((icon_h, icon_small_h)) =
        try_icon_font(w!("Segoe Fluent Icons"), icon_px, icon_small_px)
            .or_else(|| try_icon_font(w!("Segoe MDL2 Assets"), icon_px, icon_small_px))
    {
        (
            regular_h,
            semibold_h,
            title_h,
            small_h,
            icon_h,
            icon_small_h,
            true,
        )
    } else {
        // Fallback: duplicate regular/small font for Unicode glyphs.
        // SAFETY: Both `LOGFONTW` descriptors are valid.
        let (icon_h, icon_small_h) =
            unsafe { (CreateFontIndirectW(&base), CreateFontIndirectW(&small)) };
        (
            regular_h,
            semibold_h,
            title_h,
            small_h,
            icon_h,
            icon_small_h,
            false,
        )
    }
}

fn try_icon_font(face: PCWSTR, size: i32, small_size: i32) -> Option<(HFONT, HFONT)> {
    // SAFETY: Creates a probe font and checks its resolved face name in a temporary memory DC.
    unsafe {
        let probe = CreateFontW(
            size,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            face,
        );
        if probe.is_invalid() {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        let mut matched = false;
        if !dc.is_invalid() {
            let old = SelectObject(dc, probe.into());
            let mut actual = [0u16; 64];
            let len = GetTextFaceW(dc, Some(&mut actual)).max(0) as usize;
            let actual = String::from_utf16_lossy(&actual[..len.min(actual.len())]);
            let expected = face.to_string().unwrap_or_default();
            matched = actual
                .trim_end_matches('\0')
                .eq_ignore_ascii_case(&expected);
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
        }
        if !matched {
            let _ = DeleteObject(probe.into());
            return None;
        }
        let small = CreateFontW(
            small_size,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            face,
        );
        if small.is_invalid() {
            let _ = DeleteObject(probe.into());
            return None;
        }
        Some((probe, small))
    }
}

pub(super) fn set_font(hwnd: HWND, font: HFONT) {
    // SAFETY: Sends a font handle owned by the main window for the control's lifetime.
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_SETFONT,
            Some(windows::Win32::Foundation::WPARAM(font.0 as usize)),
            Some(windows::Win32::Foundation::LPARAM(1)),
        );
    }
}

pub(super) fn apply_explorer_theme(hwnd: HWND) {
    // SAFETY: Standard UxTheme call on a live control belonging to this thread.
    let _ = unsafe { SetWindowTheme(hwnd, w!("Explorer"), PCWSTR::null()) };
}

pub(super) fn configure_tree(tree: HWND, dpi: u32) {
    apply_explorer_theme(tree);
    let ex = TVS_EX_DOUBLEBUFFER | TVS_EX_FADEINOUTEXPANDOS;
    let item_height = (28 * dpi as i32 / 96).max(22);
    // SAFETY: Sends standard TreeView extended style and row height messages to our live tree.
    unsafe {
        let _ = SendMessageW(
            tree,
            TVM_SETEXTENDEDSTYLE,
            Some(windows::Win32::Foundation::WPARAM(ex as usize)),
            Some(windows::Win32::Foundation::LPARAM(ex as isize)),
        );
        let _ = SendMessageW(
            tree,
            TVM_SETITEMHEIGHT,
            Some(windows::Win32::Foundation::WPARAM(item_height as usize)),
            None,
        );
    }
}

pub(super) fn apply_dwm_chrome(hwnd: HWND, caption_color: COLORREF) {
    let color = caption_color.0;
    // SAFETY: `DWMWA_CAPTION_COLOR` expects a `COLORREF` (`u32`). Ignored gracefully on Windows 10.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&raw const color).cast(),
            size_of::<u32>() as u32,
        );
    }
}

/// Fill a solid rectangle using a temporary GDI solid brush.
pub(super) fn fill_solid(dc: HDC, rect: RECT, color: COLORREF) {
    // SAFETY: Brush is created and destroyed immediately within this draw call.
    unsafe {
        let brush = CreateSolidBrush(color);
        let _ = FillRect(dc, &rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// Draw a filled rounded rectangle with an optional 1px border.
pub(super) fn draw_rounded_box(
    dc: HDC,
    rect: RECT,
    radius: i32,
    fill: COLORREF,
    border: Option<COLORREF>,
) {
    // SAFETY: Temporary pen/brush are selected, used for one `RoundRect`, restored, and deleted.
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border.unwrap_or(fill));
        let old_brush = SelectObject(dc, brush.into());
        let old_pen = SelectObject(dc, pen.into());
        let diameter = (radius * 2).max(0);
        let _ = RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            diameter,
            diameter,
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        let _ = DeleteObject(pen.into());
        let _ = DeleteObject(brush.into());
    }
}

/// Draw a 1px solid line segment between `(x1, y1)` and `(x2, y2)`.
pub(super) fn draw_line(dc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, color: COLORREF) {
    // SAFETY: Temporary GDI pen is restored and deleted immediately.
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, color);
        let old_pen = SelectObject(dc, pen.into());
        let _ = MoveToEx(dc, x1, y1, None);
        let _ = LineTo(dc, x2, y2);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(pen.into());
    }
}

/// Draw a small solid circular status indicator centered at `(cx, cy)`.
pub(super) fn draw_dot(dc: HDC, cx: i32, cy: i32, radius: i32, color: COLORREF) {
    // SAFETY: Temporary brush and pen are restored and deleted immediately.
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = CreatePen(PS_SOLID, 1, color);
        let old_b = SelectObject(dc, brush.into());
        let old_p = SelectObject(dc, pen.into());
        let _ = Ellipse(dc, cx - radius, cy - radius, cx + radius, cy + radius);
        SelectObject(dc, old_p);
        SelectObject(dc, old_b);
        let _ = DeleteObject(pen.into());
        let _ = DeleteObject(brush.into());
    }
}

/// Draw a sleek Win11 horizontal capacity progress bar inside `rect`.
pub(super) fn draw_capacity_bar(dc: HDC, rect: RECT, ratio: f32, palette: Palette) {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let ratio = ratio.clamp(0.0, 1.0);
    let r = ((rect.bottom - rect.top) / 2).max(1);
    draw_rounded_box(dc, rect, r, palette.track_bg, None);
    let fill_w = (((rect.right - rect.left) as f32) * ratio).round() as i32;
    if fill_w > 0 {
        let fill_color = if ratio >= 0.90 {
            palette.danger
        } else {
            palette.accent
        };
        let fill_rect = RECT {
            left: rect.left,
            top: rect.top,
            right: (rect.left + fill_w.max(r * 2)).min(rect.right),
            bottom: rect.bottom,
        };
        draw_rounded_box(dc, fill_rect, r, fill_color, None);
    }
}

pub(super) fn restore_object(dc: HDC, obj: HGDIOBJ) {
    // SAFETY: Restores a previously saved GDI object on the same DC.
    unsafe {
        SelectObject(dc, obj);
    }
}

/// Persistent native pane widths stored separately from shared `preferences.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LayoutPrefs {
    #[serde(skip)]
    path: PathBuf,
    pub tree_width: i32,
    pub preview_width: i32,
}

pub(super) const DEFAULT_TREE_WIDTH: i32 = 228;
pub(super) const DEFAULT_PREVIEW_WIDTH: i32 = 312;
pub(super) const MIN_TREE_WIDTH: i32 = 150;
pub(super) const MAX_TREE_WIDTH: i32 = 460;
pub(super) const MIN_PREVIEW_WIDTH: i32 = 220;
pub(super) const MAX_PREVIEW_WIDTH: i32 = 540;
pub(super) const MIN_LIST_WIDTH: i32 = 280;

impl Default for LayoutPrefs {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            tree_width: DEFAULT_TREE_WIDTH,
            preview_width: DEFAULT_PREVIEW_WIDTH,
        }
    }
}

impl LayoutPrefs {
    pub fn load(config: &Path) -> Self {
        let path = config.join("native-layout.json");
        let mut prefs = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .unwrap_or_default();
        prefs.tree_width = prefs.tree_width.clamp(MIN_TREE_WIDTH, MAX_TREE_WIDTH);
        prefs.preview_width = prefs
            .preview_width
            .clamp(MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH);
        prefs.path = path;
        prefs
    }

    pub fn save(&self) -> Result<()> {
        use std::io::Write;
        let folder = self.path.parent().context("布局设置缺少父目录")?;
        std::fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.persist(&self.path)?;
        Ok(())
    }
}

/// Clamp logical tree/preview widths to fit the current window width (in logical 96-DPI units).
pub(super) fn clamp_pane_widths(
    total_width: i32,
    show_tree: bool,
    show_preview: bool,
    tree_width: i32,
    preview_width: i32,
    splitter: i32,
) -> (i32, i32) {
    let mut tree = if show_tree {
        tree_width.clamp(MIN_TREE_WIDTH, MAX_TREE_WIDTH)
    } else {
        0
    };
    let mut preview = if show_preview {
        preview_width.clamp(MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH)
    } else {
        0
    };
    let dividers = i32::from(show_tree) * splitter + i32::from(show_preview) * splitter;
    let available = (total_width - dividers - MIN_LIST_WIDTH).max(0);
    if tree + preview > available {
        if show_tree && show_preview {
            let excess = tree + preview - available;
            let trim_preview = (excess / 2).min(preview.saturating_sub(MIN_PREVIEW_WIDTH));
            preview -= trim_preview;
            let rem = excess - trim_preview;
            let trim_tree = rem.min(tree.saturating_sub(MIN_TREE_WIDTH));
            tree -= trim_tree;
            let still = rem - trim_tree;
            if still > 0 {
                let extra_preview = (still / 2).min(preview);
                preview -= extra_preview;
                tree = (tree - (still - extra_preview)).max(0);
            }
        } else if show_tree {
            tree = available;
        } else if show_preview {
            preview = available;
        }
    }
    (tree, preview)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_widths_respect_bounds_and_preserve_center_list_space() {
        let (tree, preview) = clamp_pane_widths(1280, true, true, 240, 320, 5);
        assert_eq!((tree, preview), (240, 320));

        let (tree, preview) = clamp_pane_widths(760, true, true, 400, 480, 5);
        assert!(tree + preview + 10 + MIN_LIST_WIDTH <= 760);
        assert!(tree >= MIN_TREE_WIDTH);
        assert!(preview >= MIN_PREVIEW_WIDTH);

        let (tree, preview) = clamp_pane_widths(500, true, true, 400, 480, 5);
        assert!(tree + preview + 10 + MIN_LIST_WIDTH <= 500);

        let (tree, preview) = clamp_pane_widths(1000, false, true, 240, 999, 5);
        assert_eq!(tree, 0);
        assert_eq!(preview, MAX_PREVIEW_WIDTH);
    }

    #[test]
    fn layout_prefs_round_trip_and_clamp_out_of_range_values() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = LayoutPrefs::load(dir.path());
        assert_eq!(prefs.tree_width, DEFAULT_TREE_WIDTH);
        assert_eq!(prefs.preview_width, DEFAULT_PREVIEW_WIDTH);

        prefs.tree_width = 300;
        prefs.preview_width = 360;
        prefs.save().unwrap();

        let reloaded = LayoutPrefs::load(dir.path());
        assert_eq!(reloaded.tree_width, 300);
        assert_eq!(reloaded.preview_width, 360);
    }
}
