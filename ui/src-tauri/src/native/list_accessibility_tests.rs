use super::*;
use std::{thread, time::Instant};
use windows::Win32::{System::Com::*, UI::Accessibility::*};

fn inspect<T: Send + 'static>(
    list: HWND,
    query: impl FnOnce(IUIAutomation, IUIAutomationElement) -> Result<T> + Send + 'static,
) -> Result<(T, Vec<usize>)> {
    let handle = list.0 as usize;
    let worker = thread::spawn(move || {
        // SAFETY: The client runs in its own MTA. The list stays alive until it finishes.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let result = (|| {
                let client: IUIAutomation =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
                let element = client.ElementFromHandle(HWND(handle as *mut _))?;
                query(client, element)
            })();
            CoUninitialize();
            result
        }
    });
    let mut commands = Vec::new();
    // SAFETY: The owner must dispatch UIA's cross-thread calls during the query.
    unsafe {
        let mut msg = MSG::default();
        loop {
            let finished = worker.is_finished();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                // Capture menu commands without ever launching the fixture's files.
                if msg.message == WM_COMMAND && msg.hwnd == GetParent(list)? {
                    commands.push(msg.wParam.0);
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if finished {
                break;
            }
            MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    Ok((worker.join().unwrap()?, commands))
}

fn rows(list: HWND) -> Result<Vec<String>> {
    // SAFETY: All cache requests and elements stay on this client's thread.
    inspect(list, |client, element| unsafe {
        let request = client.CreateCacheRequest()?;
        request.AddProperty(UIA_NamePropertyId)?;
        request.AddProperty(UIA_ControlTypePropertyId)?;
        let all = client.CreateTrueCondition()?;
        let start = Instant::now();
        let children = element.FindAllBuildCache(TreeScope_Children, &all, &request)?;
        let count = children.Length()?;
        eprintln!("retrieved {count} children in {:?}", start.elapsed());
        let mut rows = Vec::new();
        for i in 0..count {
            let item = children.GetElement(i)?;
            if item.CachedControlType()? == UIA_ListItemControlTypeId {
                rows.push(item.CachedName()?.to_string());
            }
        }
        Ok(rows)
    })
    .map(|(rows, _)| rows)
}

#[test]
#[ignore = "uses a real Win32 list and a UI Automation client"]
fn large_search_exposes_visible_rows_without_walking_the_entire_index() -> Result<()> {
    let (_dir, app) = images::search_list_fixture()?;
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Some(app) = DESKTOP.take() {
                app.set_images(0);
                // SAFETY: The test thread owns this window and all clients have exited.
                unsafe {
                    let _ = DestroyWindow(app.hwnd);
                }
            }
        }
    }
    let _cleanup = Cleanup;
    let total = 1_451_341;
    let set_count = |count| {
        if let Page::Search(s) = &mut app.tabs.borrow_mut().active_mut().pane {
            s.total = count;
        }
        app.present(false);
        assert_eq!(send(app.list, LVM_GETITEMCOUNT, 0, 0) as usize, count);
    };
    app.present(true);
    place(app.list, 0, 0, 1000, 460);
    assert_eq!(rows(app.list)?.len(), 40);
    // A client may keep the same element across small and large queries.
    // SAFETY: Change only this fixture's logical count, using the owner message loop.
    let (count, _) = inspect(app.list, |client, list| unsafe {
        let all = client.CreateTrueCondition()?;
        assert!(list.FindAll(TreeScope_Children, &all)?.Length()? >= 40);
        send(list.CurrentNativeWindowHandle()?, LVM_SETITEMCOUNT, 2048, 0);
        let children = list.FindAll(TreeScope_Children, &all)?;
        Ok(children.Length()?)
    })?;
    assert!(
        count > 0 && count < 40,
        "cached UIA client visited {count} children"
    );
    let start = Instant::now();
    set_count(total);
    send(app.list, LVM_ENSUREVISIBLE, total - 1, 0);
    assert!(app.visible_range().1 >= total);
    send(app.list, LVM_ENSUREVISIBLE, 0, 0);
    assert_eq!(app.visible_range().0, 0);
    eprintln!(
        "jump to last and first of {total} rows in {:?}",
        start.elapsed()
    );

    // Exercise a smaller result first so a regression fails without enumerating a million rows.
    set_count(2048);
    for layout in [
        crate::preferences::FileView::Details,
        crate::preferences::FileView::Medium,
    ] {
        app.set_view(layout);
        let names = rows(app.list)?;
        let visible = app.visible_range().1;
        assert_eq!(names[0], "file-0.txt");
        assert!(
            (visible..=visible + 1).contains(&names.len()),
            "{} UIA rows, {visible} visible",
            names.len()
        );
    }

    app.set_view(crate::preferences::FileView::Details);
    set_count(total);
    if let Page::Search(s) = &mut app.tabs.borrow_mut().active_mut().pane {
        let mut hit = s.rows[&0].clone();
        hit.file.name = "last.txt".into();
        s.rows.insert(total - 1, hit);
    }
    assert_eq!(rows(app.list)?[0], "file-0.txt");
    // SAFETY: UIA resolves and selects the last row through its public patterns.
    let ((), commands) = inspect(app.list, move |_, list| unsafe {
        let grid: IUIAutomationGridPattern = list.GetCurrentPatternAs(UIA_GridPatternId)?;
        assert_eq!(grid.CurrentRowCount()?, total as i32);
        assert!(grid.CurrentColumnCount()? >= 2);
        let path = grid.GetItem(0, 1)?;
        assert_eq!(path.CurrentName()?, "test");
        let cell: IUIAutomationGridItemPattern = path.GetCurrentPatternAs(UIA_GridItemPatternId)?;
        assert_eq!((cell.CurrentRow()?, cell.CurrentColumn()?), (0, 1));
        assert!(grid.GetItem(total as i32, 0).is_err());
        let container: IUIAutomationItemContainerPattern =
            list.GetCurrentPatternAs(UIA_ItemContainerPatternId)?;
        let last = container.FindItemByProperty(
            None,
            UIA_PositionInSetPropertyId,
            &(total as i32).into(),
        )?;
        let virtualized: IUIAutomationVirtualizedItemPattern =
            last.GetCurrentPatternAs(UIA_VirtualizedItemPatternId)?;
        virtualized.Realize()?;
        assert_eq!(last.CurrentName()?, "last.txt");
        for id in [UIA_PositionInSetPropertyId, UIA_SizeOfSetPropertyId] {
            assert_eq!(
                i32::try_from(&last.GetCurrentPropertyValue(id)?)?,
                total as i32
            );
        }
        let selection: IUIAutomationSelectionItemPattern =
            last.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
        selection.Select()?;
        assert!(selection.CurrentIsSelected()?.as_bool());
        let selected: IUIAutomationSelectionPattern =
            list.GetCurrentPatternAs(UIA_SelectionPatternId)?;
        assert_eq!(selected.GetCurrentSelection()?.Length()?, 1);
        let invoke: IUIAutomationInvokePattern = last.GetCurrentPatternAs(UIA_InvokePatternId)?;
        invoke.Invoke()?;
        Ok(())
    })?;
    assert_eq!(commands, [files::OPEN]);
    assert_eq!(app.single(), Some(total - 1));
    assert_eq!(rows(app.list)?.last().unwrap(), "last.txt");
    Ok(())
}
