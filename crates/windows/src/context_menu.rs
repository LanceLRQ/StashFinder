use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::ClientToScreen,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            SystemServices::SFGAO_FOLDER,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, Interface, PCSTR, PCWSTR, PSTR},
};

struct Items(Vec<*mut Common::ITEMIDLIST>);
impl Drop for Items {
    fn drop(&mut self) {
        for pidl in &self.0 {
            // SAFETY: The Shell allocated each PIDL and transferred ownership to this collection.
            unsafe {
                ILFree(Some(*pidl));
            }
        }
    }
}
struct Popup(HMENU);
impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: This popup exclusively owns the menu handle created by CreatePopupMenu.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}
struct Handler {
    second: Option<IContextMenu2>,
    third: Option<IContextMenu3>,
}
impl Handler {
    fn forward(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if ![WM_INITMENUPOPUP, WM_DRAWITEM, WM_MEASUREITEM, WM_MENUCHAR].contains(&message) {
            return None;
        }
        // SAFETY: Shell receives only its documented menu messages on the owning GUI STA.
        unsafe {
            if let Some(menu) = &self.third {
                let mut result = LRESULT(0);
                if menu
                    .HandleMenuMsg2(message, wparam, lparam, Some(&mut result))
                    .is_ok()
                {
                    return Some(result);
                }
            }
            if message != WM_MENUCHAR
                && let Some(menu) = &self.second
                && menu.HandleMenuMsg(message, wparam, lparam).is_ok()
            {
                return Some(LRESULT(
                    if message == WM_DRAWITEM || message == WM_MEASUREITEM {
                        1
                    } else {
                        0
                    },
                ));
            }
        }
        None
    }
}
unsafe extern "system" fn menu_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: Subclass owns a pinned Box<Handler> until this procedure is removed on the same thread.
    let handler = unsafe { &*(data as *const Handler) };
    if let Some(result) = handler.forward(message, wparam, lparam) {
        return result;
    }
    // SAFETY: Unhandled messages retain the existing window subclass chain.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}
struct Subclass {
    window: HWND,
    handler: Box<Handler>,
}
impl Drop for Subclass {
    fn drop(&mut self) {
        // SAFETY: Remove before releasing Handler, on the same thread on which it was installed.
        unsafe {
            let _ = RemoveWindowSubclass(
                self.window,
                Some(menu_proc),
                (&*self.handler as *const Handler) as usize,
            );
        }
    }
}

pub const MAX_SHELL_MENU_ITEMS: usize = 256;
const SHELL_CMD_FIRST: u32 = 1000;

pub type AppMenuItem<'a> = (usize, &'a str);

#[derive(Clone, Copy)]
pub struct MenuPoint {
    pub x: i32,
    pub y: i32,
    pub screen_coords: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    Cancelled,
    AppCommand(u32),
    ShellVerb(String),
    ShellInvoked,
}

pub fn normalize_items<'a>(items: &[AppMenuItem<'a>]) -> Result<Vec<AppMenuItem<'a>>> {
    let mut normalized = Vec::new();
    let mut separator = false;
    for &(id, label) in items {
        ensure!(id < SHELL_CMD_FIRST as usize, "应用菜单命令编号超出范围");
        if id == 0 {
            separator = !normalized.is_empty();
        } else {
            if separator {
                normalized.push((0, ""));
                separator = false;
            }
            normalized.push((id, label));
        }
    }
    Ok(normalized)
}

fn validate_count(count: usize) -> Result<()> {
    ensure!(
        (1..=MAX_SHELL_MENU_ITEMS).contains(&count),
        "Windows 菜单只支持 1～{MAX_SHELL_MENU_ITEMS} 项"
    );
    Ok(())
}

impl Items {
    fn from_paths<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Result<Self> {
        let mut items = Self(Vec::new());
        for path in paths {
            ensure!(path.is_absolute(), "Windows 菜单需要当前绝对路径");
            // SAFETY: The path's UTF-16 storage lives through the call.
            let pidl = unsafe { ILCreateFromPathW(&HSTRING::from(path.as_os_str())) };
            ensure!(
                !pidl.is_null(),
                "无法识别 Windows 菜单路径：{}",
                path.display()
            );
            items.0.push(pidl);
        }
        Ok(items)
    }

