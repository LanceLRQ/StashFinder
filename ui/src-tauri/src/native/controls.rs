use anyhow::{Context, Result, ensure};
pub(super) use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject, GetSysColorBrush, HBITMAP,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

pub(super) fn instance() -> Result<HINSTANCE> {
    // SAFETY: A null module name refers to this executable.
    Ok(unsafe { GetModuleHandleW(None)? }.into())
}

pub(super) fn send(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    // SAFETY: The caller chooses the message and retains any synchronous parameter.
    unsafe { SendMessageW(hwnd, message, Some(WPARAM(w)), Some(LPARAM(l))).0 }
}

pub(super) fn child(
    parent: HWND,
    id: usize,
    class: PCWSTR,
    label: &str,
    style: u32,
    edge: bool,
) -> Result<HWND> {
    let module = instance()?;
    // SAFETY: Child controls belong to the UI thread. Windows copies the label during creation.
    unsafe {
        let hwnd = CreateWindowExW(
            if edge {
                WS_EX_CLIENTEDGE
            } else {
                WINDOW_EX_STYLE(0)
            },
            class,
            &HSTRING::from(label),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(id as *mut _)),
            Some(module),
            None,
        )?;
        send(
            hwnd,
            WM_SETFONT,
            GetStockObject(DEFAULT_GUI_FONT).0 as usize,
            0,
        );
        Ok(hwnd)
    }
}

pub(super) fn set_text(hwnd: HWND, value: &str) {
    if text(hwnd) == value {
        return;
    }
    // SAFETY: Windows copies this string synchronously.
    let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(value)) };
}

pub(super) fn text(hwnd: HWND) -> String {
    // SAFETY: The string length and writable buffer are supplied to the calling thread's control.
    unsafe {
        let mut buffer = vec![0; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let length = GetWindowTextW(hwnd, &mut buffer).max(0) as usize;
        String::from_utf16_lossy(&buffer[..length])
    }
}

pub(super) fn show(hwnd: HWND, visible: bool) {
    // SAFETY: Reads the control's WS_VISIBLE flag before calling ShowWindow to avoid redundant repaints.
    let currently_visible = unsafe { (GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0) != 0 };
    if currently_visible == visible {
        return;
    }
    // SAFETY: This handle identifies a control owned by the calling UI thread.
    let _ = unsafe { ShowWindow(hwnd, if visible { SW_SHOWNA } else { SW_HIDE }) };
}

pub(super) fn enable(hwnd: HWND, enabled: bool) {
    // SAFETY: Reads current enabled state on the UI thread to skip no-op WM_ENABLE redraws.
    if unsafe { IsWindowEnabled(hwnd).as_bool() } == enabled {
        return;
    }
    // SAFETY: This handle identifies a control owned by the calling UI thread.
    let _ = unsafe { EnableWindow(hwnd, enabled) };
}

pub(super) fn focus(hwnd: HWND) {
    // SAFETY: Focus moves to a control on the current UI thread.
    let _ = unsafe { SetFocus(Some(hwnd)) };
}

pub(super) fn place(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) {
    let width = width.max(0);
    let height = height.max(0);
    // SAFETY: Compares desired parent-relative bounds to avoid redundant MoveWindow repaints.
    unsafe {
        if let Ok(parent) = GetParent(hwnd)
            && !parent.is_invalid()
        {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let mut tl = POINT {
                    x: rect.left,
                    y: rect.top,
                };
                if windows::Win32::Graphics::Gdi::ScreenToClient(parent, &mut tl).as_bool()
                    && tl.x == x
                    && tl.y == y
                    && (rect.right - rect.left) == width
                    && (rect.bottom - rect.top) == height
                {
                    return;
                }
            }
        }
        let _ = MoveWindow(hwnd, x, y, width, height, true);
    }
}

pub(super) fn check(hwnd: HWND, value: bool) {
    if checked(hwnd) == value {
        return;
    }
    send(hwnd, BM_SETCHECK, usize::from(value), 0);
}

pub(super) fn checked(hwnd: HWND) -> bool {
    send(hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize
}

pub(super) fn confirm(owner: HWND, title: &str, message: &str) -> bool {
    // SAFETY: The application's window owns the modal confirmation.
    unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(message),
            &HSTRING::from(title),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        ) == IDYES
    }
}

