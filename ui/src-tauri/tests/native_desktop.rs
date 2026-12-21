use std::{
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject},
        UI::{
            Controls::{SB_GETPARTS, TCM_GETITEMCOUNT, TCM_GETROWCOUNT},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

const WM_TAB_IS_OVERVIEW: u32 = WM_APP + 40;
const WM_TAB_ACTIVATE_OVERVIEW: u32 = WM_APP + 41;
const WM_TAB_OVERVIEW_RECT: u32 = WM_APP + 42;
const WM_INSPECTOR_PAINT_COUNT: u32 = WM_APP + 43;

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "opens the Win32 workspace on an interactive desktop"]
fn native_workspace_keeps_overview_and_opens_multiple_tabs_in_one_window() {
    let process = Process(
        Command::new(env!("CARGO_BIN_EXE_stashfinder-desktop"))
            .arg("--native-ui")
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(6);
    // SAFETY: Only sends value-only messages to the child process's controls.
    unsafe {
        let window = loop {
            let mut after = None;
            let mut found = None;
            while let Ok(hwnd) =
                FindWindowExW(None, after, w!("StashFinderWorkspace"), PCWSTR::null())
            {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid == process.0.id() && IsWindowVisible(hwnd).as_bool() {
                    found = Some(hwnd);
                    break;
                }
                after = Some(hwnd);
            }
            if let Some(hwnd) = found {
                break hwnd;
            }
            assert!(Instant::now() < deadline, "native workspace did not open");
            sleep(Duration::from_millis(40));
        };
        let tabs = wait_for_tab_strip(window);
        let count = || SendMessageW(tabs, TCM_GETITEMCOUNT, None, None).0;
        let command = |id| SendMessageW(window, WM_COMMAND, Some(WPARAM(id)), None);
        let rect = |hwnd| {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).unwrap();
            rect
        };
        let is_overview = || SendMessageW(tabs, WM_TAB_IS_OVERVIEW, None, None).0 == 1;
        assert!(is_overview());

        // Phase 1 checks: modern DPI font (not legacy DEFAULT_GUI_FONT), native multi-part status bar, splitters.
        let list = GetDlgItem(Some(window), 230).expect("main list view");
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(window) as i32;
        let resize = |width, height| {
            SetWindowPos(
                window,
                None,
                0,
                0,
                width * dpi / 96,
                height * dpi / 96,
                SWP_NOMOVE | SWP_NOZORDER,
            )
            .unwrap();
        };
        let fits_list = || assert_eq!(GetWindowLongW(list, GWL_STYLE) as u32 & WS_HSCROLL.0, 0);
        resize(960, 600);
        fits_list();
        let menu = GetMenu(window);
        let library = GetSubMenu(menu, 5);
        for id in [211, 227, 203, 681] {
            assert_ne!(GetMenuState(library, id, MF_BYCOMMAND), u32::MAX);
        }
        let list_font = SendMessageW(list, WM_GETFONT, None, None).0;
        assert_ne!(list_font, 0, "list view should have an explicit font");
        assert_ne!(
            list_font,
            GetStockObject(DEFAULT_GUI_FONT).0 as isize,
            "list view should use modern system DPI font instead of DEFAULT_GUI_FONT"
        );
        let status = FindWindowExW(Some(window), None, w!("msctls_statusbar32"), PCWSTR::null())
            .expect("native Win32 status bar");
        assert!(
            SendMessageW(status, SB_GETPARTS, None, None).0 >= 2,
            "status bar should have at least 2 parts"
        );
        let splitter_tree = GetDlgItem(Some(window), 238).expect("tree splitter");
        let splitter_preview = GetDlgItem(Some(window), 239).expect("preview splitter");
        assert!(IsWindowVisible(splitter_preview).as_bool());
        let inspector = FindWindowExW(
            Some(window),
            None,
            w!("StashFinderInspector"),
            PCWSTR::null(),
        )
        .expect("structured inspector pane");
        assert!(IsWindowVisible(inspector).as_bool());
        let inspector_action = GetDlgItem(Some(window), 2400).expect("inspector action button");
        assert!(IsWindowVisible(inspector_action).as_bool());

        // Silent background polling check: once settled, waiting across multiple tick intervals
        // must not trigger spurious inspector repaints.
        sleep(Duration::from_millis(600));
        let paints_before = SendMessageW(inspector, WM_INSPECTOR_PAINT_COUNT, None, None).0;
        SendMessageW(window, WM_SETTINGCHANGE, None, None);
        SendMessageW(inspector, WM_KEYDOWN, Some(WPARAM(0x24)), None); // Home at the top.
        sleep(Duration::from_millis(2000));
        let paints_after = SendMessageW(inspector, WM_INSPECTOR_PAINT_COUNT, None, None).0;
        assert_eq!(
            paints_before, paints_after,
            "idle background polling triggered unexpected inspector repaints"
        );

        // Phase 2 checks: single-row command bar on Overview.
        let query = GetDlgItem(Some(window), 221).unwrap();
        let register = GetDlgItem(Some(window), 211).unwrap();
        let group = GetDlgItem(Some(window), 237).expect("physical disk grouping control");
        assert!(rect(tabs).bottom <= rect(register).top);
        assert_eq!(rect(group).top, rect(register).top);
        assert!(
            rect(query).top >= rect(register).top && rect(query).bottom <= rect(register).bottom
        );
        assert!(
            GetDlgItem(Some(window), 202).is_err(),
            "tab row has a redundant close button"
        );

        assert_eq!(SendMessageW(group, BM_GETCHECK, None, None).0, 0);
        SendMessageW(group, BM_CLICK, None, None);
        assert_eq!(SendMessageW(group, BM_GETCHECK, None, None).0, 1);
        SendMessageW(group, BM_CLICK, None, None);
        assert_eq!(SendMessageW(group, BM_GETCHECK, None, None).0, 0);
        assert_eq!(count(), 0);
        command(202); // Close at the overview.
        assert_eq!(count(), 0);

        // Resizing task columns can synchronously paint while the previous page still owns rows.
        if SendMessageW(
            list,
            windows::Win32::UI::Controls::LVM_GETITEMCOUNT,
            None,
            None,
        )
        .0 > 0
        {
            SendMessageW(list, WM_KEYDOWN, Some(WPARAM(0x24)), None);
            let file_menu = GetSubMenu(menu, 0);
            SendMessageW(
                window,
                WM_INITMENUPOPUP,
                Some(WPARAM(file_menu.0 as usize)),
                None,
            );
            assert_eq!(GetMenuState(file_menu, 240, MF_BYCOMMAND) & MF_GRAYED.0, 0);
            command(203);
            assert!(IsWindow(Some(window)).as_bool());
            command(202);
        }

        // Browse page: single-row Explorer bar (nav + breadcrumbs + search + filter) + visible tree splitter.
        command(200); // New browse tab.
        assert!(!is_overview());
        assert!(IsWindowVisible(splitter_tree).as_bool());
        let tree = GetDlgItem(Some(window), 233).unwrap();
        assert_ne!(
            SendMessageW(
                tree,
                windows::Win32::UI::Controls::TVM_GETIMAGELIST,
                None,
                None
            )
            .0,
            0
        );
        let back = GetDlgItem(Some(window), 213).unwrap();
        let crumbs = FindWindowExW(
            Some(window),
            None,
            w!("StashFinderBreadcrumbs"),
            PCWSTR::null(),
        )
        .expect("interactive breadcrumbs bar");
        let filter = GetDlgItem(Some(window), 216).unwrap();
        assert_eq!(rect(back).top, rect(crumbs).top);
        assert_eq!(rect(crumbs).top, rect(filter).top);
        assert!(rect(query).top >= rect(crumbs).top && rect(query).bottom <= rect(crumbs).bottom);

        command(201); // New search tab.
        fits_list();
        let quick = GetDlgItem(Some(window), 277).expect("file type dropdown");
        assert!(IsWindowVisible(quick).as_bool());
        let search_menu = GetSubMenu(menu, 3);
        SendMessageW(
            window,
            WM_INITMENUPOPUP,
            Some(WPARAM(search_menu.0 as usize)),
            None,
        );
        let mut entry = [0u16; 80];
        let video = (0..GetMenuItemCount(Some(search_menu)))
            .find_map(|i| {
                let n = GetMenuStringW(search_menu, i as u32, Some(&mut entry), MF_BYPOSITION);
                (String::from_utf16_lossy(&entry[..n as usize])
                    .split('\t')
                    .next()
                    == Some("视频"))
                .then(|| GetMenuItemID(search_menu, i))
            })
            .expect("video filter in Search menu");
        let caption = |hwnd| {
            let mut value = [0u16; 32];
            let n = SendMessageW(
                hwnd,
                WM_GETTEXT,
                Some(WPARAM(value.len())),
                Some(LPARAM(value.as_mut_ptr() as isize)),
            );
            String::from_utf16_lossy(&value[..n.0 as usize])
        };
        SendMessageW(
            query,
            WM_SETTEXT,
            None,
            Some(LPARAM(w!("sample").as_ptr() as isize)),
        );
        assert_eq!(caption(query), "sample");
        command(video as usize);
        assert_eq!(caption(quick), "视频");
        assert_eq!(caption(query), "sample");
        assert_eq!(SendMessageW(status, SB_GETPARTS, None, None).0, 3);
        let mut bounds = RECT::default();
        GetClientRect(status, &mut bounds).unwrap();
        let point = LPARAM(((bounds.bottom / 2) << 16 | (bounds.right - 60 * dpi / 96)) as isize);
        SendMessageW(status, WM_LBUTTONDBLCLK, None, Some(point));
        SendMessageW(status, WM_LBUTTONUP, None, Some(point));
        assert_eq!(caption(quick), "全部");
        assert_eq!(caption(query), "sample");
        assert_eq!(SendMessageW(status, SB_GETPARTS, None, None).0, 2);
        SendMessageW(
            query,
            WM_SETTEXT,
            None,
            Some(LPARAM(w!("").as_ptr() as isize)),
        );
        let scope = GetDlgItem(Some(window), 222).expect("search scope");
        let submit = GetDlgItem(Some(window), 219).unwrap();
        assert!(IsWindowVisible(scope).as_bool());
        assert!(rect(scope).right < rect(query).left);
        assert!(rect(query).right < rect(submit).left);
        assert!(rect(submit).right < rect(quick).left);
        assert!(rect(quick).right < rect(GetDlgItem(Some(window), 216).unwrap()).left);
        assert_eq!(rect(quick).top, rect(submit).top);
        assert_eq!(rect(scope).top, rect(submit).top);
        assert_eq!(rect(scope).bottom, rect(submit).bottom);
        let mut label = [0u16; 32];
        let length = SendMessageW(
            scope,
            WM_GETTEXT,
            Some(WPARAM(label.len())),
            Some(LPARAM(label.as_mut_ptr() as isize)),
        );
        assert_eq!(
            String::from_utf16_lossy(&label[..length.0 as usize]),
            "全局搜索"
        );
        command(201);
        assert_eq!(count(), 3);

        // Tasks page: single-row command bar (pivot filters + partition picker + actions).
        command(203); // Index tasks.
        command(203); // Select the existing tasks tab.
        assert_eq!(count(), 4);
        let history = GetDlgItem(Some(window), 318).expect("task history filter is on the page");
        let task_partition =
            GetDlgItem(Some(window), 319).expect("task partition filter is on the page");
        let task_cancel = GetDlgItem(Some(window), 304).expect("task cancel button");
        assert!(IsWindowVisible(history).as_bool() && IsWindowVisible(task_partition).as_bool());
        assert_eq!(rect(history).top, rect(task_cancel).top);
        assert!((rect(history).top - rect(task_partition).top).abs() <= 4);
        resize(645, 480);
        let more = GetDlgItem(Some(window), 229).unwrap();
        assert!(rect(history).right < rect(task_partition).left);
        assert!(rect(task_partition).right < rect(more).left);
        assert!(!IsWindowVisible(task_cancel).as_bool());
        fits_list();
        resize(960, 600);
        assert!(rect(task_partition).right < rect(task_cancel).left);
        fits_list();
        SendMessageW(history, BM_CLICK, None, None);
        assert_eq!(SendMessageW(history, BM_GETCHECK, None, None).0, 1);
        assert_eq!(GetLastActivePopup(window), window);
        assert!(IsWindowVisible(inspector).as_bool());
        let recent = GetDlgItem(Some(window), 315).unwrap();
        SendMessageW(recent, BM_CLICK, None, None);
        assert_eq!(SendMessageW(recent, BM_GETCHECK, None, None).0, 1);
        PostMessageW(Some(window), WM_COMMAND, WPARAM(313), LPARAM(0)).unwrap();
        let progress = wait_for_owned_dialog(window, 405);
        let refresh = GetDlgItem(Some(progress), 405).unwrap();
        SendMessageW(refresh, BM_CLICK, None, None);
        assert_eq!(GetLastActivePopup(window), progress);
        let log = GetDlgItem(Some(progress), 401).unwrap();
        assert!(IsWindowVisible(log).as_bool());
        if GetWindowTextLengthW(log) == 0 {
            assert_eq!(GetWindowLongW(log, GWL_STYLE) as u32 & WS_VSCROLL.0, 0);
        }
        SendMessageW(
            progress,
            WM_COMMAND,
            Some(WPARAM(IDCANCEL.0 as usize)),
            None,
        );

        command(202);
        assert_eq!(count(), 3);
        // Phase 4: unified multi-page Settings dialog with 7-item left navigation LISTBOX (ID 10).
        PostMessageW(Some(window), WM_COMMAND, WPARAM(204), LPARAM(0)).unwrap();
        let dialog = wait_for_owned_dialog(window, 10);
        let categories = GetDlgItem(Some(dialog), 10).unwrap();
        assert_eq!(SendMessageW(categories, LB_GETCOUNT, None, None).0, 7);
        let theme = GetDlgItem(Some(dialog), 109).expect("theme preference");
        let restore = GetDlgItem(Some(dialog), 99).expect("restore browse tabs preference");
        assert!(IsWindowVisible(restore).as_bool());
        assert_eq!(SendMessageW(restore, BM_GETCHECK, None, None).0, 0);
        SendMessageW(restore, BM_CLICK, None, None);
        assert_eq!(SendMessageW(restore, BM_GETCHECK, None, None).0, 1);
        let reset = GetDlgItem(Some(dialog), 107).expect("restore general defaults");
        assert_eq!(SendMessageW(theme, CB_GETCOUNT, None, None).0, 3);
        assert!(rect(theme).bottom < rect(reset).top);
        for id in [103, 106, 109] {
            let field = rect(GetDlgItem(Some(dialog), id).unwrap());
            assert_eq!(
                field.bottom - field.top,
                rect(reset).bottom - rect(reset).top
            );
        }
        SendMessageW(theme, CB_SETCURSEL, Some(WPARAM(2)), None);
        SendMessageW(reset, BM_CLICK, None, None);
        assert_eq!(SendMessageW(restore, BM_GETCHECK, None, None).0, 0);
        assert_eq!(SendMessageW(theme, CB_GETCURSEL, None, None).0, 0);
        SendMessageW(categories, LB_SETCURSEL, Some(WPARAM(1)), None);
        SendMessageW(
            dialog,
            WM_COMMAND,
            Some(WPARAM(((LBN_SELCHANGE as usize) << 16) | 10)),
            Some(LPARAM(categories.0 as isize)),
        );
        let cat_list = GetDlgItem(Some(dialog), 110).expect("categories list in settings");
        assert!(IsWindowVisible(cat_list).as_bool());
        SendMessageW(categories, LB_SETCURSEL, Some(WPARAM(5)), None);
        SendMessageW(
            dialog,
            WM_COMMAND,
            Some(WPARAM(((LBN_SELCHANGE as usize) << 16) | 10)),
            Some(LPARAM(categories.0 as isize)),
        );
        let control = |id| GetDlgItem(Some(dialog), id).unwrap();
        for id in [150, 151, 157, 158, 159, 162, 163] {
            assert!(
                IsWindowVisible(control(id)).as_bool(),
                "missing cache control {id}"
            );
        }
        assert!(rect(control(157)).bottom <= rect(control(158)).top);
        assert!(rect(control(158)).bottom <= rect(control(159)).top);
        assert!(rect(control(159)).right <= rect(control(162)).left);
        assert!(rect(control(162)).right <= rect(control(163)).left);
        assert!(rect(control(163)).right < rect(dialog).right);
        assert!(rect(control(163)).bottom < rect(control(IDOK.0)).top);
        assert_eq!(
            rect(control(162)).bottom - rect(control(162)).top,
            rect(control(163)).bottom - rect(control(163)).top
        );
        PostMessageW(
            Some(dialog),
            WM_COMMAND,
            WPARAM(IDCANCEL.0 as usize),
            LPARAM(0),
        )
        .unwrap();
        assert_eq!(count(), 3);

        // Phase 4: single-window Filter dialog on Search tab shows file + search controls together.
        command(video as usize);
        PostMessageW(Some(window), WM_COMMAND, WPARAM(216), LPARAM(0)).unwrap();
        let filter_dlg = wait_for_owned_dialog(window, 200);
        let preset = GetDlgItem(Some(filter_dlg), 200).unwrap();
        assert_eq!(caption(preset), "视频");
        let expression = GetDlgItem(Some(filter_dlg), 223).unwrap();
        SendMessageW(
            expression,
            WM_SETTEXT,
            None,
            Some(LPARAM(w!("!sample").as_ptr() as isize)),
        );
        assert_eq!(SendMessageW(preset, CB_GETCURSEL, None, None).0, 0);
        let ext_edit = GetDlgItem(Some(filter_dlg), 204).expect("filter extensions edit");
        let match_combo = GetDlgItem(Some(filter_dlg), 213).expect("search match mode combo");
        assert!(IsWindowVisible(ext_edit).as_bool() && IsWindowVisible(match_combo).as_bool());
        assert!(rect(expression).top > rect(GetDlgItem(Some(filter_dlg), 211).unwrap()).bottom);
        assert!(rect(expression).bottom < rect(match_combo).top);
        let kind = rect(GetDlgItem(Some(filter_dlg), 203).unwrap());
        let ext = rect(ext_edit);
        assert_eq!((kind.top, kind.bottom), (ext.top, ext.bottom));
        PostMessageW(
            Some(filter_dlg),
            WM_COMMAND,
            WPARAM(IDCANCEL.0 as usize),
            LPARAM(0),
        )
        .unwrap();

        // Overflow test: 28 document tabs stay on 1 row while overview stays pinned and reachable.
        for _ in 0..25 {
            command(201);
        }
        assert_eq!(count(), 28);
        assert_eq!(SendMessageW(tabs, TCM_GETROWCOUNT, None, None).0, 1);
        assert_eq!(
            SendMessageW(tabs, WM_TAB_ACTIVATE_OVERVIEW, None, None).0,
            1
        );
        assert!(is_overview());
        command(202);
        assert_eq!(count(), 28);
        let _ = WM_TAB_OVERVIEW_RECT;
    }
}

fn wait_for_owned_dialog(owner: HWND, control_id: i32) -> HWND {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        // SAFETY: The Windows lookup is limited to an owned modal window from the test app.
        let dialog = unsafe { GetLastActivePopup(owner) };
        // SAFETY: The modal belongs to the test process's window.
        let ready = unsafe {
            IsWindowVisible(dialog).as_bool() && GetDlgItem(Some(dialog), control_id).is_ok()
        };
        if dialog != owner && !dialog.is_invalid() && ready {
            return dialog;
        }
        assert!(Instant::now() < deadline, "modal dialog did not open");
        sleep(Duration::from_millis(20));
    }
}
fn wait_for_tab_strip(window: HWND) -> HWND {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        // SAFETY: The window belongs to the already identified test process.
        let tabs = unsafe {
            FindWindowExW(
                Some(window),
                None,
                w!("StashFinderTabStrip"),
                PCWSTR::null(),
            )
        };
        if let Ok(tabs) = tabs {
            return tabs;
        }
        assert!(Instant::now() < deadline, "native workspace has no tabs");
        sleep(Duration::from_millis(20));
    }
}