    fn pointers(&self) -> Vec<*const Common::ITEMIDLIST> {
        self.0.iter().map(|p| p.cast_const()).collect()
    }
}

fn selection_menu(paths: &[PathBuf], owner: HWND) -> Result<IContextMenu> {
    let items = Items::from_paths(paths.iter().map(PathBuf::as_path))?;
    let pointers = items.pointers();
    // SAFETY: The array takes its own PIDLs and the returned COM object retains its selection.
    unsafe {
        let array =
            SHCreateShellItemArrayFromIDLists(&pointers).context("无法创建 Windows 选区")?;
        if let Ok(menu) = array.BindToHandler(None, &BHID_SFUIObject) {
            return Ok(menu);
        }
        let context: IContextMenu = CoCreateInstance(&DefFolderMenu, None, CLSCTX_INPROC_SERVER)?;
        // SFUIObject only guarantees support for siblings. Initialize the default menu with
        // shared file associations, then set the entire original array as its selection.
        let any_folder = array
            .GetAttributes(SIATTRIBFLAGS_OR, SFGAO_FOLDER)?
            .contains(SFGAO_FOLDER);
        let associations: IQueryAssociations =
            if !any_folder && paths.iter().all(|p| p.extension() == paths[0].extension()) {
                array.BindToHandler(None, &BHID_AssociationArray)?
            } else {
                let mut classes = Vec::new();
                if !any_folder {
                    classes.push(ASSOCIATIONELEMENT {
                        ac: ASSOCCLASS_STAR,
                        ..Default::default()
                    });
                } else if array
                    .GetAttributes(SIATTRIBFLAGS_AND, SFGAO_FOLDER)?
                    .contains(SFGAO_FOLDER)
                {
                    classes.push(ASSOCIATIONELEMENT {
                        ac: ASSOCCLASS_FOLDER,
                        ..Default::default()
                    });
                }
                classes.push(ASSOCIATIONELEMENT {
                    ac: ASSOCCLASS_PROGID_STR,
                    pszClass: windows::core::w!("AllFilesystemObjects"),
                    ..Default::default()
                });
                AssocCreateForClasses(&classes)?
            };
        let desktop = SHGetDesktopFolder()?;
        context
            .cast::<IDefaultFolderMenuInitialize>()?
            .Initialize(owner, None, None, &desktop, &[], &associations, 0, None)
            .context("无法初始化跨目录 Windows 菜单")?;
        let selection: IObjectWithSelection = context.cast()?;
        selection
            .SetSelection(&array)
            .context("无法绑定跨目录 Windows 选区")?;
        Ok(context)
    }
}

/// The legacy webview entry point takes logical client coordinates.
pub fn show(paths: &[PathBuf], owner: usize, x: f64, y: f64, scale: f64) -> Result<bool> {
    let point = MenuPoint {
        x: (x * scale).round() as i32,
        y: (y * scale).round() as i32,
        screen_coords: false,
    };
    Ok(matches!(
        show_merged(paths, owner, point, false, &[], &[])?,
        MenuOutcome::ShellInvoked
    ))
}