pub(super) fn info(owner: HWND, title: &str, message: &str) {
    // SAFETY: The application's window owns the modal message.
    unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(message),
            &HSTRING::from(title),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub(super) fn below_button(button: HWND) -> Option<POINT> {
    let mut rect = RECT::default();
    // SAFETY: The toolbar button belongs to this workspace.
    unsafe { GetWindowRect(button, &mut rect).ok()? };
    Some(POINT {
        x: rect.left,
        y: rect.bottom,
    })
}

pub(super) fn align_combo(combo: HWND, height: i32) {
    // The closed border varies with DPI and theme. Resize only the selection field.
    let mut rect = RECT::default();
    // SAFETY: This reads the bounds of a live combo box.
    if unsafe { GetWindowRect(combo, &mut rect) }.is_ok() {
        let adjustment = height - (rect.bottom - rect.top);
        if adjustment != 0 {
            let item = send(combo, CB_GETITEMHEIGHT, usize::MAX, 0);
            send(
                combo,
                CB_SETITEMHEIGHT,
                usize::MAX,
                item + adjustment as isize,
            );
        }
    }
}

pub(super) fn combo_fill(hwnd: HWND, values: &[String], selected: usize) {
    send(hwnd, CB_RESETCONTENT, 0, 0);
    for value in values {
        let value = HSTRING::from(value);
        send(hwnd, CB_ADDSTRING, 0, value.as_ptr() as isize);
    }
    send(hwnd, CB_SETCURSEL, selected, 0);
}

pub(super) fn popup(owner: HWND, groups: &[(&str, &[(usize, &str)])]) -> Result<()> {
    // SAFETY: The parent menu owns submenus once appended and owns all label copies.
    unsafe {
        let menu = CreateMenu()?;
        for (label, items) in groups {
            let submenu = CreatePopupMenu()?;
            for &(id, label) in *items {
                if id == 0 {
                    AppendMenuW(submenu, MF_SEPARATOR, 0, None)?;
                } else {
                    AppendMenuW(submenu, MF_STRING, id, &HSTRING::from(label))?;
                }
            }
            AppendMenuW(menu, MF_POPUP, submenu.0 as usize, &HSTRING::from(*label))?;
        }
        SetMenu(owner, Some(menu))?;
    }
    Ok(())
}

#[derive(Clone)]
pub(super) enum Field {
    Edit(&'static str, String),
    ReadOnly(&'static str, String),
    Rename(&'static str, String, bool),
    Check(&'static str, bool),
    Choice(&'static str, Vec<String>, usize),
    Categories(Vec<(String, bool)>),
    Registration(Vec<(String, String)>),
}

#[derive(Debug)]
pub(super) enum Value {
    Text(String),
    Check(bool),
    Choice(usize),
    Categories(Vec<usize>),
    Registration(Vec<(usize, String)>),
}

pub(super) struct Values(std::vec::IntoIter<Value>);
impl Values {
    pub fn text(&mut self) -> String {
        match self.0.next().expect("form field") {
            Value::Text(value) => value,
            _ => unreachable!("edit field"),
        }
    }
    pub fn check(&mut self) -> bool {
        match self.0.next().expect("form field") {
            Value::Check(value) => value,
            _ => unreachable!("checkbox field"),
        }
    }
    pub fn choice(&mut self) -> usize {
        match self.0.next().expect("form field") {
            Value::Choice(value) => value,
            _ => unreachable!("choice field"),
        }
    }
    pub fn categories(&mut self) -> Vec<usize> {
        match self.0.next().expect("form field") {
            Value::Categories(rows) => rows,
            _ => unreachable!("category list"),
        }
    }
    pub fn registrations(&mut self) -> Vec<(usize, String)> {
        match self.0.next().expect("form field") {
            Value::Registration(value) => value,
            _ => unreachable!("registration list"),
        }
    }
}

const EDIT_REGISTRATION_NAME: usize = 1000;

pub(super) fn rename_stem_utf16_len(name: &str, is_folder: bool) -> usize {
    let stem = if !is_folder
        && let Some((stem, ext)) = name.rsplit_once('.')
        && !stem.trim_matches('.').is_empty()
        && !ext.is_empty()
    {
        stem
    } else {
        name
    };
    stem.encode_utf16().count()
}

impl Field {
    fn height(&self) -> i32 {
        match self {
            Self::Registration(_) => 232,
            Self::Categories(_) => 216,
            _ => 32,
        }
    }
}

struct Form<'a> {
    title: &'a str,
    fields: &'a [Field],
    children: Vec<HWND>,
    font: windows::Win32::Graphics::Gdi::HFONT,
    result: Option<Result<Values>>,
}

pub(super) fn form(owner: HWND, title: &str, fields: &[Field]) -> Result<Option<Values>> {
    let mut form = Form {
        title,
        fields,
        children: vec![],
        font: windows::Win32::Graphics::Gdi::HFONT::default(),
        result: None,
    };
    // DialogBox consumes the standard template synchronously; actual pixel geometry is set in WM_INITDIALOG.
    #[repr(C, align(4))]
    struct Template(DLGTEMPLATE, [u16; 3]);
    let template = Template(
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
            cx: 260,
            cy: 120,
        },
        [0; 3],
    );
    // SAFETY: Both stack structures remain valid throughout the synchronous modal message loop.
    let result = unsafe {
        DialogBoxIndirectParamW(
            Some(instance()?),
            &template.0,
            Some(owner),
            Some(form_proc),
            LPARAM((&raw mut form) as isize),
        )
    };
    ensure!(
        result != -1,
        "无法打开弹层：{}",
        windows::core::Error::from_thread()
    );
    form.result.transpose()
}

unsafe extern "system" fn form_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    // SAFETY: GWLP_USERDATA points to the live Form supplied by the modal caller. It is only
    // accessed for initialization and button commands, on one UI thread.
    unsafe {
        match message {
            WM_INITDIALOG => {
                let form = &mut *(l.0 as *mut Form<'_>);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0);
                if let Err(error) = init_form(hwnd, form) {
                    form.result = Some(Err(error));
                    let _ = EndDialog(hwnd, 0);
                } else if let Some((Field::Rename(_, name, folder), &edit)) = form
                    .fields
                    .iter()
                    .zip(&form.children)
                    .find(|(f, _)| matches!(f, Field::Rename(..)))
                {
                    focus(edit);
                    send(
                        edit,
                        EM_SETSEL,
                        0,
                        rename_stem_utf16_len(name, *folder) as isize,
                    );
                    return 0;
                }
                1
            }
            WM_NOTIFY if w.0 == 10 => {
                let notice = &*(l.0 as *const NMHDR);
                let Ok(edit) = GetDlgItem(Some(hwnd), EDIT_REGISTRATION_NAME as i32) else {
                    return 0;
                };
                match notice.code {
                    LVN_ITEMCHANGED => {
                        let changed = &*(l.0 as *const NMLISTVIEW);
                        if (changed.uOldState ^ changed.uNewState) & LVIS_SELECTED.0 != 0 {
                            let row = send(
                                notice.hwndFrom,
                                LVM_GETNEXTITEM,
                                usize::MAX,
                                LVNI_SELECTED as isize,
                            );
                            enable(edit, row >= 0);
                            set_text(
                                edit,
                                &if row >= 0 {
                                    registration_name(notice.hwndFrom, row as usize)
                                } else {
                                    String::new()
                                },
                            );
                        }
                        1
                    }
                    LVN_KEYDOWN if (*(l.0 as *const NMLVKEYDOWN)).wVKey == VK_F2.0 => {
                        focus(edit);
                        send(edit, EM_SETSEL, 0, -1);
                        1
                    }
                    _ => 0,
                }
            }
            WM_COMMAND
                if w.0 & 0xffff == EDIT_REGISTRATION_NAME && w.0 >> 16 == EN_CHANGE as usize =>
            {
                if let Ok(list) = GetDlgItem(Some(hwnd), 10) {
                    let row = send(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                    if row >= 0 {
                        let name = HSTRING::from(text(HWND(l.0 as *mut _)));
                        let item = LVITEMW {
                            pszText: PWSTR(name.as_ptr().cast_mut()),
                            ..Default::default()
                        };
                        send(
                            list,
                            LVM_SETITEMTEXTW,
                            row as usize,
                            (&raw const item) as isize,
                        );
                    }
                }
                1
            }
            WM_COMMAND if [IDOK.0, IDCANCEL.0].contains(&((w.0 & 0xffff) as i32)) => {
                let form = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Form<'_>);
                if (w.0 & 0xffff) as i32 == IDOK.0 {
                    let values = form
                        .fields
                        .iter()
                        .zip(&form.children)
                        .map(|(field, &h)| match field {
                            Field::Edit(..) | Field::ReadOnly(..) | Field::Rename(..) => {
                                Value::Text(text(h))
                            }
                            Field::Check(..) => Value::Check(checked(h)),
                            Field::Choice(..) => {
                                Value::Choice(send(h, CB_GETCURSEL, 0, 0).max(0) as usize)
                            }
                            Field::Categories(rows) => Value::Categories(
                                (0..rows.len())
                                    .filter(|&i| send(h, LB_GETSEL, i, 0) > 0)
                                    .collect(),
                            ),
                            Field::Registration(rows) => Value::Registration(
                                (0..rows.len())
                                    .filter(|&i| {
                                        send(h, LVM_GETITEMSTATE, i, LVIS_STATEIMAGEMASK.0 as isize)
                                            == 0x2000
                                    })
                                    .map(|i| (i, registration_name(h, i)))
                                    .collect(),
                            ),
                        })
                        .collect::<Vec<_>>();
                    if let Some(Value::Registration(selected)) =
                        values.iter().find(|v| matches!(v, Value::Registration(_)))
                    {
                        if selected.is_empty() {
                            info(hwnd, "登记分区", "请勾选至少一个分区。");
                            return 1;
                        }
                        if selected
                            .iter()
                            .any(|(_, name)| stashfinder_core::assets::validate_name(name).is_err())
                        {
                            info(
                                hwnd,
                                "名称无效",
                                "名称须为 1～128 个字符，且不能包含控制字符。",
                            );
                            return 1;
                        }
                    }
                    form.result = Some(Ok(Values(values.into_iter())));
                }
                let _ = EndDialog(hwnd, 0);
                1
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Form<'_>;
                if !ptr.is_null() {
                    let form = &mut *ptr;
                    if !form.font.is_invalid() {
                        let _ = windows::Win32::Graphics::Gdi::DeleteObject(form.font.into());
                        form.font = windows::Win32::Graphics::Gdi::HFONT::default();
                    }
                }
                0
            }
            _ => 0,
        }
    }
}

fn registration_name(list: HWND, row: usize) -> String {
    let mut name = [0_u16; 512];
    let mut item = LVITEMW {
        pszText: PWSTR(name.as_mut_ptr()),
        cchTextMax: name.len() as i32,
        ..Default::default()
    };
    let len = send(list, LVM_GETITEMTEXTW, row, (&raw mut item) as isize).max(0) as usize;
    String::from_utf16_lossy(&name[..len])
}

fn init_form(hwnd: HWND, form: &mut Form<'_>) -> Result<()> {
    set_text(hwnd, form.title);
    let fields_h: i32 = form.fields.iter().map(Field::height).sum();
    let (dpi, content_w, client_h) =
        super::modals::size_and_center_dialog(hwnd, 468, 74 + fields_h);
    let font = super::theme::create_message_font(dpi);
    form.font = font;
    let px = |n: i32| n * dpi as i32 / 96;
    let pad = px(16);
    let label_w = px(142);
    let mut y = px(14);
    for (i, field) in form.fields.iter().enumerate() {
        let id = 10 + i;
        let (label, control, height, full) = match field {
            Field::Edit(label, value)
            | Field::ReadOnly(label, value)
            | Field::Rename(label, value, _) => (
                *label,
                child(
                    hwnd,
                    id,
                    w!("EDIT"),
                    value,
                    WS_TABSTOP.0
                        | WS_BORDER.0
                        | ES_AUTOHSCROLL as u32
                        | if matches!(field, Field::ReadOnly(..)) {
                            ES_READONLY as u32
                        } else {
                            0
                        },
                    false,
                )?,
                px(28),
                false,
            ),
            Field::Check(label, value) => {
                let control = child(
                    hwnd,
                    id,
                    w!("BUTTON"),
                    label,
                    WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
                    false,
                )?;
                check(control, *value);
                (*label, control, px(24), true)
            }
            Field::Choice(label, options, selected) => {
                let control = child(
                    hwnd,
                    id,
                    w!("COMBOBOX"),
                    "",
                    WS_TABSTOP.0 | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
                    false,
                )?;
                combo_fill(control, options, *selected);
                (*label, control, px(200), false)
            }
            Field::Categories(rows) => {
                let list = child(
                    hwnd,
                    id,
                    w!("LISTBOX"),
                    "文件分类",
                    WS_TABSTOP.0
                        | WS_BORDER.0
                        | WS_VSCROLL.0
                        | LBS_MULTIPLESEL as u32
                        | LBS_NOINTEGRALHEIGHT as u32,
                    false,
                )?;
                for (i, (name, selected)) in rows.iter().enumerate() {
                    let label = HSTRING::from(name.as_str());
                    send(list, LB_ADDSTRING, 0, label.as_ptr() as isize);
                    send(list, LB_SETSEL, usize::from(*selected), i as isize);
                }
                ("", list, px(208), true)
            }
            Field::Registration(rows) => {
                let list = child(
                    hwnd,
                    id,
                    WC_LISTVIEWW,
                    "可登记分区",
                    WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SINGLESEL,
                    false,
                )?;
                let style = LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER;
                send(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, style as isize);
                super::theme::apply_explorer_theme(list);
                super::theme::set_font(list, font);
                for (i, (label, width)) in [("名称", 148), ("分区", 268)].into_iter().enumerate()
                {
                    let text = HSTRING::from(label);
                    let column = LVCOLUMNW {
                        mask: LVCF_TEXT | LVCF_WIDTH,
                        pszText: PWSTR(text.as_ptr().cast_mut()),
                        cx: px(width),
                        ..Default::default()
                    };
                    send(list, LVM_INSERTCOLUMNW, i, (&raw const column) as isize);
                }
                for (i, (name, label)) in rows.iter().enumerate() {
                    let name = HSTRING::from(name);
                    let mut item = LVITEMW {
                        mask: LVIF_TEXT,
                        iItem: i as i32,
                        pszText: PWSTR(name.as_ptr().cast_mut()),
                        ..Default::default()
                    };
                    send(list, LVM_INSERTITEMW, 0, (&raw const item) as isize);
                    let label = HSTRING::from(label);
                    item.iSubItem = 1;
                    item.pszText = PWSTR(label.as_ptr().cast_mut());
                    send(list, LVM_SETITEMTEXTW, i, (&raw const item) as isize);
                }
                let edit_y = y + px(194);
                let label = child(hwnd, 0, w!("STATIC"), "登记名称", 0, false)?;
                super::theme::set_font(label, font);
                place(label, pad, edit_y + px(4), px(74), px(22));
                let edit = child(
                    hwnd,
                    EDIT_REGISTRATION_NAME,
                    w!("EDIT"),
                    "",
                    WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32,
                    false,
                )?;
                super::theme::set_font(edit, font);
                place(
                    edit,
                    pad + px(80),
                    edit_y,
                    content_w - 2 * pad - px(80),
                    px(28),
                );
                send(edit, EM_SETLIMITTEXT, 256, 0);
                let flags = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
                let selected = LVITEMW {
                    stateMask: flags,
                    state: flags,
                    ..Default::default()
                };
                send(list, LVM_SETITEMSTATE, 0, (&raw const selected) as isize);
                ("", list, px(184), true)
            }
        };
        super::theme::set_font(control, font);
        if !full {
            let label_hwnd = child(hwnd, 0, w!("STATIC"), label, 0, false)?;
            super::theme::set_font(label_hwnd, font);
            place(label_hwnd, pad, y + px(4), label_w - px(8), px(22));
        }
        let x = if full { pad } else { pad + label_w };
        place(control, x, y, content_w - pad - x, height);
        if matches!(field, Field::Choice(..)) {
            align_combo(control, px(28));
        }
        form.children.push(control);
        y += px(field.height());
    }
    let btn_y = client_h - px(42);
    let btn_w = px(92);
    let btn_h = px(28);
    let ok = child(
        hwnd,
        IDOK.0 as usize,
        w!("BUTTON"),
        "确定",
        WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
        false,
    )?;
    let cancel = child(
        hwnd,
        IDCANCEL.0 as usize,
        w!("BUTTON"),
        "取消",
        WS_TABSTOP.0,
        false,
    )?;
    super::theme::set_font(ok, font);
    super::theme::set_font(cancel, font);
    place(ok, content_w - pad - 2 * btn_w - px(8), btn_y, btn_w, btn_h);
    place(cancel, content_w - pad - btn_w, btn_y, btn_w, btn_h);
    send(hwnd, DM_SETDEFID, IDOK.0 as usize, 0);
    Ok(())
}

pub(super) fn app_directory(id: &str, local: bool) -> Result<std::path::PathBuf> {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
    let kind = if local {
        &FOLDERID_LocalAppData
    } else {
        &FOLDERID_RoamingAppData
    };
    // SAFETY: The returned shell allocation is valid until it is released through COM.
    unsafe {
        let path = SHGetKnownFolderPath(kind, KNOWN_FOLDER_FLAG(0), None)?;
        let directory = if path.is_null() {
            None
        } else {
            use std::os::windows::ffi::OsStringExt;
            Some(std::path::PathBuf::from(std::ffi::OsString::from_wide(
                path.as_wide(),
            )))
        };
        CoTaskMemFree(Some(path.0.cast()));
        Ok(directory.context("应用数据路径不可用")?.join(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_selection_uses_utf16_offsets_and_keeps_the_extension() {
        for (name, folder, expected) in [
            ("report.pdf", false, 6),
            ("report.final.pdf", false, 12),
            ("README", false, 6),
            (".gitignore", false, 10),
            (".env.local", false, 4),
            ("v1.2", true, 4),
            ("文😀件.txt", false, 4),
        ] {
            assert_eq!(rename_stem_utf16_len(name, folder), expected);
        }
    }
}
