use super::*;
use crate::preferences::FileView;
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use stashfinder_core::{
    SEARCH_CATALOG_LOADING,
    browse::{DirectoryPage, DirectoryRequest, DirectorySortField},
    index::{SearchHit, SearchPage, SearchRequest},
    search::SortField,
};
use std::{ops::Range, path::Path};

pub(super) const OPEN: usize = 240;
pub(super) const OPEN_WITH: usize = 241;
pub(super) const BROWSE_PARENT: usize = 242;
pub(super) const LOCATE: usize = 243;
pub(super) const COPY: usize = 244;
pub(super) const CUT: usize = 245;
pub(super) const PASTE: usize = 246;
pub(super) const COPY_NAME: usize = 247;
pub(super) const COPY_PATH: usize = 248;
pub(super) const RENAME: usize = 249;
pub(super) const RECYCLE: usize = 250;
pub(super) const DELETE: usize = 251;
pub(super) const PROPERTIES: usize = 252;
pub(super) const MORE: usize = 253;
pub(super) const SELECT_ALL: usize = 254;
const INVERT: usize = 255;
pub(super) const EXPORT: usize = 256;
pub(super) const DETAILS: usize = 257;
pub(super) const SMALL: usize = 258;
pub(super) const MEDIUM: usize = 259;
pub(super) const LARGE: usize = 260;
pub(super) const COLUMNS: usize = 261;
pub(super) const FIT_COLUMNS: usize = 262;
pub(super) const SORT: usize = 263;
pub(super) const MATCH_CASE: usize = 264;
pub(super) const MATCH_WORD: usize = 265;
pub(super) const MATCH_PATH: usize = 266;
pub(super) const MATCH_REGEX: usize = 267;
pub(super) const BOOKMARK: usize = 268;
pub(super) const BOOKMARKS: usize = 269;
pub(super) const OPEN_BOOKMARK: usize = 270;
pub(super) const PRESETS: usize = 271;
pub(super) const CONTEXT_MENU: usize = 272;
pub(super) const DRAG: usize = 273;
pub(super) const CANCEL_EXPORT: usize = 274;
pub(super) const ONLINE: usize = 275;
pub(super) const HISTORY: usize = 276;
pub(super) const QUICK_FILTER: usize = 277;
pub(super) const OFFLINE: usize = 685;
const CRUMB_FIRST: usize = 500;

pub(super) const EDIT_MENU: &[(usize, &str)] = &[
    (CUT, "剪切\tCtrl+X"),
    (COPY, "复制文件\tCtrl+C"),
    (PASTE, "粘贴\tCtrl+V"),
    (COPY_NAME, "复制名称"),
    (COPY_PATH, "复制路径\tCtrl+Shift+C"),
    (0, ""),
    (SELECT_ALL, "全选\tCtrl+A"),
    (INVERT, "反选"),
    (0, ""),
    (RENAME, "重命名\tF2"),
    (RECYCLE, "删除\tDelete"),
    (DELETE, "永久删除\tShift+Delete"),
];
pub(super) const FILE_MENU: &[(usize, &str)] = &[
    (OPEN, "打开"),
    (OPEN_WITH, "打开方式…"),
    (BROWSE_PARENT, "在新标签页浏览所在目录"),
    (LOCATE, "在资源管理器显示"),
    (0, ""),
    (CUT, "剪切"),
    (COPY, "复制文件"),
    (PASTE, "粘贴"),
    (COPY_NAME, "复制名称"),
    (COPY_PATH, "复制路径"),
    (RENAME, "重命名"),
    (RECYCLE, "删除"),
    (DELETE, "永久删除"),
    (PROPERTIES, "属性"),
    (library::ANALYZE, "分析文件…"),
    (MORE, "更多…"),
];
const FILE_COLUMNS: &[(SortField, &str, i32)] = &[
    (SortField::Name, "名称", 200),
    (SortField::Path, "路径", 234),
    (SortField::Partition, "分区", 164),
    (SortField::Size, "大小", 96),
    (SortField::Type, "类型", 76),
    (SortField::Modified, "修改时间", 144),
    (SortField::Created, "创建时间", 153),
    (SortField::Extension, "扩展名", 83),
    (SortField::Attributes, "属性", 70),
    (SortField::Group, "重复组", 82),
];

#[derive(Serialize, Deserialize)]
struct ColumnSet {
    visible: Vec<usize>,
    widths: Vec<i32>,
    order: Vec<i32>,
}
impl ColumnSet {
    fn new(search: bool) -> Self {
        let visible = if search {
            vec![0, 1, 2, 3, 4, 5]
        } else {
            vec![0, 3, 4, 5]
        };
        let order = (0..visible.len() as i32).collect();
        Self {
            visible,
            order,
            widths: FILE_COLUMNS.iter().map(|(_, _, w)| *w).collect(),
        }
    }
    fn valid(&self) -> bool {
        !self.visible.is_empty()
            && self.widths.len() == FILE_COLUMNS.len()
            && self.visible.iter().all(|i| *i < FILE_COLUMNS.len())
            && self.order.len() == self.visible.len()
            && self
                .order
                .iter()
                .all(|i| (0..self.visible.len() as i32).contains(i))
    }
}
#[derive(Serialize, Deserialize)]
pub(super) struct Columns {
    #[serde(skip)]
    path: std::path::PathBuf,
    browse: ColumnSet,
    search: ColumnSet,
}
impl Columns {
    pub fn load(config: &Path) -> Self {
        let path = config.join("native-columns.json");
        let mut columns = std::fs::read(&path)
            .ok()
            .and_then(|v| serde_json::from_slice::<Self>(&v).ok())
            .filter(|v| v.browse.valid() && v.search.valid())
            .unwrap_or_else(|| Self {
                path: Default::default(),
                browse: ColumnSet::new(false),
                search: ColumnSet::new(true),
            });
        columns.path = path;
        columns
    }
    fn active(&mut self, search: bool) -> &mut ColumnSet {
        if search {
            &mut self.search
        } else {
            &mut self.browse
        }
    }
    fn save(&self) -> Result<()> {
        use std::io::Write;
        let folder = self.path.parent().context("列设置缺少父目录")?;
        std::fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.persist(&self.path)?;
        Ok(())
    }
}

pub(super) struct TreeBranch {
    place: Location,
    first: usize,
    names: Vec<String>,
}

impl TreeBranch {
    fn refresh_references(
        &self,
        nodes: &mut [menus::TreeNode],
        meta: &DirectoryPage,
        rows: &[stashfinder_core::index::SearchRow],
    ) -> bool {
        // A branch's children are appended together in the UI thread's load callback.
        let children = &mut nodes[self.first..self.first + self.names.len()];
        if children.len() != rows.len() {
            return false;
        }
        for ((child, name), row) in children.iter_mut().zip(&self.names).zip(rows) {
            let Some(reference) = &mut child.reference else {
                return false;
            };
            if reference.generation != meta.generation
                || reference.entry != row.entry
                || *name != row.name
            {
                return false;
            }
            reference.revision.clone_from(&meta.revision);
        }
        true
    }
}

