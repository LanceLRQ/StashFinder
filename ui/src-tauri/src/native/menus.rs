use super::*;
use crate::file_operations as ops;
use anyhow::Context;
use stashfinder_core::{
    assets::Asset,
    browse::DirectoryRequest,
    file_operations::{EntryRef, MAX_SELECTED},
};
use stashfinder_windows::context_menu::{self, MAX_SHELL_MENU_ITEMS, MenuOutcome, MenuPoint};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};

const VISIT: usize = 278;
const NEW_TAB: usize = 279;
const SEARCH_HERE: usize = 280;
const RECORD_DETAILS: usize = 281;

#[derive(Clone)]
pub(super) struct TreeNode {
    pub place: Location,
    pub reference: Option<EntryRef>,
}

#[derive(Clone, Copy)]
struct Anchor {
    point: POINT,
    extended: bool,
}
impl Anchor {
    fn shell(self) -> MenuPoint {
        MenuPoint {
            x: self.point.x,
            y: self.point.y,
            screen_coords: true,
        }
    }
}

fn record_commands(count: usize, cached_single: bool) -> Vec<context_menu::AppMenuItem<'static>> {
    let mut items = Vec::new();
    if count == 1 && cached_single {
        items.push((files::BROWSE_PARENT, "在新标签页浏览所在目录"));
    }
    if count <= MAX_SELECTED {
        items.extend([
            (files::COPY_NAME, "复制名称"),
            (files::COPY_PATH, "复制路径"),
        ]);
    }
    items.extend([(RECORD_DETAILS, "查看记录详情"), (files::MORE, "更多…")]);
    items
}

struct Request {
    serial: u64,
    tab: TabId,
    epoch: u64,
}
impl Request {
    fn current(&self, app: &Desktop) -> bool {
        let tabs = app.tabs.borrow();
        self.serial == app.menu_request.get()
            && self.tab == tabs.active().id
            && self.epoch == tabs.active().epoch
    }
}

impl Desktop {
    fn start_menu(&self) -> Request {
        let tabs = self.tabs.borrow();
        let serial = self.menu_request.get().wrapping_add(1);
        self.menu_request.set(serial);
        Request {
            serial,
            tab: tabs.active().id,
            epoch: tabs.active().epoch,
        }
    }

    fn menu_anchor(&self, keyboard: bool) -> Result<Anchor> {
        let mut point = POINT::default();
        // SAFETY: The list and all item rectangles use physical coordinates on this GUI thread.
        unsafe {
            if keyboard {
                point = POINT { x: 8, y: 8 };
                if send(self.list, LVM_GETSELECTEDCOUNT, 0, 0) > 0 {
                    let mut row = send(
                        self.list,
                        LVM_GETNEXTITEM,
                        usize::MAX,
                        (LVNI_FOCUSED | LVNI_SELECTED) as isize,
                    );
                    if row < 0 {
                        row = send(
                            self.list,
                            LVM_GETNEXTITEM,
                            usize::MAX,
                            LVNI_SELECTED as isize,
                        );
                    }
                    let mut rect = RECT::default();
                    if row >= 0
                        && send(
                            self.list,
                            LVM_GETITEMRECT,
                            row as usize,
                            (&raw mut rect) as isize,
                        ) != 0
                    {
                        let mut client = RECT::default();
                        GetClientRect(self.list, &mut client)?;
                        point.x = ((rect.left + rect.right) / 2)
                            .clamp(0, client.right.saturating_sub(1).max(0));
                        point.y = ((rect.top + rect.bottom) / 2)
                            .clamp(0, client.bottom.saturating_sub(1).max(0));
                    }
                }
                ensure!(
                    ClientToScreen(self.list, &mut point).as_bool(),
                    "无法定位列表右键菜单"
                );
            } else {
                GetCursorPos(&mut point)?;
            }
            Ok(Anchor {
                point,
                extended: GetKeyState(VK_SHIFT.0 as i32) < 0,
            })
        }
    }

    pub(super) fn files_context(&self, keyboard: bool) {
        let anchor = match self.menu_anchor(keyboard) {
            Ok(anchor) => anchor,
            Err(error) => return self.status(&format!("无法定位菜单：{error:#}")),
        };
        let request = self.start_menu();
        let count = send(self.list, LVM_GETSELECTEDCOUNT, 0, 0) as usize;
        let page_menu = match &self.tabs.borrow().active().pane {
            Page::Overview => Some(library::ASSET_MENU),
            Page::Tasks => Some(library::TASK_MENU),
            _ => None,
        };
        if let Some(items) = page_menu {
            self.context_menu(items, Some(anchor.point));
        } else if count == 0 {
            let node = {
                let tabs = self.tabs.borrow();
                let Page::Browse(b) = &tabs.active().pane else {
                    return;
                };
                b.location().cloned().map(|place| TreeNode {
                    place,
                    reference: if b.stale {
                        None
                    } else {
                        b.directory_reference()
                    },
                })
            };
            if let Some(node) = node {
                self.directory_context(node, true, anchor, request);
            }
        } else {
            self.list_context(count, anchor, request, true);
        }
    }

