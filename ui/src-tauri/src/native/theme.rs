use crate::preferences::ThemeMode;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, RECT},
        Graphics::{
            Dwm::{
                DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_USE_IMMERSIVE_DARK_MODE,
                DwmSetWindowAttribute,
            },
            Gdi::{
                CLEARTYPE_QUALITY, CreateCompatibleDC, CreateFontIndirectW, CreateFontW, CreatePen,
                CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteDC, DeleteObject, Ellipse,
                FF_DONTCARE, FONT_CLIP_PRECISION, FillRect, GetTextFaceW, HBRUSH, HDC, HFONT,
                HGDIOBJ, LOGFONTW, LineTo, MoveToEx, OUT_DEFAULT_PRECIS, PS_SOLID, RoundRect,
                SelectObject,
            },
        },
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Controls::{
                SetWindowTheme, TVM_SETEXTENDEDSTYLE, TVM_SETITEMHEIGHT, TVS_EX_DOUBLEBUFFER,
                TVS_EX_FADEINOUTEXPANDOS,
            },
            HiDpi::SystemParametersInfoForDpi,
            WindowsAndMessaging::{
                NONCLIENTMETRICSW, SPI_GETHIGHCONTRAST, SPI_GETNONCLIENTMETRICS, SendMessageW,
                SystemParametersInfoW, WM_SETFONT,
            },
        },
    },
    core::{BOOL, PCWSTR, w},
};

/// Build a Win32 `COLORREF` (`0x00BBGGRR`) from standard RGB bytes.
pub(super) const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Appearance {
    Light,
    Dark,
    HighContrast,
}

pub(super) fn system_high_contrast() -> bool {
    let mut info = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: The output structure has the required size and is valid throughout the call.
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            info.cbSize,
            Some((&raw mut info).cast()),
            Default::default(),
        )
        .is_ok()
            && info.dwFlags.contains(HCF_HIGHCONTRASTON)
    }
}

pub(super) fn system_dark_mode() -> bool {
    let mut light = 1u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: The query accepts only a DWORD and writes into a suitably sized buffer.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&raw mut bytes),
        )
        .is_ok()
            && light == 0
    }
}

