use super::*;
use crate::file_operations::{self as ops, FileAction, SelectionInput};
use anyhow::{Context, bail};
use stashfinder_core::{
    browse::DirectoryRequest,
    file_operations::{EntryRef, MAX_SELECTED, SelectionOrigin},
    index::{SearchHit, SearchRow},
};

#[derive(Clone)]
pub(super) struct FileRecord {
    pub source: Volume,
    pub row: SearchRow,
    pub reference: EntryRef,
    pub online: bool,
    pub partial: bool,
    pub indexed_at: Option<u64>,
    pub needs_validation: bool,
    pub connection: String,
}
impl FileRecord {
    fn search(result: &SearchHit) -> Self {
        Self {
            source: Volume {
                id: result.partition_id.clone(),
                filesystem: result.filesystem_id.clone(),
                name: result.partition_name.clone(),
            },
            reference: EntryRef {
                partition_id: result.partition_id.clone(),
                filesystem_id: result.filesystem_id.clone(),
                generation: result.generation.to_string(),
                revision: result.revision.to_string(),
                entry: result.file.entry.clone(),
            },
            row: result.file.clone(),
            online: result.connection == "online",
            partial: result.partial,
            indexed_at: result.indexed_at,
            needs_validation: result.needs_validation,
            connection: result.connection.clone(),
        }
    }
}

pub(super) enum Input {
    Ready(SelectionInput),
    Directory {
        input: SelectionInput,
        directory: Box<DirectoryRequest>,
        missing: Vec<usize>,
    },
}

impl Input {
    pub(super) async fn resolve(
        self,
        mut on_row: impl FnMut(usize, &SearchRow),
    ) -> Result<SelectionInput> {
        let Self::Directory {
            mut input,
            directory,
            missing,
        } = self
        else {
            let Self::Ready(input) = self else {
                unreachable!("known selection")
            };
            return Ok(input);
        };
        for [start, end] in spans(&missing) {
            let mut request = *directory.clone();
            request.offset = u32::try_from(start).context("选择超出目录位置范围")?;
            let (_, rows) = files::read_directory(request, end).await?;
            ensure!(rows.len() >= end - start, "选择已变化，请刷新目录");
            for (index, row) in (start..end).zip(rows) {
                on_row(index, &row);
                input.entries.push(row.entry);
            }
        }
        Ok(input)
    }
}

pub(super) fn spans(positions: &[usize]) -> Vec<[usize; 2]> {
    let mut spans: Vec<[usize; 2]> = vec![];
    for &position in positions {
        match spans.last_mut() {
            Some([_, end]) if *end == position => *end += 1,
            _ => spans.push([position, position + 1]),
        }
    }
    spans
}