    pub(super) fn more_context(&self) {
        if let Ok(anchor) = self.menu_anchor(true) {
            self.list_context(
                send(self.list, LVM_GETSELECTEDCOUNT, 0, 0) as usize,
                anchor,
                self.start_menu(),
                false,
            );
        }
    }

    pub(super) fn menu_asset(&self, volume: &Volume) -> Result<Asset> {
        let snapshot = self.snapshot.borrow();
        if let Some(error) = &snapshot.error {
            anyhow::bail!("无法核验分区状态：{error}");
        }
        let asset = snapshot
            .assets
            .iter()
            .find(|a| a.registration.partition_id == volume.id)
            .context("分区登记已变化")?;
        ensure!(
            asset.registration.filesystem_id == volume.filesystem
                && asset.registration.state != "historical",
            "{}：历史记录",
            volume.name
        );
        ensure!(
            asset.connection == "online",
            "{}：{}",
            volume.name,
            files::choice_label(&asset.connection)
        );
        ensure!(
            asset.registration.state == "ready",
            "{}：分区身份待确认",
            volume.name
        );
        if let Some(error) = &asset.error {
            anyhow::bail!("{}：{error}", volume.name);
        }
        Ok(asset.clone())
    }

    fn list_context(&self, count: usize, anchor: Anchor, request: Request, merged: bool) {
        let stale = matches!(&self.tabs.borrow().active().pane, Page::Browse(b) if b.stale);
        let reason = if stale {
            Some("目录快照已过期，请刷新")
        } else if !(1..=MAX_SHELL_MENU_ITEMS).contains(&count) {
            Some("Windows 菜单只支持 1～256 项")
        } else {
            None
        };
        if let Some(reason) = reason {
            self.status(reason);
            if merged {
                self.file_fallback(count, anchor, true, &request);
            }
            return;
        }
        let selection = self.selection();
        let positions = match &selection {
            Selection::All => (0..count).collect(),
            Selection::Positions(rows) => rows.clone(),
            Selection::None => return,
        };
        let mut missing = Vec::new();
        for &index in &positions {
            let Some(row) = self.record(index) else {
                missing.push(index);
                continue;
            };
            let status = match &self.tabs.borrow().active().pane {
                Page::Search(s) if !row.online => s.rows.get(&index).map(|hit| {
                    format!(
                        "{}：{}",
                        hit.partition_name,
                        files::choice_label(&hit.connection)
                    )
                }),
                _ => self.menu_asset(&row.source).err().map(|e| e.to_string()),
            };
            if let Some(reason) = status {
                self.status(&reason);
                if merged {
                    self.file_fallback(count, anchor, true, &request);
                }
                return;
            }
        }
        if merged && !self.preferences.borrow().native_context_menu {
            self.file_fallback(count, anchor, !missing.is_empty(), &request);
            return;
        }
        let search = match &self.tabs.borrow().active().pane {
            Page::Search(s) => s.id,
            _ => None,
        };
        let input = self.input(Selection::Positions(positions));
        let state = self.operation.clone();
        self.status("正在核验文件选区…");
        self.spawn(
            async move {
                let mut directory_rows = Vec::new();
                let mut hits = Vec::new();
                let result = async {
                    let input = input?
                        .resolve(|i, row| {
                            if count == 1 {
                                directory_rows.push((i, row.clone()));
                            }
                        })
                        .await?;
                    if let Some(id) = search {
                        for [start, end] in operations::spans(&missing) {
                            let (_, rows) = files::read_search(id, start..end).await?;
                            ensure!(rows.len() == end - start, "所选搜索记录已变化");
                            hits.extend((start..end).zip(rows));
                        }
                        if let Some((_, hit)) =
                            hits.iter().find(|(_, hit)| hit.connection != "online")
                        {
                            anyhow::bail!(
                                "{}：{}",
                                hit.partition_name,
                                files::choice_label(&hit.connection)
                            );
                        }
                    }
                    ops::prepare_menu(&state, input, count)
                        .await
                        .map_err(anyhow::Error::msg)
                }
                .await;
                (result, directory_rows, hits)
            },
            move |app, (result, mut directory_rows, mut hits)| {
                if !request.current(app) || app.selection() != selection {
                    return;
                }
                if count == 1 {
                    match &mut app.tabs.borrow_mut().active_mut().pane {
                        Page::Browse(b) => {
                            if let Some(d) = b.directory.as_mut()
                                && let Some((i, row)) = directory_rows.pop()
                            {
                                files::add_rows(&mut d.records, i, vec![row], None);
                            }
                        }
                        Page::Search(s) => {
                            if let Some((i, hit)) = hits.pop() {
                                files::add_rows(&mut s.rows, i, vec![hit], None);
                            }
                        }
                        _ => return,
                    }
                }
                let result = result.and_then(|prepared| {
                    let mut items = Vec::new();
                    let mut verbs = Vec::new();
                    if merged && count == 1 {
                        items.extend([
                            (files::BROWSE_PARENT, "在新标签页浏览所在目录"),
                            (files::COPY_PATH, "复制完整路径"),
                        ]);
                        verbs.push("rename");
                        if prepared.single_file {
                            items.push((images::KEEP_THUMBNAIL, "长期保留此缩略图"));
                            items.push((images::REBUILD_THUMBNAIL, "使用 FFmpeg 补建缩略图"));
                        } else {
                            verbs.push("open");
                        }
                        items.push((library::ANALYZE, "分析文件…"));
                    } else if merged {
                        items.extend([
                            (files::COPY_PATH, "复制路径"),
                            (files::COPY_NAME, "复制名称"),
                        ]);
                    }
                    ops::show_native_menu(
                        &app.operation,
                        prepared.id,
                        app.hwnd.0 as usize,
                        anchor.shell(),
                        anchor.extended,
                        &items,
                        &verbs,
                    )
                    .map_err(anyhow::Error::msg)
                });
                if !request.current(app)
                    || (result.as_ref().ok() != Some(&MenuOutcome::ShellInvoked)
                        && app.selection() != selection)
                {
                    return;
                }
                match result {
                    Ok(MenuOutcome::AppCommand(id)) => app.command(id as usize, 0),
                    Ok(MenuOutcome::ShellVerb(v)) if v == "rename" => app.operate(files::RENAME),
                    Ok(MenuOutcome::ShellVerb(v)) if v == "open" => app.operate(files::OPEN),
                    Ok(MenuOutcome::ShellInvoked) => app.shell_invoked(),
                    Ok(_) => app.status("已关闭 Windows 菜单"),
                    Err(error) => {
                        app.status(&format!("无法打开 Windows 菜单：{error:#}"));
                        if merged {
                            app.file_fallback(count, anchor, true, &request);
                        }
                    }
                }
            },
        );
    }