pub(super) fn resolve_appearance(mode: ThemeMode, sys_dark: bool, sys_hc: bool) -> Appearance {
    if sys_hc {
        Appearance::HighContrast
    } else if mode == ThemeMode::Dark || (mode == ThemeMode::System && sys_dark) {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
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

pub(super) const DARK: Palette = Palette {
    tab_strip_bg: rgb(32, 32, 32),
    chrome_bg: rgb(44, 44, 44),
    content_bg: rgb(25, 25, 25),
    preview_bg: rgb(32, 32, 32),
    input_bg: rgb(45, 45, 45),
    border: rgb(58, 58, 58),
    control_border: rgb(94, 94, 94),
    control_border_hover: rgb(144, 144, 144),
    hover_tab: rgb(55, 55, 55),
    hover_button: rgb(61, 61, 61),
    press_button: rgb(68, 68, 68),
    close_hover: rgb(75, 75, 75),
    accent: rgb(96, 205, 255),
    accent_hover: rgb(134, 218, 255),
    accent_press: rgb(76, 185, 235),
    accent_soft: rgb(32, 60, 72),
    accent_soft_border: rgb(59, 116, 142),
    text: rgb(243, 243, 243),
    text_muted: rgb(166, 166, 166),
    text_disabled: rgb(143, 143, 143),
    text_on_accent: rgb(16, 24, 28),
    group_header_bg: rgb(39, 39, 39),
    dupe_alt_bg: rgb(33, 38, 43),
    track_bg: rgb(70, 70, 70),
    success: rgb(127, 218, 142),
    success_soft: rgb(31, 57, 37),
    warning: rgb(255, 202, 117),
    warning_soft: rgb(67, 49, 27),
    danger: rgb(255, 155, 148),
    danger_soft: rgb(67, 38, 38),
    danger_border: rgb(151, 84, 80),
};

fn high_contrast_palette() -> Palette {
    use windows::Win32::Graphics::Gdi::{
        COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
        GetSysColor,
    };
    // SAFETY: These are system color indices and do not require a window or device context.
    let color = |index| COLORREF(unsafe { GetSysColor(index) });
    let bg = color(COLOR_WINDOW);
    let text = color(COLOR_WINDOWTEXT);
    let accent = color(COLOR_HIGHLIGHT);
    Palette {
        tab_strip_bg: bg,
        chrome_bg: bg,
        content_bg: bg,
        preview_bg: bg,
        input_bg: bg,
        border: text,
        control_border: text,
        control_border_hover: text,
        hover_tab: bg,
        hover_button: bg,
        press_button: bg,
        close_hover: bg,
        accent,
        accent_hover: accent,
        accent_press: accent,
        accent_soft: bg,
        accent_soft_border: text,
        text,
        text_muted: text,
        text_disabled: color(COLOR_GRAYTEXT),
        text_on_accent: color(COLOR_HIGHLIGHTTEXT),
        group_header_bg: bg,
        dupe_alt_bg: bg,
        track_bg: bg,
        success: text,
        success_soft: bg,
        warning: text,
        warning_soft: bg,
        danger: text,
        danger_soft: bg,
        danger_border: text,
    }
}

impl Appearance {
    pub fn current(mode: ThemeMode) -> Self {
        resolve_appearance(mode, system_dark_mode(), system_high_contrast())
    }

    fn palette(self) -> Palette {
        match self {
            Self::Light => LIGHT,
            Self::Dark => DARK,
            Self::HighContrast => high_contrast_palette(),
        }
    }
}

impl Palette {
    fn brushes(self) -> [HBRUSH; 4] {
        // SAFETY: Each brush is owned by Theme and released after replacement or on drop.
        [
            self.tab_strip_bg,
            self.chrome_bg,
            self.content_bg,
            self.input_bg,
        ]
        .map(|color| unsafe { CreateSolidBrush(color) })
    }
}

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
    pub appearance: Appearance,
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
    pub input_brush: HBRUSH,
}

impl Theme {
    pub fn new(dpi: u32, appearance: Appearance) -> Self {
        let dpi = dpi.max(96);
        let palette = appearance.palette();
        let (regular, semibold, title, small, icon, icon_small, has_icon) = create_fonts(dpi);
        let [tab_strip_brush, chrome_brush, content_brush, input_brush] = palette.brushes();
        Self {
            appearance,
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
            input_brush,
        }
    }

    pub fn update_appearance(&mut self, appearance: Appearance) -> bool {
        let palette = appearance.palette();
        if self.appearance == appearance && self.palette == palette {
            return false;
        }
        let brushes = palette.brushes();
        self.delete_brushes();
        [
            self.tab_strip_brush,
            self.chrome_brush,
            self.content_brush,
            self.input_brush,
        ] = brushes;
        self.appearance = appearance;
        self.palette = palette;
        true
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

    fn delete_brushes(&self) {
        // SAFETY: These brushes belong to Theme and are released on the UI thread.
        unsafe {
            for brush in [
                self.tab_strip_brush,
                self.chrome_brush,
                self.content_brush,
                self.input_brush,
            ] {
                if !brush.is_invalid() {
                    let _ = DeleteObject(brush.into());
                }
            }
        }
    }
}

impl Drop for Theme {
    fn drop(&mut self) {
        self.delete_fonts();
        self.delete_brushes();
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
    if !system_high_contrast() {
        apply_control_theme(hwnd, Appearance::Light);
    }
}

pub(super) fn apply_control_theme(hwnd: HWND, appearance: Appearance) {
    // SAFETY: Clearing the app name restores the control's default Windows visual style.
    unsafe {
        let style = match appearance {
            Appearance::Light => w!("Explorer"),
            Appearance::Dark => w!("DarkMode_Explorer"),
            Appearance::HighContrast => PCWSTR::null(),
        };
        if SetWindowTheme(hwnd, style, PCWSTR::null()).is_err() && appearance == Appearance::Dark {
            let _ = SetWindowTheme(hwnd, w!("Explorer"), PCWSTR::null());
        }
    }
}

pub(super) fn apply_list_theme(hwnd: HWND, appearance: Appearance, palette: Palette) {
    use super::controls::{
        LVM_GETHEADER, LVM_SETBKCOLOR, LVM_SETTEXTBKCOLOR, LVM_SETTEXTCOLOR, send,
    };
    apply_control_theme(hwnd, appearance);
    let header = HWND(send(hwnd, LVM_GETHEADER, 0, 0) as *mut _);
    if !header.is_invalid() {
        apply_control_theme(header, appearance);
    }
    for (msg, color) in [
        (LVM_SETBKCOLOR, palette.content_bg),
        (LVM_SETTEXTBKCOLOR, palette.content_bg),
        (LVM_SETTEXTCOLOR, palette.text),
    ] {
        send(hwnd, msg, 0, color.0 as isize);
    }
}

pub(super) fn configure_tree(tree: HWND, dpi: u32) {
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

pub(super) fn apply_dwm_chrome(hwnd: HWND, caption_color: Option<COLORREF>, dark: bool) {
    let color = caption_color.map_or(DWMWA_COLOR_DEFAULT, |c| c.0);
    let dark = BOOL::from(dark);
    // SAFETY: Each value matches the attribute's documented type. Older DWM versions may decline it.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        );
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
    #[serde(default)]
    pub window_x: Option<i32>,
    #[serde(default)]
    pub window_y: Option<i32>,
    #[serde(default)]
    pub window_width: Option<i32>,
    #[serde(default)]
    pub window_height: Option<i32>,
    #[serde(default)]
    pub maximized: bool,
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
            window_x: None,
            window_y: None,
            window_width: None,
            window_height: None,
            maximized: false,
        }
    }
}

impl LayoutPrefs {
    pub fn window_rect(&self) -> Option<RECT> {
        let left = self.window_x?;
        let top = self.window_y?;
        Some(RECT {
            left,
            top,
            right: left.saturating_add(self.window_width?),
            bottom: top.saturating_add(self.window_height?),
        })
    }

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

pub(super) fn scale_px(logical: i32, dpi: u32) -> i32 {
    (f64::from(logical) * f64::from(dpi) / 96.0).round() as i32
}

pub(super) fn unscale_px(physical: i32, dpi: u32) -> i32 {
    (f64::from(physical) * 96.0 / f64::from(dpi.max(1))).round() as i32
}

pub(super) fn clamp_window_rect(desired: RECT, work_area: RECT, min_w: i32, min_h: i32) -> RECT {
    let width = desired
        .right
        .saturating_sub(desired.left)
        .max(min_w)
        .min(work_area.right - work_area.left);
    let height = desired
        .bottom
        .saturating_sub(desired.top)
        .max(min_h)
        .min(work_area.bottom - work_area.top);
    let left = desired.left.clamp(work_area.left, work_area.right - width);
    let top = desired.top.clamp(work_area.top, work_area.bottom - height);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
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
    fn contrast_overrides_all_modes_and_only_system_follows_dark_setting() {
        for dark in [false, true] {
            for (mode, expected) in [
                (
                    ThemeMode::System,
                    if dark {
                        Appearance::Dark
                    } else {
                        Appearance::Light
                    },
                ),
                (ThemeMode::Light, Appearance::Light),
                (ThemeMode::Dark, Appearance::Dark),
            ] {
                assert_eq!(
                    resolve_appearance(mode, dark, true),
                    Appearance::HighContrast
                );
                assert_eq!(resolve_appearance(mode, dark, false), expected);
            }
        }
    }

    #[test]
    fn dpi_sizes_round_to_nearest_and_preserve_logical_widths() {
        assert_eq!(scale_px(18, 120), 23);
        assert_eq!(scale_px(160, 144), 240);
        for dpi in [96, 120, 144, 168, 192, 288] {
            for width in [0, 1, 18, 77, 202, 401] {
                assert_eq!(unscale_px(scale_px(width, dpi), dpi), width);
            }
        }
    }

    #[test]
    fn restored_window_fits_the_monitor_work_area() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let work = rect(-800, 40, 0, 600);
        for (desired, expected) in [
            (rect(-600, 90, -200, 370), rect(-600, 90, -200, 370)),
            (rect(-2000, -300, -1600, -20), rect(-800, 40, -400, 320)),
            (rect(200, 500, 1800, 1500), work),
            (rect(-10, 530, -9, 531), rect(-320, 400, 0, 600)),
        ] {
            assert_eq!(clamp_window_rect(desired, work, 320, 200), expected);
        }
        assert_eq!(clamp_window_rect(work, work, 900, 700), work);
    }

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
        std::fs::write(
            dir.path().join("native-layout.json"),
            r#"{"tree_width":238,"preview_width":325}"#,
        )
        .unwrap();
        let mut prefs = LayoutPrefs::load(dir.path());
        assert_eq!((prefs.tree_width, prefs.preview_width), (238, 325));
        assert_eq!(prefs.window_rect(), None);
        assert!(!prefs.maximized);

        prefs.window_x = Some(-1024);
        prefs.window_y = Some(72);
        prefs.window_width = Some(820);
        prefs.window_height = Some(600);
        prefs.maximized = true;
        prefs.tree_width = 300;
        prefs.preview_width = 360;
        prefs.save().unwrap();

        let reloaded = LayoutPrefs::load(dir.path());
        assert_eq!(reloaded, prefs);
        assert_eq!(reloaded.window_rect().unwrap().right, -204);
        assert_eq!(reloaded.tree_width, 300);
        assert_eq!(reloaded.preview_width, 360);
    }
}