/// Run on the owner's GUI STA, using paths returned by identity verification.
pub fn show_merged(
    paths: &[PathBuf],
    owner: usize,
    point: MenuPoint,
    extended: bool,
    items: &[AppMenuItem<'_>],
    intercept_verbs: &[&str],
) -> Result<MenuOutcome> {
    validate_count(paths.len())?;
    ensure!(owner != 0, "Windows 菜单缺少所属窗口");
    let _sta = crate::shell::Apartment::new()?;
    let owner = HWND(owner as *mut _);
    track(
        &selection_menu(paths, owner)?,
        owner,
        point,
        extended,
        items,
        intercept_verbs,
    )
}

pub fn show_background(
    path: &Path,
    owner: usize,
    point: MenuPoint,
    extended: bool,
    items: &[AppMenuItem<'_>],
) -> Result<MenuOutcome> {
    ensure!(owner != 0, "Windows 菜单缺少所属窗口");
    let _sta = crate::shell::Apartment::new()?;
    let owner = HWND(owner as *mut _);
    let directory = Items::from_paths([path])?;
    // SAFETY: The verified directory PIDL is retained throughout the menu session.
    unsafe {
        let folder: IShellFolder =
            SHBindToObject(None, directory.0[0], None).context("无法打开 Windows 目录")?;
        let menu = folder
            .CreateViewObject(owner)
            .context("无法获取目录背景菜单")?;
        track(&menu, owner, point, extended, items, &[])
    }
}

fn track(
    context: &IContextMenu,
    owner: HWND,
    position: MenuPoint,
    extended: bool,
    items: &[AppMenuItem<'_>],
    intercept_verbs: &[&str],
) -> Result<MenuOutcome> {
    let items = normalize_items(items)?;
    // SAFETY: All interfaces, menu handles, labels and message handlers live through modal tracking.
    unsafe {
        let handler = Box::new(Handler {
            second: context.cast().ok(),
            third: context.cast().ok(),
        });
        let data = (&*handler as *const Handler) as usize;
        ensure!(
            SetWindowSubclass(owner, Some(menu_proc), data, data).as_bool(),
            "无法建立原生菜单消息处理"
        );
        let _subclass = Subclass {
            window: owner,
            handler,
        };
        let popup = Popup(CreatePopupMenu()?);
        let flags =
            CMF_NORMAL | CMF_EXPLORE | CMF_CANRENAME | if extended { CMF_EXTENDEDVERBS } else { 0 };
        context
            .QueryContextMenu(popup.0, 0, SHELL_CMD_FIRST, 0x7fff, flags)
            .ok()
            .context("无法加载 Windows 菜单")?;
        let shell_count = GetMenuItemCount(Some(popup.0));
        ensure!(
            shell_count > 0 || !items.is_empty(),
            "Windows 未提供可用的菜单命令"
        );
        if !items.is_empty()
            && shell_count > 0
            && GetMenuState(popup.0, 0, MF_BYPOSITION) & MF_SEPARATOR.0 == 0
        {
            InsertMenuW(popup.0, 0, MF_BYPOSITION | MF_SEPARATOR, 0, None)?;
        }
        for (position, (id, label)) in items.into_iter().enumerate() {
            let flags = MF_BYPOSITION | if id == 0 { MF_SEPARATOR } else { MF_STRING };
            InsertMenuW(popup.0, position as u32, flags, id, &HSTRING::from(label))?;
        }
        let mut point = POINT {
            x: position.x,
            y: position.y,
        };
        if !position.screen_coords {
            ensure!(
                ClientToScreen(owner, &mut point).as_bool(),
                "无法定位原生菜单窗口"
            );
        }
        let _ = SetForegroundWindow(owner);
        let command = TrackPopupMenuEx(
            popup.0,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            point.x,
            point.y,
            owner,
            None,
        )
        .0 as u32;
        if command == 0 {
            return Ok(MenuOutcome::Cancelled);
        }
        if command < SHELL_CMD_FIRST {
            return Ok(MenuOutcome::AppCommand(command));
        }
        ensure!(command <= 0x7fff, "原生菜单命令无效");
        let offset = (command - SHELL_CMD_FIRST) as usize;
        let mut buffer = [0u16; 256];
        if !intercept_verbs.is_empty()
            && context
                .GetCommandString(
                    offset,
                    GCS_VERBW,
                    None,
                    PSTR(buffer.as_mut_ptr().cast()),
                    buffer.len() as u32,
                )
                .is_ok()
        {
            let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            let verb = String::from_utf16_lossy(&buffer[..end]).to_ascii_lowercase();
            if intercept_verbs.iter().any(|v| verb.eq_ignore_ascii_case(v)) {
                return Ok(MenuOutcome::ShellVerb(verb));
            }
        }
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: SEE_MASK_UNICODE
                | CMIC_MASK_PTINVOKE
                | if extended { CMIC_MASK_SHIFT_DOWN } else { 0 },
            hwnd: owner,
            lpVerb: PCSTR(offset as *const u8),
            lpVerbW: PCWSTR(offset as *const u16),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: point,
            ..Default::default()
        };
        context
            .InvokeCommand((&info as *const CMINVOKECOMMANDINFOEX).cast())
            .context("Windows 菜单命令执行失败")?;
    }
    Ok(MenuOutcome::ShellInvoked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_commands_stay_out_of_the_shell_range_and_separators_follow_visible_groups() {
        let items = [
            (0, ""),
            (0, ""),
            (1, "a"),
            (0, ""),
            (0, ""),
            (999, "b"),
            (0, ""),
        ];
        assert_eq!(
            normalize_items(&items).unwrap(),
            [(1, "a"), (0, ""), (999, "b")]
        );
        assert!(normalize_items(&[(0, "")]).unwrap().is_empty());
        assert!(normalize_items(&[(1000, "overlap")]).is_err());
    }

    #[test]
    fn selection_limits_apply_before_shell_binding() {
        assert!(validate_count(0).is_err());
        assert!(validate_count(256).is_ok());
        assert!(validate_count(257).is_err());
    }

    #[test]
    fn binds_a_real_cross_directory_selection_without_tracking_a_menu() -> Result<()> {
        let _sta = crate::shell::Apartment::new()?;
        let temp = tempfile::tempdir()?;
        let other = temp.path().join("other");
        std::fs::create_dir(&other)?;
        let paths = [temp.path().join("first.txt"), other.join("second.txt")];
        for path in &paths {
            std::fs::write(path, [])?;
        }
        let folder = other.join("folder");
        std::fs::create_dir(&folder)?;
        let executable = std::env::current_exe()?;
        let volume_root = executable.ancestors().last().unwrap().to_owned();
        for selection in [
            paths.to_vec(),
            vec![paths[0].clone(), folder],
            vec![paths[0].clone(), executable],
            vec![
                std::env::current_exe()?,
                PathBuf::from(std::env::var_os("SystemRoot").context("缺少系统目录")?),
            ],
            vec![volume_root],
        ] {
            let menu = selection_menu(&selection, HWND::default())
                .with_context(|| format!("绑定 {selection:?}"))?;
            // SAFETY: Inspect an undisplayed menu and its retained items without invoking a verb.
            unsafe {
                let popup = Popup(CreatePopupMenu()?);
                menu.QueryContextMenu(
                    popup.0,
                    0,
                    SHELL_CMD_FIRST,
                    0x7fff,
                    CMF_NORMAL | CMF_EXPLORE | CMF_CANRENAME,
                )
                .ok()
                .with_context(|| format!("无法构建菜单 {selection:?}"))?;
                assert!(GetMenuItemCount(Some(popup.0)) > 0);
                if selection.len() == 1 {
                    continue;
                }
                let actual: IShellItemArray =
                    menu.cast::<IObjectWithSelection>()?
                        .GetSelection()
                        .with_context(|| format!("读取所选项目 {selection:?}"))?;
                assert_eq!(actual.GetCount()? as usize, selection.len());
                use std::os::windows::ffi::OsStringExt;
                for (index, expected) in selection.iter().enumerate() {
                    let raw = actual
                        .GetItemAt(index as u32)?
                        .GetDisplayName(SIGDN_FILESYSPATH)?;
                    let display = std::ffi::OsString::from_wide(raw.as_wide());
                    windows::Win32::System::Com::CoTaskMemFree(Some(raw.0.cast()));
                    // The Shell can expand an 8.3 alias in the temporary directory.
                    assert_eq!(
                        Path::new(&display).canonicalize()?,
                        expected.canonicalize()?
                    );
                }
            }
        }
        Ok(())
    }
}