    fn file_fallback(&self, count: usize, anchor: Anchor, records_only: bool, request: &Request) {
        let items = if records_only {
            record_commands(count, self.single().and_then(|i| self.record(i)).is_some())
        } else {
            let visible = files::FILE_MENU
                .iter()
                .copied()
                .filter(|(id, _)| match *id {
                    0 => true,
                    library::ANALYZE => count == 1,
                    _ => self.may_operate(*id),
                })
                .collect::<Vec<_>>();
            let Ok(items) = context_menu::normalize_items(&visible) else {
                return;
            };
            items
        };
        let selection = (count <= MAX_SHELL_MENU_ITEMS).then(|| self.selection());
        let chosen = self.choose_context_menu(&items, Some(anchor.point));
        if !request.current(self)
            || count != send(self.list, LVM_GETSELECTEDCOUNT, 0, 0) as usize
            || selection.is_some_and(|previous| previous != self.selection())
        {
            return;
        }
        match chosen {
            Some(files::MORE) => self.list_context(count, anchor, self.start_menu(), false),
            Some(RECORD_DETAILS) => {
                self.tabs.borrow_mut().active_mut().preview = true;
                self.update_preview();
                self.layout();
            }
            Some(id) => self.command(id, 0),
            None => {}
        }
    }

    fn shell_invoked(&self) {
        self.manual_refresh();
        self.status("已调用 Windows 菜单命令；索引将按实际变化更新");
    }

    pub(super) fn tree_context(&self) {
        let Ok(anchor) = self.menu_anchor(false) else {
            return;
        };
        let mut hit = TVHITTESTINFO {
            pt: anchor.point,
            ..Default::default()
        };
        // SAFETY: The hit test takes a tree-client point and fills an item handle synchronously.
        if !unsafe { ScreenToClient(self.tree, &mut hit.pt) }.as_bool() {
            return;
        }
        send(self.tree, TVM_HITTEST, 0, (&raw mut hit) as isize);
        if hit.hItem.0 == 0 || (hit.flags & TVHT_ONITEM).0 == 0 {
            return;
        }
        let mut item = TVITEMW {
            mask: TVIF_PARAM,
            hItem: hit.hItem,
            ..Default::default()
        };
        if send(self.tree, TVM_GETITEMW, 0, (&raw mut item) as isize) == 0 {
            return;
        }
        let Some(index) = usize::try_from(item.lParam.0)
            .ok()
            .and_then(|n| n.checked_sub(1))
        else {
            return;
        };
        let node = self.tree_locations.borrow().get(index).cloned();
        if let Some(node) = node {
            self.directory_context(node, false, anchor, self.start_menu());
        }
    }