impl Desktop {
    pub(super) fn rebuild_tabs(&self) {
        self.sync_tab_strip();
    }
    pub(super) fn restore_browsers(&self) {
        if runtime::deferred() || !self.preferences.borrow().restore_tabs {
            return;
        }
        let path = self.config_path.borrow().with_extension("tabs.json");
        let result = self.tabs.borrow_mut().restore_workspace(
            &path,
            &self.preferences.borrow(),
            self.default_filter(),
        );
        if let Err(error) = result {
            info(self.hwnd, "无法恢复浏览标签", &format!("{error:#}"));
            return;
        }
        self.rebuild_tabs();
        self.present(true);
        self.load_saved_browser();
    }
    fn load_saved_browser(&self) {
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        let Page::Browse(b) = &tab.pane else { return };
        if b.directory.is_some() || tab.pending || !tab.status.is_empty() {
            return;
        }
        let Some(request) = directory_request(b, false) else {
            drop(tabs);
            self.start_directory();
            return;
        };
        tab.pending = true;
        tab.epoch += 1;
        tab.status = "正在恢复浏览位置…".into();
        let (id, epoch) = (tab.id, tab.epoch);
        drop(tabs);
        self.fetch_directory(id, epoch, request, 0..96);
    }
    pub(super) fn reset_panes(&self) -> Result<()> {
        {
            let mut layout = self.layout_prefs.borrow_mut();
            layout.tree_width = theme::DEFAULT_TREE_WIDTH;
            layout.preview_width = theme::DEFAULT_PREVIEW_WIDTH;
            layout.save()?;
        }
        {
            let mut columns = self.columns.borrow_mut();
            columns.browse = ColumnSet::new(false);
            columns.search = ColumnSet::new(true);
            columns.save()?;
        }
        self.save_tab();
        self.present(true);
        Ok(())
    }
    fn save_tab(&self) {
        if self.pending_input.replace(false) {
            self.files_submit(false);
        }
        let positions = self.selection();
        let (top, inset) = match self.grid_metrics() {
            Some((columns, height, offset, _)) => (offset / height * columns, offset % height),
            None => (self.visible_range().0, 0),
        };
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        tab.selected = positions;
        tab.top = top;
        tab.grid_inset = inset;
    }
    pub(super) fn activate(&self, i: usize) {
        {
            let tabs = self.tabs.borrow();
            if i >= tabs.items.len() || i == tabs.active {
                return;
            }
        }
        self.save_tab();
        self.tabs.borrow_mut().active = i;
        self.rebuild_tabs();
        self.present(true);
        self.load_saved_browser();
        if matches!(self.tabs.borrow().active().pane, Page::Search(_)) {
            focus(self.query);
        } else {
            focus(self.list);
        }
    }
    pub(super) fn open_tab(&self, page: Page) {
        self.save_tab();
        self.tabs.borrow_mut().add(page, &self.preferences.borrow());
        self.rebuild_tabs();
        self.present(true);
        self.refresh_current();
    }
    pub(super) fn close_at(&self, index: usize) {
        if self.tabs.borrow().active != index {
            self.save_tab();
        }
        let removed = self.tabs.borrow_mut().close(index);
        if let Some(tab) = removed {
            if let Page::Search(s) = tab.pane {
                for id in s.id.into_iter().chain(s.pending_id) {
                    self.cancel_snapshot(id);
                }
            }
            self.rebuild_tabs();
            self.present(true);
            self.load_saved_browser();
        }
    }
    pub(super) fn cancel_snapshot(&self, id: u64) {
        if self.exported_snapshot.get() != Some(id) {
            self.spawn(runtime::request(Action::SearchCancel { id }), |_, _| {});
        }
    }
    pub(super) fn release_searches(&self) {
        let ids = self
            .tabs
            .borrow()
            .items
            .iter()
            .flat_map(|t| match &t.pane {
                Page::Search(s) => [s.id, s.pending_id],
                _ => [None, None],
            })
            .flatten()
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            self.runtime.block_on(async {
                let _ = tokio::time::timeout(stashfinder_windows::ipc::IO_TIMEOUT, async {
                    for id in ids {
                        if runtime::request(Action::SearchCancel { id }).await.is_err() {
                            break;
                        }
                    }
                })
                .await;
            });
        }
    }
    pub(super) fn sync_browse_breadcrumbs(&self) {
        let segments = {
            let tabs = self.tabs.borrow();
            if let Page::Browse(b) = &tabs.active().pane
                && let Some(place) = b.location()
            {
                let mut list = vec![chrome::CrumbSegment {
                    label: place.volume.name.clone(),
                    command_id: CRUMB_FIRST,
                }];
                if let Some(d) = &b.directory {
                    for (i, ancestor) in d.ancestors.iter().enumerate() {
                        if ancestor.name.is_empty() || ancestor.name == "\\" {
                            continue;
                        }
                        list.push(chrome::CrumbSegment {
                            label: ancestor.name.clone(),
                            command_id: CRUMB_FIRST + i + 1,
                        });
                    }
                }
                list
            } else {
                vec![]
            }
        };
        self.sync_breadcrumbs(segments, "选择已登记分区…".into());
    }
    pub(super) fn new_browse(&self, location: Option<Location>) {
        self.open_browse(location, None);
    }
    pub(super) fn open_browse(&self, location: Option<Location>, reveal: Option<Vec<u8>>) {
        let filter = self.default_filter();
        let mut browse = Browse::at(location, filter);
        browse.reveal = reveal;
        self.open_tab(Page::Browse(Box::new(browse)));
    }
    pub(super) fn new_search(&self, text: String, mut location: Option<Location>) {
        let mut search = Search::new(text, &self.preferences.borrow());
        if let Some(place) = &mut location
            && let Page::Browse(browse) = &self.tabs.borrow().active().pane
            && let Some(directory) = &browse.directory
            && browse
                .location()
                .is_some_and(|p| p.volume.filesystem == place.volume.filesystem)
            && place.parent.as_ref() == Some(&directory.location)
        {
            if directory.ancestors.len() == 1 {
                place.parent = None;
            } else {
                let mut path = place.volume.name.trim_end_matches('\\').to_owned();
                for ancestor in directory.ancestors.iter().skip(1) {
                    path.push('\\');
                    path.push_str(&ancestor.name);
                }
                search.origin_path = Some(path);
            }
        }
        search.select_scope(location.as_ref(), &self.snapshot.borrow());
        let filter = match &self.tabs.borrow().active().pane {
            Page::Browse(browse) if location.is_some() => browse.filter.clone(),
            _ => self.default_filter(),
        };
        search.originating = location;
        if let Some(filter) = filter {
            apply_file_filter(&mut search.request, filter);
        }
        self.open_tab(Page::Search(Box::new(search)));
        focus(self.query);
    }
    pub(super) fn files_submit(&self, explicit: bool) {
        let query = text(self.query);
        let open = {
            let mut tabs = self.tabs.borrow_mut();
            match &mut tabs.active_mut().pane {
                Page::Search(s) => {
                    s.request.text = query.clone();
                    None
                }
                Page::Browse(b) if !query.trim().is_empty() => Some(b.location().cloned()),
                Page::Overview if explicit => Some(None),
                _ => return,
            }
        };
        if let Some(location) = open {
            self.pending_input.set(false);
            self.new_search(query, location);
        } else {
            self.rebuild_tabs();
            self.start_search();
        }
    }
    pub(super) fn change_scope(&self) {
        let (choices, selected) = {
            let tabs = self.tabs.borrow();
            let Page::Search(search) = &tabs.active().pane else {
                return;
            };
            let (mut choices, selected) = search_scopes(search, &self.snapshot.borrow());
            for (label, place) in &mut choices {
                if place.as_ref().is_some_and(|p| p.parent.is_some())
                    && let Some(path) = &search.origin_path
                {
                    label.push('\t');
                    label.push_str(&self.scope_path_label(path));
                }
                *label = label.replace('&', "&&");
            }
            (choices, selected)
        };
        let items = choices
            .iter()
            .enumerate()
            .map(|(i, (label, _))| (i + 1, label.as_str()))
            .collect::<Vec<_>>();
        let Some(id) = self.choose_menu(&items, below_button(self.scope), selected.map(|i| i + 1))
        else {
            return;
        };
        if selected == Some(id - 1) {
            return;
        }
        let (_, scope) = &choices[id - 1];
        let mut tabs = self.tabs.borrow_mut();
        let Page::Search(s) = &mut tabs.active_mut().pane else {
            return;
        };
        s.select_scope(scope.as_ref(), &self.snapshot.borrow());
        drop(tabs);
        self.show_search_scope();
        self.start_search();
    }
    pub(super) fn refresh_current(&self) {
        let kind = {
            let tabs = self.tabs.borrow();
            match tabs.active().pane {
                Page::Overview => 0,
                Page::Browse(_) => 1,
                Page::Search(_) => 2,
                Page::Tasks => 3,
            }
        };
        match kind {
            0 => self.refresh_assets(true),
            1 => self.start_directory(),
            2 => self.start_search(),
            _ => {
                self.refresh_assets(false);
                self.refresh_tasks();
            }
        }
    }
    pub(super) fn manual_refresh(&self) {
        if self.exporting.active() {
            self.status("正在导出搜索结果");
            return;
        }
        let request = match self.tabs.borrow().active().pane {
            Page::Search(_) => 1,
            Page::Browse(_) => 2,
            _ => 0,
        };
        match request {
            1 => self.refresh_search(),
            2 => self.refresh_directory(),
            _ => self.refresh_current(),
        }
    }
    pub(super) fn present(&self, reset: bool) {
        if self.changing.replace(true) {
            return;
        }
        let (count, query, top, layout, status) = {
            let tabs = self.tabs.borrow();
            let tab = tabs.active();
            let (count, query) = match &tab.pane {
                Page::Overview => (self.asset_rows.borrow().len(), None),
                Page::Search(s) => (s.total, Some(s.request.text.clone())),
                Page::Browse(b) => (b.directory.as_ref().map_or(0, |d| d.total), None),
                Page::Tasks => (self.visible_tasks.borrow().len(), None),
            };
            (
                count,
                query,
                tab.top,
                tab.layout.clone(),
                tab.status.clone(),
            )
        };
        if reset {
            self.apply_selection(&Selection::None);
            self.apply_columns();
            self.set_view(layout);
            set_text(self.query, query.as_deref().unwrap_or(""));
            self.update_query_cue();
            self.show_search_scope();
            self.sync_filter();
            self.rebuild_tree();
        }
        self.sync_browse_breadcrumbs();
        if reset {
            self.layout();
        }
        if send(self.list, LVM_GETITEMCOUNT, 0, 0) != count as isize {
            send(
                self.list,
                LVM_SETITEMCOUNT,
                count,
                (LVSICF_NOSCROLL | LVSICF_NOINVALIDATEALL) as isize,
            );
        }
        if count > 0 {
            if reset {
                self.apply_selection(&self.tabs.borrow().active().selected);
                let top = top.min(count - 1);
                if let Some((columns, height, offset, _)) = self.grid_metrics() {
                    // ENSUREVISIBLE only moves the saved row into view, not to its old position.
                    let inset = self.tabs.borrow().active().grid_inset.min(height - 1);
                    let target = top / columns * height + inset;
                    send(self.list, LVM_SCROLL, 0, target as isize - offset as isize);
                } else {
                    send(self.list, LVM_ENSUREVISIBLE, top, 0);
                }
            }
            let (first, end) = self.visible_range();
            if first < count {
                send(
                    self.list,
                    LVM_REDRAWITEMS,
                    first,
                    (end.min(count) - 1) as isize,
                );
            }
        }
        self.set_status_left(&status);
        self.show_empty_message();
        self.changing.set(false);
        self.queue_images();
        self.sync_sort_header();
        self.update_preview();
        self.update_menu();
    }
    /// Silently refreshes list rows, selection, breadcrumbs, and status without rebuilding columns, tree, or layout.
    fn present_in_place(&self, restore_selection: bool, changed: Vec<Range<usize>>) {
        if self.changing.replace(true) {
            return;
        }
        let mut selection_changed = false;
        let (count, top, status) = {
            let tabs = self.tabs.borrow();
            let tab = tabs.active();
            let count = match &tab.pane {
                Page::Overview => self.asset_rows.borrow().len(),
                Page::Search(s) => s.total,
                Page::Browse(b) => b.directory.as_ref().map_or(0, |d| d.total),
                Page::Tasks => self.visible_tasks.borrow().len(),
            };
            (count, tab.top, tab.status.clone())
        };
        self.sync_browse_breadcrumbs();
        if send(self.list, LVM_GETITEMCOUNT, 0, 0) != count as isize {
            send(
                self.list,
                LVM_SETITEMCOUNT,
                count,
                (LVSICF_NOSCROLL | LVSICF_NOINVALIDATEALL) as isize,
            );
        }
        if count > 0 {
            if restore_selection {
                let tabs = self.tabs.borrow();
                let desired = &tabs.active().selected;
                if self.selection() != *desired {
                    selection_changed = true;
                    self.apply_selection(desired);
                }
                drop(tabs);
                let cur_top = self.visible_range().0;
                let target_top = top.min(count - 1);
                if cur_top != target_top {
                    send(self.list, LVM_ENSUREVISIBLE, target_top, 0);
                }
            }
            for range in &changed {
                if range.start < count {
                    send(
                        self.list,
                        LVM_REDRAWITEMS,
                        range.start,
                        (range.end.min(count) - 1) as isize,
                    );
                }
            }
        }
        self.set_status_left(&status);
        self.show_empty_message();
        self.changing.set(false);
        self.queue_images();
        if selection_changed
            || self
                .single()
                .is_none_or(|i| changed.iter().any(|range| range.contains(&i)))
        {
            self.update_preview();
        }
        self.update_menu();
    }
    pub(super) fn show_search_scope(&self) {
        let tabs = self.tabs.borrow();
        let Page::Search(search) = &tabs.active().pane else {
            return;
        };
        let (choices, current) = search_scopes(search, &self.snapshot.borrow());
        let label = current.map_or("分区不可用", |i| choices[i].0.as_str());
        set_text(self.scope, label);
    }
    pub(super) fn change_visibility(&self, cmd: usize) {
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        if cmd == PREVIEW {
            tab.preview = !tab.preview;
        }
        if let Page::Browse(b) = &mut tab.pane {
            if cmd == TREE {
                b.tree = !b.tree;
            }
            if cmd == BREADCRUMBS {
                b.breadcrumbs = !b.breadcrumbs;
            }
        }
        drop(tabs);
        self.layout();
        self.update_preview();
    }

    fn search_mutate(&self, f: impl FnOnce(&mut SearchRequest)) {
        let mut tabs = self.tabs.borrow_mut();
        let Page::Search(s) = &mut tabs.active_mut().pane else {
            return;
        };
        f(&mut s.request);
        drop(tabs);
        self.start_search();
    }
    pub(super) fn file_command(&self, command: usize) {
        use stashfinder_core::search::MatchMode;
        match command {
            MATCH_CASE => {
                self.search_mutate(|r| r.options.case_sensitive = !r.options.case_sensitive)
            }
            MATCH_WORD => self.search_mutate(|r| {
                r.options.mode = if r.options.mode == MatchMode::WholeWord {
                    MatchMode::Contains
                } else {
                    MatchMode::WholeWord
                }
            }),
            MATCH_REGEX => self.search_mutate(|r| {
                r.options.mode = if r.options.mode == MatchMode::Regex {
                    MatchMode::Contains
                } else {
                    MatchMode::Regex
                }
            }),
            MATCH_PATH => self.search_mutate(|r| r.names_only = !r.names_only),
            ONLINE => self.search_mutate(|r| {
                r.options.online_only = !r.options.online_only;
                r.options.offline_only = false;
            }),
            OFFLINE => self.search_mutate(|r| {
                r.options.offline_only = !r.options.offline_only;
                r.options.online_only = false;
            }),
            HISTORY => {
                self.search_mutate(|r| r.options.include_history = !r.options.include_history)
            }
            QUICK_FILTER => self.quick_filter(),
            BOOKMARK => self.save_bookmark(),
            BOOKMARKS => self.bookmarks(true),
            OPEN_BOOKMARK => self.bookmarks(false),
            PRESETS => self.manage_presets(),
            EXPORT => self.export(),
            CANCEL_EXPORT => {
                self.exporting.cancel();
            }
            SELECT_ALL => set_row_state(self.list, usize::MAX, true),
            INVERT => self.invert_selection(),
            DETAILS..=LARGE => {
                let layout = match command {
                    SMALL => FileView::Small,
                    MEDIUM => FileView::Medium,
                    LARGE => FileView::Large,
                    _ => FileView::Details,
                };
                {
                    let mut tabs = self.tabs.borrow_mut();
                    if !matches!(tabs.active().pane, Page::Browse(_) | Page::Search(_)) {
                        return;
                    }
                    tabs.active_mut().layout = layout.clone();
                }
                self.set_view(layout);
                self.update_menu();
            }
            FIT_COLUMNS => self.fit_columns(),
            COLUMNS => self.columns_dialog(),
            SORT => self.sort_dialog(),
            CONTEXT_MENU => self.files_context(true),
            MORE => self.more_context(),
            i if i >= CRUMB_FIRST => {
                let place = {
                    let tabs = self.tabs.borrow();
                    let Page::Browse(b) = &tabs.active().pane else {
                        return;
                    };
                    let Some(place) = b.location() else {
                        return;
                    };
                    let id = i - CRUMB_FIRST;
                    let parent = if id == 0 {
                        None
                    } else {
                        let Some(a) = b.directory.as_ref().and_then(|d| d.ancestors.get(id - 1))
                        else {
                            return;
                        };
                        Some(a.entry.clone())
                    };
                    Location {
                        volume: place.volume.clone(),
                        parent,
                    }
                };
                self.visit(place);
            }
            OPEN..=MORE | DRAG => self.operate(command),
            _ => {}
        }
    }
    pub(super) fn apply_columns(&self) {
        while send(self.list, LVM_DELETECOLUMN, 0, 0) != 0 {}
        let tabs = self.tabs.borrow();
        let column_sets = self.columns.borrow();
        let file_columns = match &tabs.active().pane {
            Page::Browse(_) => Some(&column_sets.browse),
            Page::Search(_) => Some(&column_sets.search),
            _ => None,
        };
        if let Some(columns) = file_columns {
            for (i, &field) in columns.visible.iter().enumerate() {
                self.add_column(i, FILE_COLUMNS[field].1, columns.widths[field]);
            }
            send(
                self.list,
                LVM_SETCOLUMNORDERARRAY,
                columns.order.len(),
                columns.order.as_ptr() as isize,
            );
            self.sync_sort_header();
            return;
        }
        let columns = if matches!(tabs.active().pane, Page::Tasks) {
            library::TASK_COLUMNS
        } else {
            library::ASSET_COLUMNS
        };
        for (i, &(title, width)) in columns.iter().enumerate() {
            self.add_column(i, title, width);
        }
    }
    pub(super) fn fit_summary_columns(&self, tasks: bool, width: i32) {
        let dpi = self.theme.borrow().dpi;
        let px = |n| theme::scale_px(n, dpi);
        // Reserve room for the vertical scroll bar before the virtual list gets its items.
        // SAFETY: This metric query uses the workspace DPI and takes no pointers.
        let available = width - unsafe { GetSystemMetricsForDpi(SM_CXVSCROLL, dpi) };
        let columns = if tasks {
            library::TASK_COLUMNS
        } else {
            library::ASSET_COLUMNS
        };
        let compact = available
            < px(90)
                + columns[1..]
                    .iter()
                    .map(|(_, width)| px(*width))
                    .sum::<i32>();
        let second = if compact { px(88) } else { px(columns[1].1) };
        let third = if compact { px(108) } else { px(columns[2].1) };
        let last = if compact { 0 } else { px(columns[3].1) };
        let first = (available - second - third - last).clamp(px(64), px(360));
        for (i, width) in [first, second, third, last].into_iter().enumerate() {
            if send(self.list, LVM_GETCOLUMNWIDTH, i, 0) != width as isize {
                send(self.list, LVM_SETCOLUMNWIDTH, i, width as isize);
            }
        }
    }
    fn add_column(&self, i: usize, title: &str, width: i32) {
        let label = HSTRING::from(title);
        let column = LVCOLUMNW {
            mask: LVCF_TEXT | LVCF_WIDTH,
            pszText: PWSTR(label.as_ptr().cast_mut()),
            cx: theme::scale_px(width, self.theme.borrow().dpi),
            ..Default::default()
        };
        send(
            self.list,
            LVM_INSERTCOLUMNW,
            i,
            (&raw const column) as isize,
        );
    }
    pub(super) fn set_view(&self, layout: FileView) {
        let file = matches!(
            self.tabs.borrow().active().pane,
            Page::Browse(_) | Page::Search(_)
        );
        let size = if file {
            match layout {
                FileView::Details => 0,
                FileView::Small => 48,
                FileView::Medium => 96,
                FileView::Large => 160,
            }
        } else {
            0
        };
        self.set_images(if file && size == 0 { 18 } else { size });
        if size == 0 {
            send(self.list, LVM_SETVIEW, LV_VIEW_DETAILS as usize, 0);
        } else {
            send(self.list, LVM_SETVIEW, LV_VIEW_ICON as usize, 0);
            let dpi = self.theme.borrow().dpi;
            let width = theme::scale_px(size + 42, dpi);
            let height = theme::scale_px(size + 32, dpi);
            send(
                self.list,
                LVM_SETICONSPACING,
                0,
                ((height << 16) | width) as isize,
            );
        }
    }
    fn file_page(&self) -> Option<bool> {
        match self.tabs.borrow().active().pane {
            Page::Browse(_) => Some(false),
            Page::Search(_) => Some(true),
            _ => None,
        }
    }
    fn fit_columns(&self) {
        if let Some(search) = self.file_page() {
            let count = self.columns.borrow_mut().active(search).visible.len();
            for i in 0..count {
                send(
                    self.list,
                    LVM_SETCOLUMNWIDTH,
                    i,
                    LVSCW_AUTOSIZE_USEHEADER as isize,
                );
            }
            self.remember_columns();
        }
    }
    fn remember_columns(&self) {
        if self.changing.get() {
            return;
        }
        let Some(search) = self.file_page() else {
            return;
        };
        let mut columns = self.columns.borrow_mut();
        let data = columns.active(search);
        for (i, &field) in data.visible.iter().enumerate() {
            let physical = send(self.list, LVM_GETCOLUMNWIDTH, i, 0) as i32;
            data.widths[field] = theme::unscale_px(physical, self.theme.borrow().dpi).max(24);
        }
        send(
            self.list,
            LVM_GETCOLUMNORDERARRAY,
            data.visible.len(),
            data.order.as_mut_ptr() as isize,
        );
        let saved = columns.save();
        drop(columns);
        if let Err(e) = saved {
            self.status(&format!("无法保存列布局：{e:#}"));
        }
    }
    fn columns_dialog(&self) {
        let Some(search) = self.file_page() else {
            return;
        };
        let fields = {
            let mut sets = self.columns.borrow_mut();
            let data = sets.active(search);
            FILE_COLUMNS
                .iter()
                .enumerate()
                .filter(|(i, _)| search || ![2, 9].contains(i))
                .map(|(i, (_, title, _))| (i, Field::Check(title, data.visible.contains(&i))))
                .collect::<Vec<_>>()
        };
        if let Some(mut values) = self.ask(
            "选择列",
            &fields.iter().map(|(_, f)| f.clone()).collect::<Vec<_>>(),
        ) {
            let mut columns = self.columns.borrow_mut();
            let column = columns.active(search);
            column.visible = fields
                .into_iter()
                .filter_map(|(i, _)| (values.check() || i == 0).then_some(i))
                .collect();
            column.order = (0..column.visible.len() as i32).collect();
            let result = columns.save();
            drop(columns);
            self.present(true);
            if let Err(e) = result {
                self.status(&format!("无法保存列布局：{e:#}"));
            }
        }
    }
    fn sort_dialog(&self) {
        let Some(search) = self.file_page() else {
            return;
        };
        let fields = FILE_COLUMNS
            .iter()
            .filter(|(f, _, _)| search || !matches!(f, SortField::Partition | SortField::Group))
            .collect::<Vec<_>>();
        let (sort, descending) = self.sort_state();
        let selected = fields.iter().position(|(f, _, _)| *f == sort).unwrap_or(0);
        if let Some(mut values) = self.ask(
            "排序",
            &[
                Field::Choice(
                    "排序依据",
                    fields.iter().map(|(_, s, _)| (*s).into()).collect(),
                    selected,
                ),
                Field::Check("降序", descending),
            ],
        ) && let Some(&(field, _, _)) = fields.get(values.choice())
        {
            self.sort_by(*field, values.check());
        }
    }
    fn sort_state(&self) -> (SortField, bool) {
        match &self.tabs.borrow().active().pane {
            Page::Search(s) => (s.request.options.sort, s.request.options.descending),
            Page::Browse(b) => (
                FILE_COLUMNS
                    .iter()
                    .map(|(f, _, _)| *f)
                    .find(|f| {
                        directory_sort(*f) as u8 == b.sort.field as u8
                            && !matches!(f, SortField::Group | SortField::Partition)
                    })
                    .unwrap_or_default(),
                b.sort.descending,
            ),
            _ => (SortField::Name, false),
        }
    }
    fn sort_column(&self, index: usize) {
        let Some(search) = self.file_page() else {
            return;
        };
        let field = self
            .columns
            .borrow_mut()
            .active(search)
            .visible
            .get(index)
            .map(|i| FILE_COLUMNS[*i].0);
        if let Some(field) = field {
            let (previous, desc) = self.sort_state();
            self.sort_by(field, previous == field && !desc);
        }
    }
    fn sync_sort_header(&self) {
        let Some(search) = self.file_page() else {
            return;
        };
        let header = HWND(send(self.list, LVM_GETHEADER, 0, 0) as *mut _);
        let sets = self.columns.borrow();
        let columns = if search { &sets.search } else { &sets.browse };
        let (sort, descending) = self.sort_state();
        for (index, &field) in columns.visible.iter().enumerate() {
            let mut item = HDITEMW {
                mask: HDI_FORMAT,
                ..Default::default()
            };
            if send(header, HDM_GETITEMW, index, (&raw mut item) as isize) == 0 {
                continue;
            }
            let old = item.fmt;
            item.fmt.0 &= !(HDF_SORTUP.0 | HDF_SORTDOWN.0);
            if FILE_COLUMNS[field].0 == sort {
                item.fmt.0 |= if descending {
                    HDF_SORTDOWN.0
                } else {
                    HDF_SORTUP.0
                };
            }
            if old != item.fmt {
                send(header, HDM_SETITEMW, index, (&raw const item) as isize);
            }
        }
    }
    fn header_menu(&self, search: bool) {
        let visible = self.columns.borrow_mut().active(search).visible.clone();
        // SAFETY: The popup owns copies of the labels and is destroyed after tracking returns.
        let command = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (i, (_, title, _)) in FILE_COLUMNS.iter().enumerate() {
                if !search && [2, 9].contains(&i) {
                    continue;
                }
                let mut flags = MF_STRING;
                if visible.contains(&i) {
                    flags |= MF_CHECKED;
                }
                if i == 0 {
                    flags |= MF_GRAYED;
                }
                let _ = AppendMenuW(menu, flags, i + 1, &HSTRING::from(*title));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, FIT_COLUMNS, w!("自动调整所有列宽"));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                None,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            cmd.0 as usize
        };
        if command == FIT_COLUMNS {
            self.fit_columns();
        } else if (2..=FILE_COLUMNS.len()).contains(&command) {
            let field = command - 1;
            let mut sets = self.columns.borrow_mut();
            let columns = sets.active(search);
            if let Some(index) = columns.visible.iter().position(|&i| i == field) {
                columns.visible.remove(index);
                columns.order.retain(|&i| i != index as i32);
                for i in &mut columns.order {
                    if *i > index as i32 {
                        *i -= 1;
                    }
                }
            } else {
                columns.order.push(columns.visible.len() as i32);
                columns.visible.push(field);
            }
            let result = sets.save();
            drop(sets);
            self.apply_columns();
            self.present(false);
            if let Err(e) = result {
                self.status(&format!("无法保存列布局：{e:#}"));
            }
        }
    }
    fn sort_by(&self, field: SortField, descending: bool) {
        let mut tabs = self.tabs.borrow_mut();
        match &mut tabs.active_mut().pane {
            Page::Browse(b) => {
                b.sort.field = directory_sort(field);
                b.sort.descending = descending;
            }
            Page::Search(s) => {
                s.request.options.sort = field;
                s.request.options.descending = descending;
            }
            _ => return,
        }
        drop(tabs);
        self.sync_sort_header();
        self.refresh_current();
    }

    pub(super) fn selection(&self) -> Selection {
        let total = send(self.list, LVM_GETITEMCOUNT, 0, 0).max(0) as usize;
        let selected = send(self.list, LVM_GETSELECTEDCOUNT, 0, 0).max(0) as usize;
        if selected == 0 {
            return Selection::None;
        }
        if total == selected && selected > 1 {
            return Selection::All;
        }
        let mut positions = Vec::with_capacity(selected);
        let mut index = usize::MAX;
        loop {
            let found = send(self.list, LVM_GETNEXTITEM, index, LVNI_SELECTED as isize);
            if found < 0 {
                break;
            }
            index = found as usize;
            positions.push(index);
        }
        Selection::Positions(positions)
    }
    pub(super) fn single(&self) -> Option<usize> {
        if send(self.list, LVM_GETSELECTEDCOUNT, 0, 0) != 1 {
            return None;
        }
        usize::try_from(send(
            self.list,
            LVM_GETNEXTITEM,
            usize::MAX,
            LVNI_SELECTED as isize,
        ))
        .ok()
    }
    pub(super) fn apply_selection(&self, selection: &Selection) {
        set_row_state(self.list, usize::MAX, matches!(selection, Selection::All));
        if let Selection::Positions(positions) = selection {
            for &index in positions {
                set_row_state(self.list, index, true);
            }
        }
    }
    fn invert_selection(&self) {
        match self.selection() {
            Selection::None => set_row_state(self.list, usize::MAX, true),
            Selection::All => set_row_state(self.list, usize::MAX, false),
            Selection::Positions(positions) => {
                set_row_state(self.list, usize::MAX, true);
                for index in positions {
                    set_row_state(self.list, index, false);
                }
            }
        }
        self.update_preview();
    }

    pub(super) fn files_notify(&self, hdr: &NMHDR, l: LPARAM) -> Option<isize> {
        if hdr.hwndFrom == self.tree {
            return self.tree_notify(hdr, l);
        }
        if hdr.hwndFrom != self.list {
            if hdr.code == NM_RCLICK
                && hdr.hwndFrom.0 as isize == send(self.list, LVM_GETHEADER, 0, 0)
                && let Some(search) = self.file_page()
            {
                self.header_menu(search);
                return Some(1);
            }
            if hdr.hwndFrom.0 as isize == send(self.list, LVM_GETHEADER, 0, 0)
                && [HDN_ENDTRACKW, HDN_ENDDRAG].contains(&hdr.code)
            {
                // The header commits its new order after returning from the notification.
                let _ = self.sender.send(Box::new(|app| app.remember_columns()));
                // SAFETY: A scalar wakeup follows the queued callback.
                let _ = unsafe { PostMessageW(Some(self.hwnd), DRAIN, WPARAM(0), LPARAM(0)) };
            }
            return None;
        }
        // SAFETY: The Win32 notification is interpreted only after matching its control and code.
        unsafe {
            match hdr.code {
                LVN_GETDISPINFOW => {
                    let item = &mut (*(l.0 as *mut NMLVDISPINFOW)).item;
                    let row = item.iItem.max(0) as usize;
                    if item.mask.contains(LVIF_TEXT)
                        && !item.pszText.is_null()
                        && item.cchTextMax > 0
                    {
                        let text = self.list_cell(row, item.iSubItem.max(0) as usize);
                        for (index, unit) in text
                            .encode_utf16()
                            .take(item.cchTextMax as usize - 1)
                            .chain(std::iter::once(0))
                            .enumerate()
                        {
                            item.pszText.0.add(index).write_unaligned(unit);
                        }
                    }
                    if item.mask.contains(LVIF_IMAGE) {
                        item.iImage = self.row_image(row);
                        if item.iImage == 0 {
                            self.queue_images();
                        }
                    }
                }
                LVN_COLUMNCLICK if !self.changing.get() => {
                    self.sort_column((*(l.0 as *const NMLISTVIEW)).iSubItem.max(0) as usize);
                }
                LVN_ITEMCHANGED | LVN_ODSTATECHANGED if !self.changing.get() => {
                    self.defer_preview()
                }
                LVN_ODCACHEHINT => self.queue_images(),
                LVN_BEGINDRAG => self.operate(DRAG),
                NM_DBLCLK => self.operate(OPEN),
                NM_RCLICK => {
                    if matches!(
                        self.tabs.borrow().active().pane,
                        Page::Browse(_) | Page::Search(_)
                    ) {
                        let mut hit = LVHITTESTINFO {
                            pt: (*(l.0 as *const NMITEMACTIVATE)).ptAction,
                            ..Default::default()
                        };
                        let index = send(self.list, LVM_SUBITEMHITTEST, 0, (&raw mut hit) as isize);
                        if index < 0 {
                            set_row_state(self.list, usize::MAX, false);
                        } else if send(
                            self.list,
                            LVM_GETITEMSTATE,
                            index as usize,
                            LVIS_SELECTED.0 as isize,
                        ) == 0
                        {
                            set_row_state(self.list, usize::MAX, false);
                            set_row_state(self.list, index as usize, true);
                        }
                    }
                    self.files_context(false);
                }
                NM_CUSTOMDRAW => return self.list_custom_draw(l),
                _ => return None,
            }
        }
        Some(0)
    }
    fn list_cell(&self, row: usize, column: usize) -> String {
        let tabs = self.tabs.borrow();
        match &tabs.active().pane {
            Page::Overview => self.asset_cell(row, column),
            Page::Tasks => self.task_cell(row, column),
            Page::Browse(b) => {
                let cols = self.columns.borrow();
                b.directory
                    .as_ref()
                    .and_then(|d| d.records.get(&row))
                    .map_or_else(
                        || "…".into(),
                        |r| cell(r, cols.browse.visible.get(column).copied(), None),
                    )
            }
            Page::Search(s) => {
                let cols = self.columns.borrow();
                s.rows.get(&row).map_or_else(
                    || "…".into(),
                    |r| cell(&r.file, cols.search.visible.get(column).copied(), Some(r)),
                )
            }
        }
    }

    pub(super) fn files_tick(&self) {
        let (top, end) = self.visible_range();
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        if tab.pending {
            return;
        }
        if tab.index_dirty
            && !self.exporting.active()
            && !self.file_operation_active()
            && send(self.list, LVM_GETSELECTEDCOUNT, 0, 0) <= 1
        {
            tab.index_dirty = false;
            let query = matches!(tab.pane, Page::Search(_));
            drop(tabs);
            if query {
                self.refresh_search();
            } else {
                self.refresh_directory();
            }
            return;
        }
        let range = top.saturating_sub(12)..end.max(top + 96).saturating_add(12);
        let id = tab.id;
        let epoch = tab.epoch;
        match &tab.pane {
            Page::Search(s) => {
                let Some(snapshot) = s.id else {
                    return;
                };
                let range = range.start..range.end.min(s.total);
                if range.clone().all(|i| s.rows.contains_key(&i)) {
                    return;
                }
                tab.pending = true;
                drop(tabs);
                self.fetch_search(id, epoch, snapshot, range);
            }
            Page::Browse(b) => {
                if b.stale {
                    return;
                }
                let Some(directory) = &b.directory else {
                    return;
                };
                let range = range.start..range.end.min(directory.total);
                if range.clone().all(|i| directory.records.contains_key(&i)) {
                    return;
                }
                let Some(mut request) = directory_request(b, true) else {
                    return;
                };
                request.offset = range.start as u32;
                tab.pending = true;
                drop(tabs);
                self.fetch_directory(id, epoch, request, range);
            }
            _ => {}
        }
    }

    fn start_search(&self) {
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        let Page::Search(search) = &mut tab.pane else {
            return;
        };
        dialogs::bind_macros(
            &self.preferences.borrow(),
            &search.request.text,
            &mut search.request.options,
        );
        let mut request = search.request.clone();
        request.replaces = search.pending_id.take();
        tab.epoch += 1;
        tab.index_dirty = false;
        let (id, epoch) = (tab.id, tab.epoch);
        tab.pending = true;
        tab.status = "正在搜索…".into();
        drop(tabs);
        self.set_status_left("正在搜索…");
        self.show_empty_message();
        self.spawn(start_query(request), move |app, started| {
            let mut tabs = app.tabs.borrow_mut();
            let active = tabs.active().id == id;
            let Some(tab) = tabs.get(id).filter(|t| t.epoch == epoch) else {
                drop(tabs);
                if let Ok(id) = started {
                    app.spawn(runtime::request(Action::SearchCancel { id }), |_, _| {});
                }
                return;
            };
            let Page::Search(s) = &mut tab.pane else {
                return;
            };
            match started {
                Ok(snapshot) => {
                    s.pending_id = Some(snapshot);
                    drop(tabs);
                    app.fetch_search(id, epoch, snapshot, 0..96);
                }
                Err(error) => {
                    tab.pending = false;
                    if let Some(previous) = s.id.take() {
                        app.cancel_snapshot(previous);
                    }
                    s.total = 0;
                    s.rows.clear();
                    tab.status = format!("无法完成搜索：{error:#}");
                    drop(tabs);
                    if active {
                        app.present(false);
                    }
                }
            }
        });
    }

    fn refresh_search(&self) {
        let selected = self.single();
        let (top, end) = self.visible_range();
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        if tab.pending {
            return;
        }
        let Page::Search(search) = &tab.pane else {
            return;
        };
        let Some(previous) = search.id else {
            drop(tabs);
            self.start_search();
            return;
        };
        let request = search.request.clone();
        let id = tab.id;
        tab.epoch += 1;
        let epoch = tab.epoch;
        tab.pending = true;
        tab.index_dirty = false;
        drop(tabs);
        self.spawn(
            async move {
                let snapshot = start_query(request).await?;
                let fresh = async {
                    let page_size = (end - top).max(96) + 24;
                    let (meta, first) = read_search(snapshot, 0..page_size).await?;
                    let selected = if let Some(offset) = selected {
                        match runtime::request(Action::SearchReselect {
                            id: snapshot,
                            previous,
                            offset,
                        })
                        .await
                        {
                            Ok(Response::SearchPosition(index)) => index,
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let offset = refresh_page_start(top, page_size, meta.total);
                    let end = offset + page_size;
                    let rows = if offset == 0 || meta.total == 0 {
                        first
                    } else {
                        read_search(snapshot, offset..end).await?.1
                    };
                    let focus = if let Some(i) = selected
                        && !(offset..offset + rows.len()).contains(&i)
                    {
                        read_search(snapshot, i..i + 1)
                            .await?
                            .1
                            .pop()
                            .map(|row| (i, row))
                    } else {
                        None
                    };
                    Ok::<_, anyhow::Error>((snapshot, meta, offset, rows, selected, focus))
                }
                .await;
                if fresh.is_err() {
                    let _ = runtime::request(Action::SearchCancel { id: snapshot }).await;
                }
                fresh
            },
            move |app, result| {
                let live_selection = app.selection();
                let (visible_top, visible_end) = app.visible_range();
                let mut tabs = app.tabs.borrow_mut();
                let active = tabs.active().id == id;
                let Some(tab) = tabs.get(id).filter(|tab| tab.epoch == epoch) else {
                    drop(tabs);
                    if let Ok((id, ..)) = result {
                        app.spawn(runtime::request(Action::SearchCancel { id }), |_, _| {});
                    }
                    return;
                };
                let Page::Search(s) = &mut tab.pane else {
                    return;
                };
                tab.pending = false;
                let mut dirty = Vec::new();
                match result {
                    Ok((snapshot, meta, offset, rows, new_selection, focus)) => {
                        let original =
                            selected.map_or(Selection::None, |i| Selection::Positions(vec![i]));
                        if active && (visible_top != top || live_selection != original) {
                            tab.index_dirty = true;
                            drop(tabs);
                            app.cancel_snapshot(snapshot);
                            return;
                        }
                        dirty = changed_rows(
                            visible_top..visible_end + 1,
                            &s.rows,
                            offset,
                            &rows,
                            same_hit,
                        );
                        s.incomplete = !meta.unavailable.is_empty();
                        s.id = Some(snapshot);
                        s.total = meta.total;
                        s.groups = meta.groups;
                        s.rows.clear();
                        add_rows(&mut s.rows, offset, rows, None);
                        if let Some((i, row)) = focus {
                            s.rows.insert(i, row);
                        }
                        tab.top = top.min(meta.total.saturating_sub(1));
                        tab.selected = new_selection
                            .map_or(Selection::None, |row| Selection::Positions(vec![row]));
                        tab.status = search_summary(&meta);
                        app.cancel_snapshot(previous);
                    }
                    Err(error) => {
                        s.incomplete = true;
                        tab.status = format!("刷新搜索失败：{error:#}（保留上次结果，F5 重试）");
                    }
                }
                drop(tabs);
                if active {
                    app.present_in_place(true, dirty);
                }
            },
        );
    }
    fn fetch_search(&self, id: TabId, epoch: u64, snapshot: u64, range: Range<usize>) {
        self.spawn(read_search(snapshot, range.clone()), move |app, result| {
            let (top, end) = app.visible_range();
            let mut tabs = app.tabs.borrow_mut();
            let active = tabs.active().id == id;
            let Some(tab) = tabs.get(id).filter(|t| t.epoch == epoch) else {
                return;
            };
            let Page::Search(search) = &mut tab.pane else {
                return;
            };
            tab.pending = false;
            let reset = search.pending_id.take() == Some(snapshot);
            let mut dirty = Vec::new();
            if reset {
                if let Some(previous) = search.id.replace(snapshot) {
                    app.cancel_snapshot(previous);
                }
                tab.selected = Selection::None;
                tab.top = 0;
                tab.grid_inset = 0;
            }
            match result {
                Ok((meta, rows)) => {
                    let visible = if reset {
                        0..end - top + 1
                    } else {
                        top..end + 1
                    };
                    dirty = changed_rows(visible, &search.rows, range.start, &rows, same_hit);
                    if reset {
                        search.rows.clear();
                    }
                    search.total = meta.total;
                    search.groups = meta.groups;
                    search.incomplete = !meta.unavailable.is_empty();
                    add_rows(
                        &mut search.rows,
                        range.start,
                        rows,
                        active.then(|| app.single()).flatten(),
                    );
                    tab.status = search_summary(&meta);
                }
                Err(error) => {
                    search.id = None;
                    search.rows.clear();
                    search.total = 0;
                    app.cancel_snapshot(snapshot);
                    tab.status = format!("无法完成搜索：{error:#}（F5 重试）");
                }
            }
            drop(tabs);
            if active {
                app.present_in_place(reset, dirty);
                if reset {
                    app.sync_sort_header();
                }
            }
        });
    }

    pub(super) fn visit(&self, place: Location) {
        self.navigate_to(place, None);
    }
    fn navigate_to(&self, place: Location, cursor: Option<usize>) {
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        let Page::Browse(b) = &mut tab.pane else {
            return;
        };
        b.begin_navigation(place, cursor);
        let request = directory_request(b, false).expect("pending destination");
        tab.epoch += 1;
        tab.pending = true;
        let (id, epoch) = (tab.id, tab.epoch);
        drop(tabs);
        self.set_status_left("正在读取目录…");
        self.fetch_directory(id, epoch, request, 0..96);
    }
    pub(super) fn navigate(&self, command: usize) {
        if command == TAB_POPUP {
            let mut labels = Vec::new();
            {
                let tabs = self.tabs.borrow();
                let Page::Browse(b) = &tabs.active().pane else {
                    return;
                };
                if let Some(p) = b.location() {
                    labels.push((CRUMB_FIRST, p.volume.name.clone()));
                }
                if let Some(d) = &b.directory {
                    labels.extend(
                        d.ancestors
                            .iter()
                            .enumerate()
                            .filter(|(_, a)| !a.name.is_empty() && a.name != "\\")
                            .map(|(i, a)| (CRUMB_FIRST + i + 1, a.name.clone())),
                    );
                }
            }
            self.context_menu(
                &labels
                    .iter()
                    .map(|(id, title)| (*id, title.as_str()))
                    .collect::<Vec<_>>(),
                None,
            );
            return;
        }
        let mut tabs = self.tabs.borrow_mut();
        let Page::Browse(b) = &mut tabs.active_mut().pane else {
            return;
        };
        let (destination, cursor) = match command {
            BACK if b.cursor > 0 => (b.places[b.cursor - 1].clone(), Some(b.cursor - 1)),
            FORWARD if b.cursor + 1 < b.places.len() => {
                (b.places[b.cursor + 1].clone(), Some(b.cursor + 1))
            }
            UP => {
                let Some(p) = b.location().cloned().filter(|p| p.parent.is_some()) else {
                    return;
                };
                let parent = b
                    .directory
                    .as_ref()
                    .and_then(|d| d.ancestors.iter().rev().nth(1))
                    .filter(|a| !a.name.is_empty() && a.name != "\\")
                    .map(|a| a.entry.clone());
                (Location { parent, ..p }, None)
            }
            _ => return,
        };
        drop(tabs);
        self.navigate_to(destination, cursor);
    }
    fn start_directory(&self) {
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        let Page::Browse(b) = &mut tab.pane else {
            return;
        };
        b.navigation = None;
        b.directory = None;
        b.stale = false;
        tab.index_dirty = false;
        let request = directory_request(b, false);
        tab.selected = Selection::None;
        tab.top = 0;
        tab.grid_inset = 0;
        tab.epoch += 1;
        tab.pending = request.is_some();
        tab.status = if request.is_some() {
            "正在读取目录…"
        } else {
            "选择目录树中的已登记分区开始浏览"
        }
        .into();
        let (id, epoch) = (tab.id, tab.epoch);
        drop(tabs);
        self.present(false);
        if let Some(request) = request {
            self.fetch_directory(id, epoch, request, 0..96);
        }
    }
    fn refresh_directory(&self) {
        let selection = self.selection();
        let focus = self
            .single()
            .and_then(|row| self.record(row))
            .map(|record| record.row.entry);
        let mut tabs = self.tabs.borrow_mut();
        let tab = tabs.active_mut();
        let Page::Browse(browse) = &mut tab.pane else {
            return;
        };
        let Some(request) = directory_request(browse, false) else {
            return;
        };
        if tab.pending {
            return;
        }
        if browse.directory.is_none() {
            drop(tabs);
            self.start_directory();
            return;
        }
        tab.epoch += 1;
        tab.pending = true;
        tab.index_dirty = false;
        let (id, epoch) = (tab.id, tab.epoch);
        let (top, end) = self.visible_range();
        tab.top = top;
        tab.selected = selection;
        browse.reveal = focus;
        drop(tabs);
        self.fetch_directory(
            id,
            epoch,
            request,
            top.saturating_sub(12)..end.max(top + 96) + 12,
        );
    }
    fn fetch_directory(
        &self,
        id: TabId,
        epoch: u64,
        request: DirectoryRequest,
        range: Range<usize>,
    ) {
        let initial = request.revision.is_none();
        let reveal = if initial {
            self.tabs
                .borrow_mut()
                .get(id)
                .and_then(|t| match &mut t.pane {
                    Page::Browse(b) => b.reveal.take(),
                    _ => None,
                })
        } else {
            None
        };
        self.spawn(
            directory_with_focus(request, range, reveal),
            move |app, result| {
                let (top, end) = app.visible_range();
                let mut tabs = app.tabs.borrow_mut();
                let active = tabs.active().id == id;
                let Some(tab) = tabs.get(id).filter(|t| t.epoch == epoch) else {
                    return;
                };
                let Page::Browse(b) = &mut tab.pane else {
                    return;
                };
                tab.pending = false;
                let navigating = b.navigation.is_some();
                let refreshing = initial && !navigating && b.directory.is_some();
                if active && refreshing && (top != tab.top || app.selection() != tab.selected) {
                    tab.index_dirty = true;
                    return;
                }
                if navigating {
                    b.finish_navigation(result.is_ok());
                    if let Err(error) = &result {
                        let message = format!("无法打开目标目录：{error:#}");
                        if b.directory.is_none() {
                            tab.status = message.clone();
                        }
                        drop(tabs);
                        if active {
                            app.sync_tree_location();
                            app.set_status_left(&message);
                            app.show_empty_message();
                            info(app.hwnd, "原位置已保留", &message);
                        }
                        return;
                    }
                    tab.top = 0;
                    tab.grid_inset = 0;
                    tab.index_dirty = false;
                }
                let mut dirty = Vec::new();
                let mut tree_changed = false;
                match result {
                    Ok((offset, meta, rows, revealed)) => {
                        b.stale = false;
                        let mut next_status = format!("{} 个项目", meta.total);
                        if meta.partial {
                            next_status.push_str(" · 仅部分目录可用");
                        }
                        if meta.needs_validation {
                            next_status.push_str(" · 索引待校验");
                        }
                        let visible = if initial && !refreshing {
                            0..end - top + 1
                        } else {
                            top..end + 1
                        };
                        let old = b.directory.as_ref();
                        tree_changed = initial
                            && old.is_none_or(|d| {
                                d.location != meta.location
                                    || d.generation != meta.generation
                                    || d.ancestors != meta.ancestors
                            });
                        dirty = if let Some(prev) = old
                            && !tree_changed
                        {
                            changed_rows(visible, &prev.records, offset, &rows, PartialEq::eq)
                        } else {
                            vec![visible]
                        };
                        if initial {
                            tab.selected = Selection::None;
                            tab.top = tab.top.min(meta.total.saturating_sub(1));
                            b.directory = Some(Directory {
                                generation: meta.generation,
                                revision: meta.revision,
                                location: meta.location,
                                ancestors: meta.ancestors,
                                records: Rows::new(),
                                total: meta.total,
                                partial: meta.partial,
                                indexed_at: meta.indexed_at,
                                needs_validation: meta.needs_validation,
                            });
                        }
                        if let Some(d) = &mut b.directory {
                            add_rows(
                                &mut d.records,
                                offset,
                                rows,
                                active.then(|| app.single()).flatten(),
                            );
                            if let Some((index, row)) = revealed {
                                d.records.insert(index, row);
                                if !refreshing {
                                    tab.top = index;
                                }
                                tab.selected = Selection::Positions(vec![index]);
                            }
                        }
                        tab.status = next_status;
                    }
                    Err(error) => {
                        b.stale = b.directory.is_some();
                        tab.status = if b.stale {
                            format!("无法读取目录：{error:#}（保留上次结果，F5 重试）")
                        } else {
                            format!("无法读取目录：{error:#}（F5 重试）")
                        };
                    }
                }
                drop(tabs);
                if navigating {
                    app.rebuild_tabs();
                }
                if active {
                    app.present_in_place(initial, dirty);
                    if navigating {
                        chrome::invalidate(app.list);
                    }
                    if tree_changed {
                        app.sync_tree_location();
                    }
                }
            },
        );
    }

    pub(super) fn init_tree_icons(&self) {
        use windows::Win32::{Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY, UI::Shell::*};
        // SAFETY: Synthetic names and supplied attributes require no access to indexed volumes.
        unsafe {
            let side = GetSystemMetricsForDpi(SM_CXSMICON, self.theme.borrow().dpi);
            let next = ImageList_Create(side, side, ILC_COLOR32 | ILC_MASK, 2, 0);
            if next.is_invalid() {
                return;
            }
            for name in [w!("C:\\"), w!("folder")] {
                let mut icon = SHFILEINFOW::default();
                if SHGetFileInfoW(
                    name,
                    FILE_ATTRIBUTE_DIRECTORY,
                    Some(&mut icon),
                    size_of::<SHFILEINFOW>() as u32,
                    SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_SMALLICON,
                ) == 0
                {
                    let _ = ImageList_Destroy(Some(next));
                    return;
                }
                let index = ImageList_ReplaceIcon(next, -1, icon.hIcon);
                let _ = DestroyIcon(icon.hIcon);
                if index < 0 {
                    let _ = ImageList_Destroy(Some(next));
                    return;
                }
            }
            send(self.tree, TVM_SETIMAGELIST, TVSIL_NORMAL as usize, next.0);
            let previous = self.tree_icons.replace(next);
            if !previous.is_invalid() {
                let _ = ImageList_Destroy(Some(previous));
            }
        }
    }
    fn sync_tree_location(&self) {
        self.tree_reveal_wait.set(None);
        let (volume, ancestors) = {
            let tabs = self.tabs.borrow();
            let Page::Browse(b) = &tabs.active().pane else {
                return;
            };
            let (Some(place), Some(directory)) = (b.location(), &b.directory) else {
                return;
            };
            (
                place.volume.clone(),
                directory
                    .ancestors
                    .iter()
                    .skip(1)
                    .map(|a| a.entry.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let mut item = send(self.tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0);
        let mut path = std::iter::once(None)
            .chain(ancestors.into_iter().map(Some))
            .peekable();
        while let Some(entry) = path.next() {
            let mut node = TVITEMW {
                mask: TVIF_PARAM | TVIF_CHILDREN,
                ..Default::default()
            };
            loop {
                node.hItem = HTREEITEM(item);
                if item == 0 || send(self.tree, TVM_GETITEMW, 0, (&raw mut node) as isize) == 0 {
                    return;
                }
                if let Some(index) = (node.lParam.0 as usize).checked_sub(1)
                    && self.tree_locations.borrow().get(index).is_some_and(|n| {
                        n.place.volume.id == volume.id
                            && n.place.volume.filesystem == volume.filesystem
                            && n.place.parent == entry
                    })
                {
                    break;
                }
                item = send(self.tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, item);
            }
            if path.peek().is_none() {
                let changing = self.changing.replace(true);
                send(self.tree, TVM_SELECTITEM, TVGN_CARET as usize, item);
                send(self.tree, TVM_ENSUREVISIBLE, 0, item);
                self.changing.set(changing);
                return;
            }
            let child = send(self.tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, item);
            if child == 0 {
                if node.cChildren.0 != 0 {
                    self.tree_reveal_wait.set(Some(item));
                    self.load_tree_branch(
                        item,
                        Location {
                            volume,
                            parent: entry,
                        },
                    );
                }
                return;
            }
            send(self.tree, TVM_EXPAND, TVE_EXPAND.0 as usize, item);
            item = child;
        }
    }
    fn tree_roots(&self) -> Vec<Volume> {
        self.snapshot
            .borrow()
            .assets
            .iter()
            .filter(|a| matches!(a.registration.state.as_str(), "ready" | "historical"))
            .map(Volume::from)
            .collect()
    }
    fn rebuild_tree(&self) {
        self.tree_group.set(self.tree_group.get().wrapping_add(1));
        send(self.tree, TVM_DELETEITEM, 0, TVI_ROOT.0);
        self.tree_locations.borrow_mut().clear();
        self.tree_branches.borrow_mut().clear();
        self.tree_pending.borrow_mut().clear();
        self.tree_reveal_wait.set(None);
        let browse = matches!(self.tabs.borrow().active().pane, Page::Browse(_));
        if !browse {
            return;
        }
        for volume in self.tree_roots() {
            self.add_tree(
                TVI_ROOT,
                &volume.name.clone(),
                Location {
                    volume,
                    parent: None,
                },
                None,
            );
        }
        self.sync_tree_location();
    }
    pub(super) fn rebuild_tree_on_refresh(&self) {
        self.update_preview();
        let same_roots = self
            .tree_locations
            .borrow()
            .iter()
            .filter(|node| node.place.parent.is_none())
            .map(|node| &node.place.volume)
            .eq(self.tree_roots().iter());
        if same_roots {
            // Keep the visible tree intact while checking already loaded branches.
            for (&item, branch) in self.tree_branches.borrow().iter() {
                self.load_tree_branch(item, branch.place.clone());
            }
            return;
        }
        self.replace_tree();
    }
    fn replace_tree(&self) {
        let changing = self.changing.replace(true);
        self.rebuild_tree();
        self.changing.set(changing);
    }
    fn add_tree(
        &self,
        parent: HTREEITEM,
        name: &str,
        location: Location,
        reference: Option<stashfinder_core::file_operations::EntryRef>,
    ) {
        let expand = self.tree_expanded(&location);
        let id = {
            let mut places = self.tree_locations.borrow_mut();
            places.push(menus::TreeNode {
                place: location.clone(),
                reference,
            });
            places.len() as isize
        };
        let name = HSTRING::from(name);
        let insert = TVINSERTSTRUCTW {
            hParent: parent,
            hInsertAfter: TVI_LAST,
            Anonymous: TVINSERTSTRUCTW_0 {
                item: TVITEMW {
                    mask: TVIF_TEXT | TVIF_PARAM | TVIF_CHILDREN | TVIF_IMAGE | TVIF_SELECTEDIMAGE,
                    iImage: i32::from(parent != TVI_ROOT),
                    iSelectedImage: i32::from(parent != TVI_ROOT),
                    pszText: PWSTR(name.as_ptr().cast_mut()),
                    lParam: LPARAM(id),
                    cChildren: TVITEMEXW_CHILDREN(1),
                    ..Default::default()
                },
            },
        };
        let item = send(self.tree, TVM_INSERTITEMW, 0, (&raw const insert) as isize);
        if expand && item != 0 {
            self.load_tree_branch(item, location);
        }
    }
    fn tree_expanded(&self, place: &Location) -> bool {
        let tabs = self.tabs.borrow();
        matches!(&tabs.active().pane, Page::Browse(b) if b.expanded.contains(&place.tree_key()))
    }
    fn tree_notify(&self, hdr: &NMHDR, l: LPARAM) -> Option<isize> {
        if hdr.code == NM_RCLICK && !self.changing.get() {
            self.tree_context();
            return Some(1);
        }
        if self.changing.get() || ![TVN_SELCHANGEDW, TVN_ITEMEXPANDINGW].contains(&hdr.code) {
            return None;
        }
        // SAFETY: The listed notification codes carry an NMTREEVIEWW from this tree.
        let note = unsafe { &*(l.0 as *const NMTREEVIEWW) };
        let index = usize::try_from(note.itemNew.lParam.0)
            .ok()?
            .checked_sub(1)?;
        let place = self.tree_locations.borrow().get(index)?.place.clone();
        if hdr.code == TVN_SELCHANGEDW {
            self.visit(place);
        } else {
            let expand = note.action == TVE_EXPAND;
            let collapse = note.action == TVE_COLLAPSE;
            if !expand && !collapse {
                return Some(0);
            }
            let key = place.tree_key();
            if let Page::Browse(b) = &mut self.tabs.borrow_mut().active_mut().pane {
                b.expanded.retain(|k| k != &key);
                if expand {
                    b.expanded.push(key);
                }
            }
            if expand
                && send(
                    self.tree,
                    TVM_GETNEXTITEM,
                    TVGN_CHILD as usize,
                    note.itemNew.hItem.0,
                ) == 0
            {
                self.load_tree_branch(note.itemNew.hItem.0, place);
            }
        }
        Some(0)
    }
    fn load_tree_branch(&self, item: isize, place: Location) {
        if !self.tree_pending.borrow_mut().insert(item) {
            return;
        }
        let version = self.tree_group.get();
        let request = DirectoryRequest {
            partition_id: place.volume.id.clone(),
            filesystem_id: place.volume.filesystem.clone(),
            generation: None,
            revision: None,
            parent: place.parent.clone(),
            offset: 0,
            folders_only: true,
            sort: Default::default(),
            filter: None,
        };
        self.spawn(read_directory(request, usize::MAX), move |app, result| {
            if version != app.tree_group.get() {
                return;
            }
            app.tree_pending.borrow_mut().remove(&item);
            let reveal = app.tree_reveal_wait.get() == Some(item);
            if reveal {
                app.tree_reveal_wait.set(None);
            }
            match result {
                Ok((meta, rows)) => {
                    let refreshed = app.tree_branches.borrow().get(&item).map(|branch| {
                        branch.refresh_references(
                            &mut app.tree_locations.borrow_mut(),
                            &meta,
                            &rows,
                        )
                    });
                    if let Some(unchanged) = refreshed {
                        if !unchanged {
                            app.replace_tree();
                        }
                        return;
                    }
                    app.tree_branches.borrow_mut().insert(
                        item,
                        TreeBranch {
                            place: place.clone(),
                            first: app.tree_locations.borrow().len(),
                            names: rows.iter().map(|r| r.name.clone()).collect(),
                        },
                    );
                    let has_children = !rows.is_empty();
                    for row in rows {
                        app.add_tree(
                            HTREEITEM(item),
                            &row.name,
                            Location {
                                volume: place.volume.clone(),
                                parent: Some(row.entry.clone()),
                            },
                            Some(stashfinder_core::file_operations::EntryRef {
                                partition_id: place.volume.id.clone(),
                                filesystem_id: meta.filesystem_id.clone(),
                                generation: meta.generation.clone(),
                                revision: meta.revision.clone(),
                                entry: row.entry,
                            }),
                        );
                    }
                    let mut update = TVITEMW {
                        mask: TVIF_CHILDREN,
                        hItem: HTREEITEM(item),
                        cChildren: TVITEMEXW_CHILDREN(i32::from(has_children)),
                        ..Default::default()
                    };
                    send(app.tree, TVM_SETITEMW, 0, (&raw mut update) as isize);
                    if has_children && app.tree_expanded(&place) {
                        send(app.tree, TVM_EXPAND, TVE_EXPAND.0 as usize, item);
                    }
                    if has_children && reveal {
                        app.sync_tree_location();
                    }
                }
                Err(error) => app.status(&format!("无法展开目录：{error:#}")),
            }
        });
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        if !self.tree_icons.get().is_invalid() {
            // SAFETY: The tree borrows the image list; Desktop owns it.
            unsafe {
                let _ = ImageList_Destroy(Some(self.tree_icons.get()));
            }
        }
    }
}

async fn directory_with_focus(
    mut request: DirectoryRequest,
    range: Range<usize>,
    focus: Option<Vec<u8>>,
) -> Result<(
    usize,
    DirectoryPage,
    Vec<stashfinder_core::index::SearchRow>,
    Option<(usize, stashfinder_core::index::SearchRow)>,
)> {
    let mut start = range.start;
    if start > 0 && request.revision.is_none() {
        // Pin the revision with the first page, then jump directly to the viewport.
        let (first, _) = read_directory(request.clone(), 1).await?;
        start = start.min(first.total.saturating_sub(range.len()));
        request.generation = Some(first.generation);
        request.revision = Some(first.revision);
        request.offset = start as u32;
    }
    let (meta, rows) = read_directory(request.clone(), start + range.len()).await?;
    let mut match_row = None;
    if let Some(focus) = focus {
        if let Some((index, row)) = rows.iter().enumerate().find(|(_, row)| row.entry == focus) {
            match_row = Some((start + index, row.clone()));
        } else {
            request.generation = Some(meta.generation.clone());
            request.revision = Some(meta.revision.clone());
            let mut next = if start > 0 { Some(0) } else { meta.next };
            while let Some(offset) = next {
                request.offset = offset;
                let (page, rows) = read_directory(request.clone(), offset as usize + 96).await?;
                if let Some((index, row)) = rows
                    .into_iter()
                    .enumerate()
                    .find(|(_, row)| row.entry == focus)
                {
                    match_row = Some((offset as usize + index, row));
                    break;
                }
                next = page.next;
            }
        }
    }
    Ok((start, meta, rows, match_row))
}

fn search_scopes(
    search: &Search,
    snapshot: &Snapshot,
) -> (Vec<(String, Option<Location>)>, Option<usize>) {
    let mut choices = vec![("全局搜索".into(), None)];
    let mut selected = search.request.partitions.is_empty().then_some(0);
    let labels = snapshot
        .assets
        .iter()
        .map(library::scope_label)
        .collect::<Vec<_>>();
    for (asset, label) in snapshot.assets.iter().zip(&labels) {
        let volume = Volume::from(asset);
        let mut title = label.clone();
        if labels.iter().filter(|other| *other == label).count() > 1 {
            title.push_str(" · ");
            title.extend(volume.filesystem.chars().take(8));
        }
        if search.request.options.scope.is_none()
            && search.request.partitions.as_slice() == [volume.id.as_str()]
            && search.request.filesystem_id.as_ref() == Some(&volume.filesystem)
        {
            selected = Some(choices.len());
        }
        choices.push((
            title,
            Some(Location {
                volume,
                parent: None,
            }),
        ));
    }
    if let Some(origin) = &search.originating
        && origin.parent.is_some()
    {
        if search.request.options.scope.is_some() {
            selected = Some(choices.len());
        }
        choices.push(("当前目录".into(), Some(origin.clone())));
    }
    (choices, selected)
}

fn same_hit(old: &SearchHit, new: &SearchHit) -> bool {
    old.file == new.file
        && old.partition_id == new.partition_id
        && old.filesystem_id == new.filesystem_id
        && old.partition_name == new.partition_name
        && old.connection == new.connection
        && old.partial == new.partial
        && old.needs_validation == new.needs_validation
        && old.duplicate_group == new.duplicate_group
        && old.hard_link == new.hard_link
}

fn refresh_page_start(top: usize, page_size: usize, total: usize) -> usize {
    // Pad before clamping so the last page still reaches the final result.
    top.saturating_sub(12).min(total.saturating_sub(page_size))
}

fn changed_rows<T>(
    visible: Range<usize>,
    old: &Rows<T>,
    offset: usize,
    rows: &[T],
    same: impl Fn(&T, &T) -> bool,
) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for i in visible.start.max(offset)..visible.end.min(offset + rows.len()) {
        if old
            .get(&i)
            .is_some_and(|previous| same(previous, &rows[i - offset]))
        {
            continue;
        }
        if let Some(last) = ranges.last_mut()
            && last.end == i
        {
            last.end += 1;
        } else {
            ranges.push(i..i + 1);
        }
    }
    ranges
}

fn search_summary(page: &SearchPage) -> String {
    let mut label = format!("{} 个结果", page.total);
    if page.groups > 0 {
        label.push_str(&format!(" · {} 个重复组", page.groups));
    }
    if page.missing > 0 {
        label.push_str(&format!(" · {} 项元数据缺失", page.missing));
    }
    if !page.unavailable.is_empty() {
        label.push_str(&format!(" · 未完成分区：{}", page.unavailable.join("、")));
    }
    label
}

pub(super) fn add_rows<T>(
    cache: &mut Rows<T>,
    offset: usize,
    rows: Vec<T>,
    selected: Option<usize>,
) {
    cache.retain(|index, _| Some(*index) == selected || index.abs_diff(offset) < 550);
    cache.extend(
        rows.into_iter()
            .enumerate()
            .map(|(i, row)| (offset + i, row)),
    );
}

pub(super) fn directory_request(browse: &Browse, stable: bool) -> Option<DirectoryRequest> {
    let location = match &browse.navigation {
        Some((target, _)) if !stable => target,
        _ => browse.location()?,
    };
    let snapshot = browse.directory.as_ref().filter(|_| stable);
    Some(DirectoryRequest {
        partition_id: location.volume.id.clone(),
        filesystem_id: location.volume.filesystem.clone(),
        generation: snapshot.map(|s| s.generation.clone()),
        revision: snapshot.map(|s| s.revision.clone()),
        parent: location.parent.clone(),
        offset: 0,
        folders_only: false,
        sort: browse.sort,
        filter: browse.filter.clone().map(Box::new),
    })
}
pub(super) async fn read_directory(
    mut request: DirectoryRequest,
    end: usize,
) -> Result<(DirectoryPage, Vec<stashfinder_core::index::SearchRow>)> {
    let mut rows = Vec::new();
    loop {
        let old = request.offset;
        let Response::Directory(p) = runtime::request(Action::Directory(request.clone())).await?
        else {
            bail!("目录分页响应无效");
        };
        let mut p = *p;
        rows.append(&mut p.entries);
        match p.next {
            Some(next) if (next as usize) < end => {
                ensure!(next > old, "目录分页未前进");
                request.offset = next;
                request.generation = Some(p.generation);
                request.revision = Some(p.revision);
            }
            _ => return Ok((p, rows)),
        }
    }
}

async fn start_query(request: SearchRequest) -> Result<u64> {
    let previous = request.replaces;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    let result = loop {
        match runtime::request(Action::SearchStart(request.clone())).await {
            Ok(Response::SearchStarted(id)) => break Ok(id),
            Ok(_) => break Err(anyhow::anyhow!("搜索启动响应无效")),
            Err(error)
                if error.to_string() == SEARCH_CATALOG_LOADING
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            Err(error) => break Err(error),
        }
    };
    if result.is_err()
        && let Some(id) = previous
    {
        let _ = runtime::request(Action::SearchCancel { id }).await;
    }
    result
}

pub(super) async fn read_search(
    id: u64,
    range: Range<usize>,
) -> Result<(SearchPage, Vec<SearchHit>)> {
    let mut rows = Vec::new();
    loop {
        let offset = range.start + rows.len();
        let Response::SearchPage(p) = runtime::request(Action::SearchBatch {
            id,
            offset,
            limit: (range.end - offset).min(100),
            wait_ms: Some(900),
        })
        .await?
        else {
            bail!("搜索分页响应无效");
        };
        let mut p = *p;
        if let Some(error) = p.error.take() {
            bail!(error);
        }
        ensure!(p.id == id, "搜索快照已变化");
        if !p.done {
            continue;
        }
        rows.append(&mut p.rows);
        let end = range.start + rows.len();
        if end >= p.total.min(range.end) {
            return Ok((p, rows));
        }
        ensure!(end > offset && p.next == Some(end), "搜索分页未前进");
    }
}

pub(super) fn apply_file_filter(
    request: &mut SearchRequest,
    filter: stashfinder_core::search::FileFilter,
) {
    let options = &mut request.options;
    options.expression = filter.expression;
    options.extensions = filter.extensions;
    options.video_extensions = filter.video_extensions;
    options.include_folders = filter.include_folders;
    options.kind = filter.kind;
    options.size = filter.size;
    options.created = filter.created;
    options.modified = filter.modified;
}
pub(super) fn choice_label(connection: &str) -> &str {
    match connection {
        "online" => "在线",
        "offline" => "离线",
        "changed" | "historical" => "历史记录",
        "uncertain" => "身份待确认",
        "inaccessible" => "无法访问",
        _ => "状态未确认",
    }
}
pub(super) fn format_file_size(raw: Option<&str>) -> String {
    raw.and_then(|s| s.parse::<u64>().ok())
        .map_or_else(|| "未知".into(), library::bytes)
}

pub(super) fn format_attributes(bits: u32) -> String {
    let flags: String = [
        (0x10, 'D'),
        (0x1, 'R'),
        (0x2, 'H'),
        (0x4, 'S'),
        (0x20, 'A'),
        (0x400, 'L'),
        (0x800, 'C'),
        (0x4000, 'E'),
        (0x1000, 'O'),
    ]
    .into_iter()
    .filter_map(|(mask, label)| (bits & mask != 0).then_some(label))
    .collect();
    if !flags.is_empty() {
        flags
    } else if bits == 0 {
        "—".into()
    } else {
        format!("0x{bits:X}")
    }
}

fn cell(
    row: &stashfinder_core::index::SearchRow,
    column: Option<usize>,
    search: Option<&SearchHit>,
) -> String {
    match column {
        Some(0) => {
            let Some(hit) = search else {
                return row.name.clone();
            };
            if let Some(group) = hit.duplicate_group {
                return format!(
                    "组 {group} · {}{}",
                    row.name,
                    if hit.hard_link { "（硬链接）" } else { "" }
                );
            }
            row.name.clone()
        }
        Some(1) => row.path.clone(),
        Some(2) => search.map_or(String::new(), |s| {
            let mut label = s.partition_name.clone();
            if s.connection != "online" {
                label.push_str(" · ");
                label.push_str(choice_label(&s.connection));
            }
            if s.partial {
                label.push_str(" · 部分索引");
            }
            if s.needs_validation {
                label.push_str(" · 待校验");
            } else if s.connection != "online" {
                label.push_str(" · 上次快照");
            }
            label
        }),
        Some(3) if row.kind == "folder" => "—".into(),
        Some(3) => format_file_size(row.size.as_deref()),
        Some(4) => if row.kind == "folder" {
            "文件夹"
        } else {
            "文件"
        }
        .into(),
        Some(5) => file_date(row.modified.as_deref()),
        Some(6) => file_date(row.created.as_deref()),
        Some(7) if row.kind != "folder" => {
            row.name.rsplit_once('.').map_or("", |(_, ext)| ext).into()
        }
        Some(8) => format_attributes(row.attributes),
        Some(9) => search
            .and_then(|s| s.duplicate_group)
            .map_or("—".into(), |g| g.to_string()),
        _ => "—".into(),
    }
}
pub(super) fn file_date(ticks: Option<&str>) -> String {
    ticks
        .and_then(|t| t.parse::<i64>().ok())
        .and_then(|t| chrono::DateTime::from_timestamp(t / 10_000_000 - 11_644_473_600, 0))
        .map_or("未知".into(), |t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
}
fn directory_sort(field: SortField) -> DirectorySortField {
    match field {
        SortField::Path => DirectorySortField::Path,
        SortField::Size => DirectorySortField::Size,
        SortField::Created => DirectorySortField::Created,
        SortField::Modified => DirectorySortField::Modified,
        SortField::Extension => DirectorySortField::Extension,
        SortField::Type => DirectorySortField::Type,
        SortField::Attributes => DirectorySortField::Attributes,
        _ => DirectorySortField::Name,
    }
}
pub(super) fn set_row_state(list: HWND, index: usize, select: bool) {
    let item = LVITEMW {
        stateMask: LVIS_SELECTED,
        state: if select {
            LVIS_SELECTED
        } else {
            LIST_VIEW_ITEM_STATE_FLAGS(0)
        },
        ..Default::default()
    };
    send(list, LVM_SETITEMSTATE, index, (&raw const item) as isize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_refresh_reuses_only_unchanged_children_and_updates_menu_references() {
        let mut page: DirectoryPage = serde_json::from_value(serde_json::json!({
            "filesystem_id": "fs", "generation": "1", "revision": "8",
            "total": 1, "location": [0], "ancestors": [], "partial": false, "needs_validation": false,
            "entries": [{"entry": [2], "object": [1], "parent": [0], "name": "A", "path": "A",
                         "kind": "folder", "attributes": 16}]
        })).unwrap();
        let branch = TreeBranch {
            place: Location {
                volume: Volume {
                    id: "p".into(),
                    filesystem: "fs".into(),
                    name: "C".into(),
                },
                parent: None,
            },
            first: 0,
            names: vec!["A".into()],
        };
        let mut nodes = [menus::TreeNode {
            place: Location {
                parent: Some(vec![2]),
                ..branch.place.clone()
            },
            reference: Some(stashfinder_core::file_operations::EntryRef {
                partition_id: "p".into(),
                filesystem_id: "fs".into(),
                generation: "1".into(),
                revision: "7".into(),
                entry: vec![2],
            }),
        }];
        assert!(branch.refresh_references(&mut nodes, &page, &page.entries));
        assert_eq!(nodes[0].reference.as_ref().unwrap().revision, "8");
        assert!(!branch.refresh_references(&mut nodes, &page, &[]));
        page.entries[0].name = "B".into();
        assert!(!branch.refresh_references(&mut nodes, &page, &page.entries));
        page.entries[0].name = "A".into();
        page.entries[0].entry = vec![3];
        assert!(!branch.refresh_references(&mut nodes, &page, &page.entries));
    }

    #[test]
    fn refreshing_the_last_page_still_loads_the_last_twelve_rows() {
        assert_eq!(refresh_page_start(1_450_970, 120, 1_451_000), 1_450_880);
        assert_eq!(refresh_page_start(200, 120, 185), 65);
        assert_eq!(refresh_page_start(200, 120, 40), 0);
        assert_eq!(refresh_page_start(200, 120, 500), 188);
    }

    #[test]
    fn paging_retains_the_offscreen_selection_but_releases_it_after_deselection() {
        let mut rows = Rows::from([(0, "selected"), (1, "other")]);
        add_rows(&mut rows, 1700, vec!["visible"], Some(0));
        assert_eq!(rows, Rows::from([(0, "selected"), (1700, "visible")]));
        add_rows(&mut rows, 1701, vec!["next"], None);
        assert!(!rows.contains_key(&0));
    }

    #[test]
    fn refreshing_a_snapshot_only_invalidates_changed_visible_files() {
        let hit: SearchHit = serde_json::from_value(serde_json::json!({
            "partition_id": "p", "partition_name": "C", "filesystem_id": "fs",
            "generation": 1, "revision": 4, "indexed_at": 10, "connection": "online",
            "mounts": [], "hard_link": false, "partial": false, "needs_validation": false,
            "file": {"entry": [2], "object": [1], "parent": [0], "name": "x", "path": "x",
                     "kind": "file", "attributes": 0}
        }))
        .unwrap();
        let old: Rows<_> = (10..20).map(|i| (i, hit.clone())).collect();
        let mut fresh = vec![hit; 10];
        for hit in &mut fresh {
            hit.revision += 1;
            hit.indexed_at = Some(20);
        }
        let dirty = |rows: &[SearchHit]| changed_rows(12..18, &old, 10, rows, same_hit);
        assert!(dirty(&fresh).is_empty());
        fresh[1].file.size = Some("1".into());
        fresh[3].file.path = "sub/x".into();
        fresh[4].file.attributes = 1;
        fresh[7].needs_validation = true;
        assert_eq!(dirty(&fresh), vec![13..15, 17..18]);
    }

    #[test]
    fn search_scopes_distinguish_the_folder_from_its_drive() {
        let disk: stashfinder_core::assets::Asset = serde_json::from_value(serde_json::json!({
            "registration": {
                "disk_id": "disk",
                "partition_id": "part",
                "filesystem_id": "fs",
                "name": "D:\\",
                "revision": 1,
                "state": "ready",
                "observation": {
                    "candidate_id": "disk",
                    "mounts": [],
                    "identity": { "layout": { "kind": "unknown" } }
                }
            },
            "connection": "online",
            "mounts": ["D:\\"]
        }))
        .unwrap();
        let mut offline = disk.clone();
        offline.registration.name = "归档".into();
        offline.registration.partition_id = "archive".into();
        offline.registration.filesystem_id = "old".into();
        offline.connection = "offline".into();
        offline.mounts.clear();
        let mut snapshot = Snapshot {
            assets: vec![disk, offline],
            ..Default::default()
        };
        let mut search = Search::new("ts".into(), &Preferences::default());
        let mut origin = Location {
            volume: Volume::from(&snapshot.assets[0]),
            parent: None,
        };
        search.originating = Some(origin.clone());
        search.select_scope(Some(&origin), &snapshot);
        let (choices, selected) = search_scopes(&search, &snapshot);
        assert_eq!(choices.len(), 3);
        assert_eq!(choices[selected.unwrap()].0, "D 盘");

        origin.parent = Some(vec![42]);
        search.originating = Some(origin.clone());
        search.select_scope(Some(&origin), &snapshot);
        let (choices, selected) = search_scopes(&search, &snapshot);
        assert_eq!(
            choices.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
            ["全局搜索", "D 盘", "归档 · 离线", "当前目录"]
        );
        assert_eq!(selected, Some(3));
        search.select_scope(choices[1].1.as_ref(), &snapshot);
        assert_eq!(search.request.partitions, ["part"]);
        assert!(search.request.options.scope.is_none());
        search.select_scope(choices[0].1.as_ref(), &snapshot);
        assert!(search.request.partitions.is_empty());
        assert!(search.request.filesystem_id.is_none());
        search.select_scope(choices[3].1.as_ref(), &snapshot);
        let scope = search.request.options.scope.as_ref().unwrap();
        assert_eq!(scope.entry, [42]);
        assert!(scope.recursive);
        assert_eq!(search.request.filesystem_id.as_deref(), Some("fs"));
        search.select_scope(choices[1].1.as_ref(), &snapshot);
        snapshot.assets[0].registration.filesystem_id = "replacement".into();
        assert_eq!(search_scopes(&search, &snapshot).1, None);
        let mut other = snapshot.assets[1].clone();
        other.registration.partition_id = "another".into();
        other.registration.filesystem_id = "other".into();
        snapshot.assets.push(other);
        let (choices, _) = search_scopes(&search, &snapshot);
        assert_ne!(choices[2].0, choices[3].0);
        search.select_scope(choices[3].1.as_ref(), &snapshot);
        assert_eq!(search.request.filesystem_id.as_deref(), Some("other"));
    }

    #[test]
    fn file_sizes_distinguish_missing_metadata_from_zero() {
        for (raw, expected) in [
            (None, "未知"),
            (Some("invalid"), "未知"),
            (Some("18446744073709551616"), "未知"),
            (Some("0"), "0 B"),
            (Some("512"), "512 B"),
            (Some("1024"), "1.0 KiB"),
            (Some("1572864"), "1.5 MiB"),
            (Some("1073741824"), "1.0 GiB"),
            (Some("1099511627776"), "1.0 TiB"),
            (Some("1125899906842624"), "1.0 PiB"),
        ] {
            assert_eq!(format_file_size(raw), expected);
        }
    }

    #[test]
    fn attributes_show_known_flags_and_preserve_unknown_values() {
        assert_eq!(format_attributes(0), "—");
        assert_eq!(format_attributes(0x21), "RA");
        assert_eq!(format_attributes(0x5c37), "DRHSALCEO");
        assert_eq!(format_attributes(0x80000000), "0x80000000");
    }
}