impl Desktop {
    pub(super) fn record(&self, i: usize) -> Option<FileRecord> {
        let tabs = self.tabs.borrow();
        match &tabs.active().pane {
            Page::Search(search) => search.rows.get(&i).map(FileRecord::search),
            Page::Browse(browse) => {
                let source = browse.location()?.volume.clone();
                let directory = browse.directory.as_ref()?;
                let row = directory.records.get(&i)?.clone();
                let snapshot = self.snapshot.borrow();
                let connection = snapshot
                    .assets
                    .iter()
                    .find(|a| {
                        a.registration.partition_id == source.id
                            && a.registration.filesystem_id == source.filesystem
                    })
                    .map_or("uncertain", |a| {
                        if a.registration.state == "historical" {
                            "historical"
                        } else if snapshot.error.is_some() || a.error.is_some() {
                            "uncertain"
                        } else {
                            a.connection.as_str()
                        }
                    });
                Some(FileRecord {
                    reference: EntryRef {
                        partition_id: source.id.clone(),
                        filesystem_id: source.filesystem.clone(),
                        generation: directory.generation.clone(),
                        revision: directory.revision.clone(),
                        entry: row.entry.clone(),
                    },
                    source,
                    row,
                    online: connection == "online",
                    partial: directory.partial,
                    indexed_at: directory.indexed_at,
                    needs_validation: directory.needs_validation,
                    connection: connection.into(),
                })
            }
            _ => None,
        }
    }
    pub(super) fn destination(&self) -> Option<EntryRef> {
        let tabs = self.tabs.borrow();
        let Page::Browse(b) = &tabs.active().pane else {
            return None;
        };
        let place = b.location()?;
        let d = b.directory.as_ref()?;
        if b.stale || d.partial || tabs.active().pending {
            return None;
        }
        let asset = self.snapshot.borrow();
        if asset.error.is_some()
            || !asset.assets.iter().any(|a| {
                a.connection == "online"
                    && a.error.is_none()
                    && a.registration.partition_id == place.volume.id
                    && a.registration.filesystem_id == place.volume.filesystem
            })
        {
            return None;
        }
        b.directory_reference()
    }
    pub(super) fn input(&self, selection: Selection) -> Result<Input> {
        let tabs = self.tabs.borrow();
        match &tabs.active().pane {
            Page::Search(s) => {
                let id = s.id.context("请先完成搜索")?;
                Ok(Input::Ready(SelectionInput {
                    origin: SelectionOrigin::Search {
                        id,
                        range: matches!(selection, Selection::All)
                            .then(|| [0, s.total.saturating_sub(1)]),
                    },
                    entries: vec![],
                    positions: if let Selection::Positions(rows) = selection {
                        rows
                    } else {
                        vec![]
                    },
                }))
            }
            Page::Browse(b) => {
                let d = b.directory.as_ref().context("请先读取目录")?;
                let all = matches!(selection, Selection::All);
                let mut input = SelectionInput {
                    origin: SelectionOrigin::Directory {
                        all,
                        context: b.directory_reference().context("目录身份不可用")?,
                        filter: if all {
                            b.filter.clone().map(Box::new)
                        } else {
                            None
                        },
                    },
                    entries: vec![],
                    positions: vec![],
                };
                if let Selection::Positions(positions) = selection {
                    let mut missing = Vec::new();
                    for i in positions {
                        if let Some(row) = d.records.get(&i) {
                            input.entries.push(row.entry.clone());
                        } else {
                            missing.push(i);
                        }
                    }
                    if !missing.is_empty() {
                        return Ok(Input::Directory {
                            input,
                            missing,
                            directory: Box::new(
                                files::directory_request(b, true).context("目录状态不可用")?,
                            ),
                        });
                    }
                }
                Ok(Input::Ready(input))
            }
            _ => bail!("当前页没有文件选区"),
        }
    }
    pub(super) fn may_operate(&self, id: usize) -> bool {
        if id == files::PASTE {
            return self.destination().is_some();
        }
        let count = send(self.list, LVM_GETSELECTEDCOUNT, 0, 0).max(0) as usize;
        if count == 0 {
            return false;
        }
        if id == files::PROPERTIES {
            return true;
        }
        if count > MAX_SELECTED {
            return false;
        }
        if matches!(&self.tabs.borrow().active().pane, Page::Browse(b) if b.stale) {
            return matches!(id, files::COPY_NAME | files::COPY_PATH | files::MORE)
                || (id == files::BROWSE_PARENT && count == 1);
        }
        let selected = self.single().and_then(|i| self.record(i));
        if let Some(record) = &selected {
            return match id {
                files::OPEN => record.online || record.row.kind == "folder",
                files::OPEN_WITH => record.online && record.row.kind != "folder",
                files::BROWSE_PARENT | files::COPY_NAME | files::COPY_PATH => true,
                _ => record.online,
            };
        }
        !matches!(
            id,
            files::OPEN | files::OPEN_WITH | files::BROWSE_PARENT | files::LOCATE | files::RENAME
        )
    }
    pub(super) fn file_operation_active(&self) -> bool {
        matches!(
            ops::operation_status(&self.operation).phase.as_str(),
            "preparing" | "validating" | "executing" | "cancelling"
        )
    }
    pub(super) fn operate(&self, command: usize) {
        let home = matches!(self.tabs.borrow().active().pane, Page::Overview);
        if home && command == files::OPEN {
            if let Some(asset) = self.selected_asset() {
                self.new_browse(Some(Location {
                    volume: Volume::from(&asset),
                    parent: None,
                }));
            }
            return;
        }
        if matches!(
            self.tabs.borrow().active().pane,
            Page::Overview | Page::Tasks
        ) || !self.may_operate(command)
        {
            return;
        }
        let owner = self.hwnd.0 as usize;
        let state = self.operation.clone();
        if command == files::PASTE {
            let Some(target) = self.destination() else {
                return;
            };
            self.spawn(
                async move { ops::paste(&state, target, owner).await },
                |app, result| app.operation_done(result, true),
            );
            return;
        }
        let item = self.single().and_then(|i| self.record(i));
        if let Some(item) = &item {
            if command == files::BROWSE_PARENT {
                self.open_browse(
                    Some(Location {
                        volume: item.source.clone(),
                        parent: Some(item.row.parent.clone()),
                    }),
                    Some(item.row.entry.clone()),
                );
                return;
            }
            if command == files::OPEN && item.row.kind == "folder" {
                let place = Location {
                    volume: item.source.clone(),
                    parent: Some(item.row.entry.clone()),
                };
                if matches!(self.tabs.borrow().active().pane, Page::Browse(_)) {
                    self.visit(place);
                } else {
                    self.new_browse(Some(place));
                }
                return;
            }
        }
        if command == files::PROPERTIES
            && (item.as_ref().is_none_or(|r| !r.online)
                || matches!(&self.tabs.borrow().active().pane, Page::Browse(b) if b.stale))
        {
            self.tabs.borrow_mut().active_mut().preview = true;
            self.update_preview();
            self.layout();
            return;
        }
        let selection = match self.input(self.selection()) {
            Ok(input) => input,
            Err(e) => {
                self.status(&format!("无法准备选区：{e:#}"));
                return;
            }
        };
        let records = matches!(command, files::COPY_PATH | files::COPY_NAME);
        let origin = {
            let t = self.tabs.borrow();
            (t.active().id, t.active().epoch)
        };
        self.status("正在核验文件选区…");
        self.spawn(
            async move {
                let input = selection
                    .resolve(|_, _| {})
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                ops::prepare(&state, input, records).await
            },
            move |app, result| {
                let prepared = match result {
                    Ok(p) => p,
                    Err(e) => {
                        app.operation_done(Err(e), false);
                        return;
                    }
                };
                let unchanged = {
                    let t = app.tabs.borrow();
                    (t.active().id, t.active().epoch) == origin
                };
                if !unchanged || ops::operation_status(&app.operation).id != prepared.id {
                    return;
                }
                let mut refresh = false;
                let action = match command {
                    files::OPEN => FileAction::Open,
                    files::OPEN_WITH if prepared.single_file => FileAction::OpenWith,
                    files::LOCATE => FileAction::Locate,
                    files::COPY => FileAction::Copy,
                    files::CUT => FileAction::Cut,
                    files::COPY_NAME => FileAction::CopyName,
                    files::COPY_PATH => FileAction::CopyPath,
                    files::DRAG => FileAction::Drag,
                    files::PROPERTIES => FileAction::Properties,
                    files::RENAME => {
                        let Some(record) = &item else { return };
                        let original = &record.row.name;
                        let Some(mut form) = app.ask(
                            "重命名",
                            &[Field::Rename(
                                "名称",
                                original.clone(),
                                record.row.kind == "folder",
                            )],
                        ) else {
                            return;
                        };
                        let name = form.text();
                        if &name == original {
                            return;
                        }
                        refresh = true;
                        FileAction::Rename(name)
                    }
                    files::RECYCLE | files::DELETE => {
                        let permanent = command == files::DELETE;
                        let title = if permanent {
                            "永久删除"
                        } else {
                            "移入回收站"
                        };
                        let message = format!(
                            "{title} {} 项？\n\n{}",
                            prepared.count,
                            prepared.names.join("\n")
                        );
                        if !confirm(app.hwnd, title, &message) {
                            return;
                        }
                        refresh = true;
                        if permanent {
                            FileAction::Delete
                        } else {
                            FileAction::Recycle
                        }
                    }
                    _ => {
                        app.status("此操作不适用于当前选区");
                        return;
                    }
                };
                let state = app.operation.clone();
                let sender = app.sender.clone();
                app.spawn(
                    ops_run(state, prepared.id, action, owner, sender),
                    move |app, result| app.operation_done(result, refresh),
                );
            },
        );
    }
    fn operation_done(&self, result: Result<String, String>, refresh: bool) {
        match result {
            Ok(value) => {
                if refresh {
                    self.manual_refresh();
                }
                self.status(&value);
            }
            Err(error) => self.status(&format!("文件操作未完成：{error}")),
        }
    }
    pub(super) fn cancel_operation(&self) {
        ops::cancel(&self.operation);
        self.status("正在取消文件操作…");
    }
    pub(super) fn operation_report(&self) {
        modals::open_operation_report_modal(self);
    }
    pub(super) fn guard_close(&self) -> bool {
        if self.exporting.cancel() {
            self.status("正在取消导出…");
            return true;
        }
        if ops::prevent_close(&self.operation) {
            if confirm(
                self.hwnd,
                "文件操作仍在进行",
                "取消当前文件操作？可以在操作结束后退出。",
            ) {
                self.cancel_operation();
            } else {
                ops::keep_open(&self.operation);
            }
            return true;
        }
        false
    }
    pub(super) fn export(&self) {
        let (id, total) = {
            let tabs = self.tabs.borrow();
            let Page::Search(s) = &tabs.active().pane else {
                return;
            };
            let Some(id) = s.id.filter(|_| s.total > 0 && !tabs.active().pending) else {
                drop(tabs);
                self.status("搜索完成并有结果后可以导出");
                return;
            };
            (id, s.total)
        };
        // Reserve the search while the modal loops are processing background notifications.
        let active = match self.exporting.begin() {
            Ok(active) => active,
            Err(error) => {
                self.status(&error);
                return;
            }
        };
        let selection = self.selection();
        let ranges = match selection {
            Selection::Positions(rows) => spans(&rows),
            Selection::All => vec![[0, total]],
            Selection::None => vec![],
        };
        let scope = if ranges.is_empty() {
            vec!["全部结果".into()]
        } else {
            vec!["全部结果".into(), "所选结果".into()]
        };
        let Some(mut fields) = self.ask("导出搜索结果", &[Field::Choice("导出范围", scope, 0)])
        else {
            return;
        };
        let ranges = if fields.choice() == 0 {
            vec![[0, total]]
        } else {
            ranges
        };
        let destination =
            match stashfinder_windows::shell::choose_csv_destination(self.hwnd.0 as usize) {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(e) => {
                    info(self.hwnd, "无法选择导出位置", &format!("{e:#}"));
                    return;
                }
            };
        self.exported_snapshot.set(Some(id));
        let sender = self.sender.clone();
        let hwnd = self.hwnd.0 as usize;
        self.spawn(
            async move {
                let result = crate::search_export::write_csv(
                    &destination,
                    id,
                    total,
                    ranges,
                    &active.cancel,
                    runtime::request,
                    |n, total| {
                        let _ = post(
                            &sender,
                            hwnd,
                            Box::new(move |app| app.status(&format!("正在导出 {n} / {total} 项"))),
                        );
                    },
                )
                .await;
                (active, result)
            },
            move |app, (active, result)| {
                app.exported_snapshot.set(None);
                if !app
                    .tabs
                    .borrow()
                    .items
                    .iter()
                    .any(|tab| matches!(&tab.pane, Page::Search(s) if s.id == Some(id)))
                {
                    app.cancel_snapshot(id);
                }
                if active.cancel.load(std::sync::atomic::Ordering::Acquire) && result.is_err() {
                    app.status("已取消 CSV 导出");
                } else {
                    match result {
                        Ok(count) => app.status(&format!("已导出 {count} 项")),
                        Err(e) => app.status(&format!("无法完成 CSV 导出：{e:#}")),
                    }
                }
            },
        );
    }
    pub(super) fn defer_preview(&self) {
        self.preview_due.set(true);
    }
}

async fn ops_run(
    state: std::sync::Arc<ops::Operations>,
    id: u64,
    action: FileAction,
    owner: usize,
    sender: Sender<Callback>,
) -> Result<String, String> {
    ops::run_prepared(&state, id, action, owner, 1.0, move |job| {
        post(&sender, owner, Box::new(move |_| job()))
    })
    .await
}
fn post(sender: &Sender<Callback>, hwnd: usize, callback: Callback) -> Result<(), String> {
    sender.send(callback).map_err(|e| e.to_string())?;
    // SAFETY: Posts a value-only wakeup for a closure carried by the Rust channel.
    unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), DRAIN, WPARAM(0), LPARAM(0)) }
        .map_err(|e| e.to_string())
}