    fn directory_context(
        &self,
        node: TreeNode,
        background: bool,
        anchor: Anchor,
        request: Request,
    ) {
        let mut items = if background {
            vec![(REFRESH, "刷新当前页"), (SEARCH_HERE, "在当前目录搜索")]
        } else {
            vec![
                (VISIT, "在当前标签页浏览"),
                (NEW_TAB, "在新标签页打开"),
                (SEARCH_HERE, "在此目录搜索"),
            ]
        };
        let online = self.menu_asset(&node.place.volume).and_then(|_| {
            ensure!(
                !background || node.reference.is_some(),
                "目录快照过期或目录身份待确认"
            );
            Ok(())
        });
        if online.is_err() || !self.preferences.borrow().native_context_menu {
            if let Err(error) = online {
                self.status(&error.to_string());
            } else {
                if background && self.may_operate(files::PASTE) {
                    items.push((files::PASTE, "粘贴"));
                }
                items.push((library::ANALYZE, "分析文件…"));
            }
            if let Some(id) = self.choose_context_menu(&items, Some(anchor.point))
                && request.current(self)
            {
                self.directory_command(id, node);
            }
            return;
        }
        let mut target = node.clone();
        self.status("正在核验目录身份…");
        self.spawn(
            async move {
                let reference = if let Some(reference) = target.reference.take() {
                    reference
                } else {
                    let volume = &target.place.volume;
                    let (page, _) = files::read_directory(
                        DirectoryRequest {
                            partition_id: volume.id.clone(),
                            filesystem_id: volume.filesystem.clone(),
                            parent: target.place.parent,
                            generation: None,
                            revision: None,
                            offset: 0,
                            folders_only: true,
                            sort: Default::default(),
                            filter: None,
                        },
                        1,
                    )
                    .await?;
                    EntryRef {
                        partition_id: volume.id.clone(),
                        filesystem_id: page.filesystem_id,
                        generation: page.generation,
                        revision: page.revision,
                        entry: page.location,
                    }
                };
                ops::prepare_menu_directory(reference).await
            },
            move |app, result| {
                if !request.current(app) || (background && app.selection() != Selection::None) {
                    return;
                }
                let mut native_items = items.clone();
                native_items.push((library::ANALYZE, "分析文件…"));
                let result = result.and_then(|target| {
                    ops::show_directory_menu(
                        &target,
                        background,
                        app.hwnd.0 as usize,
                        anchor.shell(),
                        anchor.extended,
                        &native_items,
                    )
                });
                if !request.current(app) {
                    return;
                }
                match result {
                    Ok(MenuOutcome::AppCommand(id)) => app.directory_command(id as usize, node),
                    Ok(MenuOutcome::ShellInvoked) => app.shell_invoked(),
                    Ok(_) => app.status("已关闭 Windows 菜单"),
                    Err(e) => {
                        app.status(&format!("无法打开 Windows 目录菜单：{e:#}"));
                        if let Some(id) = app.choose_context_menu(&items, Some(anchor.point))
                            && request.current(app)
                        {
                            app.directory_command(id, node);
                        }
                    }
                }
            },
        );
    }

    fn directory_command(&self, id: usize, node: TreeNode) {
        match id {
            VISIT => self.visit(node.place),
            NEW_TAB => self.new_browse(Some(node.place)),
            SEARCH_HERE => self.new_search(String::new(), Some(node.place)),
            library::ANALYZE => {
                let asset = match self.menu_asset(&node.place.volume) {
                    Ok(asset) => asset,
                    Err(e) => return self.status(&e.to_string()),
                };
                let folder = node.reference.filter(|_| node.place.parent.is_some());
                self.analyze_files(Some(asset), folder);
            }
            _ => self.command(id, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_menu_only_offers_record_actions_and_a_verified_retry() {
        let ids = |n, cached| {
            record_commands(n, cached)
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(2, false),
            [
                files::COPY_NAME,
                files::COPY_PATH,
                RECORD_DETAILS,
                files::MORE
            ]
        );
        assert!(ids(1, true).contains(&files::BROWSE_PARENT));
        assert_eq!(ids(MAX_SELECTED + 1, false), [RECORD_DETAILS, files::MORE]);
    }
}
