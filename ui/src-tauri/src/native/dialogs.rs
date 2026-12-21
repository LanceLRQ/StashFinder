use super::*;
use crate::{
    preferences::{BookmarkScope, BookmarkedSearch, FileView, SearchBookmark},
    visuals,
};
use anyhow::Context;
use stashfinder_core::search::{
    DuplicateField, FileFilter, MatchMode, QueryOptions, SortField, normalize_extensions,
};

pub(super) const MATCHES: &[(MatchMode, &str)] = &[
    (MatchMode::Contains, "包含"),
    (MatchMode::WholeName, "完整文件名"),
    (MatchMode::WholeWord, "完整单词"),
    (MatchMode::Start, "文件名开头"),
    (MatchMode::End, "文件名末尾"),
    (MatchMode::Wildcard, "通配符"),
    (MatchMode::Regex, "正则表达式"),
];
pub(super) const DUPLICATES: &[(&[DuplicateField], &str)] = &[
    (&[], "不限"),
    (&[DuplicateField::Name], "同名"),
    (&[DuplicateField::Size], "同大小"),
    (
        &[DuplicateField::Name, DuplicateField::Size],
        "同名且同大小",
    ),
    (&[DuplicateField::Modified], "同修改时间"),
    (
        &[
            DuplicateField::Name,
            DuplicateField::Size,
            DuplicateField::Modified,
        ],
        "同名、大小和修改时间",
    ),
];
pub(super) const SORTS: &[(SortField, &str)] = &[
    (SortField::Name, "名称"),
    (SortField::Path, "路径"),
    (SortField::Partition, "分区"),
    (SortField::Size, "大小"),
    (SortField::Modified, "修改时间"),
    (SortField::Created, "创建时间"),
    (SortField::Type, "类型"),
    (SortField::Extension, "扩展名"),
    (SortField::Attributes, "属性"),
    (SortField::Group, "重复组"),
];
pub(super) const LAYOUTS: &[(FileView, &str)] = &[
    (FileView::Details, "详细信息"),
    (FileView::Small, "小图标"),
    (FileView::Medium, "中图标"),
    (FileView::Large, "大图标"),
];

pub(super) const SHORTCUT_ROWS: &[(&str, &str)] = &[
    ("Ctrl+T", "新建浏览标签页"),
    ("Ctrl+Shift+F", "新建搜索标签页"),
    ("Ctrl+F", "聚焦搜索框"),
    ("Ctrl+Tab / Ctrl+Shift+Tab", "切换工作区标签页"),
    ("Ctrl+W", "关闭当前标签页"),
    ("F5", "刷新当前页面"),
    ("Ctrl+P", "打开设置"),
    ("Ctrl+Q", "退出程序"),
    ("Alt+← / Alt+→ / Alt+↑", "后退、前进、上一级目录"),
    ("Backspace", "在浏览列表中返回上一级目录"),
    ("Alt+P", "切换右侧详情与预览窗格"),
    ("Ctrl+Shift+6 / 4 / 3 / 2", "切换详情、小、中、大图标视图"),
    ("Ctrl+数字键盘加号", "自动适应详情列宽"),
    (
        "Ctrl+I / B / U / R",
        "区分大小写、完整单词、匹配路径、正则表达式",
    ),
    ("Ctrl+S", "导出搜索结果为 CSV"),
    ("Ctrl+D", "将当前搜索添加为书签"),
    ("F1", "打开搜索语法帮助"),
    ("Ctrl+A", "全选列表项"),
    ("Ctrl+C / X / V", "复制、剪切、粘贴在线文件"),
    ("Ctrl+Shift+C", "复制路径（支持离线记录）"),
    ("F2", "重命名在线文件"),
    ("Delete / Shift+Delete", "移入回收站 / 永久删除"),
    ("Alt+Enter", "查看 Windows 文件属性"),
    ("菜单键 / Shift+F10", "打开列表上下文菜单"),
];

pub(super) const SYNTAX_ROWS: &[(&str, &str)] = &[
    ("report backup", "同时包含两个关键词"),
    ("\"annual report\"", "精确匹配连续短语"),
    ("<report|invoice> !draft", "逻辑或（|）与排除条件（!）"),
    ("*.pdf", "使用通配符按扩展名或模式匹配"),
    ("path:projects", "匹配完整路径中包含 projects 的记录"),
    ("parent:projects", "只匹配该父目录的直接子项"),
    ("ancestor:projects", "匹配指定目录及其所有子目录"),
    ("folder:", "只显示文件夹"),
    ("audio:|video:", "音频或视频，可与关键词组合"),
    (
        "pic: doc: exe: zip:",
        "图片、文档、程序、压缩包分别使用对应宏",
    ),
    (
        "video: size:>1gb !sample",
        "筛选表达式可组合类型、大小和排除条件",
    ),
    ("ext:pdf;docx size:>=1MiB", "组合筛选扩展名和文件大小"),
    ("dm:today", "筛选今天修改过的文件记录"),
    ("regex:\"(?=report).*\\.pdf$\"", "使用 PCRE2 正则表达式匹配"),
    ("dupe:name;size", "按同名且同大小查找重复候选"),
];

fn category_rule(category: &crate::preferences::Category) -> FileFilter {
    let mut rule = FileFilter::default();
    if category.name == "视频" {
        rule.video_extensions = category.extensions.clone();
    } else {
        rule.extensions = category.extensions.clone();
    }
    rule
}

pub(super) fn entries(prefs: &Preferences) -> Vec<(Option<String>, String, FileFilter)> {
    let mut values = vec![
        (None, "全部".into(), FileFilter::default()),
        (
            Some("@folder".into()),
            "文件夹".into(),
            FileFilter {
                kind: Some("folder".into()),
                ..Default::default()
            },
        ),
    ];
    values.extend(prefs.categories.iter().map(|cat| {
        (
            Some(format!("category:{}", cat.name)),
            cat.name.clone(),
            category_rule(cat),
        )
    }));
    values.extend(prefs.filter_presets.iter().map(|p| {
        (
            Some(p.id.clone()),
            format!("个人：{}", p.name),
            p.rule.clone(),
        )
    }));
    values
}
pub(super) fn bind_macros(prefs: &Preferences, text: &str, options: &mut QueryOptions) {
    options.filter_macros.clear();
    if !text.contains(':') || options.mode == MatchMode::Regex {
        return;
    }
    for key in stashfinder_core::search::macro_names(text) {
        if let Some((name, _)) = stashfinder_core::search::builtin_type(&key) {
            if let Some(category) = prefs.categories.iter().find(|c| c.name == name) {
                options.filter_macros.insert(key, category_rule(category));
            }
        } else if let Some(preset) = prefs.filter_presets.iter().find(|p| p.keyword == key) {
            options.filter_macros.insert(key, preset.rule.clone());
        }
    }
}

pub(super) fn combine_categories<'a>(
    rules: impl IntoIterator<Item = &'a FileFilter>,
) -> FileFilter {
    let mut result = FileFilter::default();
    for rule in rules {
        result.include_folders |= rule.kind.as_deref() == Some("folder");
        result.extensions.extend_from_slice(&rule.extensions);
        result
            .video_extensions
            .extend_from_slice(&rule.video_extensions);
    }
    if result.include_folders && result.extensions.is_empty() && result.video_extensions.is_empty()
    {
        result.kind = Some("folder".into());
        result.include_folders = false;
    }
    result
}
pub(super) fn size_input(input: String) -> Result<Option<String>> {
    let Some(input) = optional(input) else {
        return Ok(None);
    };
    let bytes = stashfinder_core::search::quantity(&input)
        .context("大小请输入字节数或带单位的数值，如 500 MB、1.5 GiB")?;
    Ok(Some(bytes.to_string()))
}
pub(super) fn extensions(input: &str) -> Result<Vec<String>> {
    normalize_extensions(
        &input
            .split([',', '，', ';', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect::<Vec<_>>(),
    )
}
pub(super) fn optional(input: String) -> Option<String> {
    let value = input.trim();
    (!value.is_empty()).then(|| value.into())
}
pub(super) fn date_input(value: Option<&str>) -> String {
    value
        .and_then(|v| v.parse::<i64>().ok())
        .and_then(|ticks| chrono::DateTime::from_timestamp(ticks / 10_000_000 - 11_644_473_600, 0))
        .map_or_else(String::new, |t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
}
pub(super) fn date_boundary(value: String, end: bool) -> Result<Option<String>> {
    use chrono::{NaiveDate, TimeZone};
    let Some(input) = optional(value) else {
        return Ok(None);
    };
    let mut date =
        NaiveDate::parse_from_str(&input, "%Y-%m-%d").context("日期格式为 YYYY-MM-DD")?;
    if end {
        date = date.succ_opt().context("结束日期超出范围")?;
    }
    let local = chrono::Local
        .from_local_datetime(&date.and_hms_opt(0, 0, 0).context("日期不受支持")?)
        .earliest()
        .context("本地日期不受支持")?;
    let ticks = (local.timestamp() + 11_644_473_600)
        .checked_mul(10_000_000)
        .context("日期超出范围")?
        - i64::from(end);
    ensure!(ticks >= 0, "日期必须在 1601 年以后");
    Ok(Some(ticks.to_string()))
}
fn filter_from(options: &QueryOptions) -> FileFilter {
    FileFilter {
        expression: options.expression.clone(),
        extensions: options.extensions.clone(),
        video_extensions: options.video_extensions.clone(),
        include_folders: options.include_folders,
        kind: options.kind.clone(),
        size: options.size.clone(),
        created: options.created.clone(),
        modified: options.modified.clone(),
    }
}
pub(super) fn next_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let ticks = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}{ticks:x}-{:x}-{sequence:x}", std::process::id())
}

impl Desktop {
    pub(super) fn ask(&self, title: &str, fields: &[Field]) -> Option<Values> {
        match form(self.hwnd, title, fields) {
            Ok(fields) => fields,
            Err(e) => {
                self.status(&format!("{title}：{e:#}"));
                None
            }
        }
    }
    pub(super) fn save_preferences(&self, preferences: Preferences) -> bool {
        match preferences::write(&self.config_path.borrow(), &preferences)
            .and_then(|_| preferences::read(&self.config_path.borrow()))
        {
            Ok(saved) => {
                *self.preferences.borrow_mut() = saved;
                true
            }
            Err(e) => {
                info(self.hwnd, "设置未保存", &format!("{e:#}"));
                false
            }
        }
    }
    pub(super) fn default_filter(&self) -> Option<FileFilter> {
        let p = self.preferences.borrow();
        let id = p.browse_filter.as_ref()?;
        entries(&p)
            .into_iter()
            .find_map(|(key, _, rule)| (key.as_ref() == Some(id)).then_some(rule))
    }
    fn current_filter(&self) -> FileFilter {
        match &self.tabs.borrow().active().pane {
            Page::Search(s) => filter_from(&s.request.options),
            Page::Browse(b) => b.filter.clone().unwrap_or_default(),
            _ => FileFilter::default(),
        }
    }

    fn selected_filter(&self, filters: &[(Option<String>, String, FileFilter)]) -> Option<usize> {
        // Personal filters can intentionally have the same conditions as a category.
        let active = self.current_filter();
        let tabs = self.tabs.borrow();
        let selected = &tabs.active().filter_id;
        filters
            .iter()
            .position(|(id, _, rule)| id == selected && *rule == active)
            .or_else(|| filters.iter().position(|(_, _, rule)| *rule == active))
    }

    pub(super) fn sync_filter(&self) {
        let filters = entries(&self.preferences.borrow());
        let label = self
            .selected_filter(&filters)
            .map(|i| filters[i].1.as_str())
            .unwrap_or("自定义");
        if text(self.quick_filter) != label {
            set_text(self.quick_filter, label);
            self.status_parts_width.set(0);
        }
    }

    fn filter_choices(&self) -> (Vec<(usize, String)>, Option<usize>) {
        let prefs = self.preferences.borrow();
        let filters = entries(&prefs);
        let checked = self.selected_filter(&filters).map(|i| FILTER_FIRST + i);
        let mut choices = Vec::new();
        for (index, (id, label, _)) in filters.into_iter().enumerate() {
            let command = FILTER_FIRST + index;
            if index == prefs.categories.len() + 2 {
                choices.push((0, String::new()));
            }
            let mut label = label.replace('&', "&&");
            let keyword = match id.as_deref() {
                Some("@folder") => Some("folder"),
                Some(id) if id.starts_with("category:") => stashfinder_core::search::FILE_TYPES
                    .iter()
                    .find(|(name, _, _)| *name == label)
                    .map(|(_, key, _)| *key),
                Some(id) => prefs
                    .filter_presets
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.keyword.as_str())
                    .filter(|key| !key.is_empty()),
                None => None,
            };
            if let Some(key) = keyword {
                label.push_str(&format!("\t{key}:"));
            }
            choices.push((command, label));
        }
        (choices, checked)
    }

    pub(super) fn populate_filter_menu(&self, menu: HMENU) {
        // SAFETY: Only rebuild the dynamic tail of the workspace's Search menu.
        unsafe {
            if menu != GetSubMenu(GetMenu(self.hwnd), 3) {
                return;
            }
            let mut count = GetMenuItemCount(Some(menu));
            while count > 0 && GetMenuItemID(menu, count - 1) != files::PRESETS as u32 {
                count -= 1;
                let _ = DeleteMenu(menu, count as u32, MF_BYPOSITION);
            }
            let (choices, checked) = self.filter_choices();
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            for (id, name) in choices {
                let flags = if id == 0 {
                    MF_SEPARATOR
                } else if checked == Some(id) {
                    MF_CHECKED
                } else {
                    MF_STRING
                };
                let _ = AppendMenuW(menu, flags, id, &HSTRING::from(name));
            }
        }
    }

    pub(super) fn quick_filter(&self) {
        let (choices, checked) = self.filter_choices();
        let items = choices
            .iter()
            .map(|(id, label)| (*id, label.as_str()))
            .collect::<Vec<_>>();
        if let Some(id) = self.choose_menu(&items, below_button(self.quick_filter), checked) {
            self.select_filter(id - FILTER_FIRST);
        }
    }

    pub(super) fn select_filter(&self, index: usize) {
        let Some((id, _, rule)) = entries(&self.preferences.borrow()).into_iter().nth(index) else {
            return;
        };
        let mut tabs = self.tabs.borrow_mut();
        match &mut tabs.active_mut().pane {
            Page::Browse(b) => b.filter = (rule != FileFilter::default()).then_some(rule),
            Page::Search(s) => {
                self.pending_input.set(false);
                s.request.text = text(self.query);
                files::apply_file_filter(&mut s.request, rule);
            }
            Page::Overview | Page::Tasks => {
                drop(tabs);
                let mut search = Search::new(text(self.query), &self.preferences.borrow());
                files::apply_file_filter(&mut search.request, rule);
                self.open_tab(Page::Search(Box::new(search)));
                self.tabs.borrow_mut().active_mut().filter_id = id;
                self.sync_filter();
                self.layout();
                focus(self.query);
                return;
            }
        }
        tabs.active_mut().filter_id = id;
        drop(tabs);
        self.sync_filter();
        self.layout();
        self.refresh_current();
    }

    pub(super) fn add_filter(&self) {
        let mut prefs = self.preferences.borrow().clone();
        let mut rule = self.current_filter();
        if let Page::Search(s) = &self.tabs.borrow().active().pane
            && rule.expression.is_empty()
            && s.request.options.mode != MatchMode::Regex
        {
            rule.expression = text(self.query);
        }
        let Some((rule, _)) = modals::open_filter_modal(self.hwnd, &prefs, &rule, None, false)
        else {
            return;
        };
        let Some((name, keyword)) = modals::preset_identity(self.hwnd, &prefs, None) else {
            return;
        };
        prefs.filter_presets.push(crate::preferences::FilterPreset {
            id: next_id("user:"),
            name,
            keyword,
            rule,
        });
        if self.save_preferences(prefs) {
            self.sync_filter();
            self.layout();
            self.status("已添加筛选器");
        }
    }
    pub(super) fn filter_dialog(&self) {
        let (rule, mut query) = {
            let tab = self.tabs.borrow();
            match &tab.active().pane {
                Page::Search(s) => (filter_from(&s.request.options), Some(s.request.clone())),
                Page::Browse(b) => (b.filter.clone().unwrap_or_default(), None),
                _ => return,
            }
        };
        let prefs_snapshot = self.preferences.borrow().clone();
        let (applied, saved_preset) = modals::open_filter_modal_with_preset(
            self.hwnd,
            &prefs_snapshot,
            &rule,
            query.as_ref().map(|r| (r.names_only, r.options.as_ref())),
            true,
        );
        let Some((result, changes)) = applied else {
            return;
        };
        let selected = saved_preset.as_ref().map(|p| p.id.clone());
        if let Some(preset) = saved_preset {
            let mut prefs = self.preferences.borrow().clone();
            prefs.filter_presets.push(preset);
            if !self.save_preferences(prefs) {
                return;
            }
        }
        if let Some((names, options)) = changes
            && let Some(query) = query.as_mut()
        {
            query.names_only = names;
            *query.options = options;
        }
        let mut tabs = self.tabs.borrow_mut();
        tabs.active_mut().filter_id = selected;
        match (&mut tabs.active_mut().pane, query) {
            (Page::Search(s), Some(mut request)) => {
                files::apply_file_filter(&mut request, result);
                s.request = request;
            }
            (Page::Browse(b), _) => b.filter = (result != FileFilter::default()).then_some(result),
            _ => return,
        }
        drop(tabs);
        self.sync_filter();
        self.layout();
        self.refresh_current();
    }
    pub(super) fn manage_presets(&self) {
        self.open_settings_at(2);
    }
    pub(super) fn save_bookmark(&self) {
        let (r, title) = {
            let tabs = self.tabs.borrow();
            let Page::Search(s) = &tabs.active().pane else {
                return;
            };
            (s.request.clone(), tabs.active().title())
        };
        let Some(mut value) = self.ask("添加当前搜索", &[Field::Edit("书签名称", title)])
        else {
            return;
        };
        let scope = r
            .partitions
            .first()
            .zip(r.filesystem_id.as_ref())
            .map(|(id, fs)| BookmarkScope {
                partition_id: id.clone(),
                filesystem_id: fs.clone(),
                entry: r.options.scope.as_ref().map(|s| s.entry.clone()),
            });
        let mut options = *r.options;
        bind_macros(&self.preferences.borrow(), &r.text, &mut options);
        options.scope = None;
        let mut prefs = self.preferences.borrow().clone();
        prefs.search_bookmarks.push(SearchBookmark {
            id: next_id("bookmark-"),
            name: value.text(),
            query: BookmarkedSearch {
                text: r.text,
                names_only: r.names_only,
                options,
                scope,
            },
        });
        if self.save_preferences(prefs) {
            self.status("已添加搜索书签");
        }
    }
    pub(super) fn bookmarks(&self, manage: bool) {
        if self.preferences.borrow().search_bookmarks.is_empty() {
            info(self.hwnd, "搜索书签", "暂无书签。");
            return;
        }
        let Some(i) = modals::open_bookmarks_modal(self, manage) else {
            return;
        };
        let prefs = self.preferences.borrow().clone();
        let Some(bookmark) = prefs.search_bookmarks.get(i) else {
            return;
        };
        let query = bookmark.query.clone();
        let mut search = Search::new(query.text, &prefs);
        search.request.names_only = query.names_only;
        search.request.options = Box::new(query.options);
        if let Some(scope) = query.scope {
            let found = self
                .snapshot
                .borrow()
                .assets
                .iter()
                .find(|a| {
                    a.registration.partition_id == scope.partition_id
                        && a.registration.filesystem_id == scope.filesystem_id
                })
                .map(Volume::from);
            let Some(volume) = found else {
                info(
                    self.hwnd,
                    "书签范围不可用",
                    "书签分区已移除或文件系统身份已变化。",
                );
                return;
            };
            let location = Location {
                volume,
                parent: scope.entry,
            };
            search.select_scope(Some(&location), &self.snapshot.borrow());
            search.originating = Some(location);
        }
        self.open_tab(Page::Search(Box::new(search)));
        focus(self.query);
    }

    pub(super) fn settings(&self) {
        self.open_settings_at(0);
    }
    pub(super) fn about(&self) {
        self.open_settings_at(6);
    }
    pub(super) fn open_settings_at(&self, initial_page: usize) {
        let visuals = self.visuals.clone();
        let paths = self.visual_paths();
        let prefs = self.preferences.borrow().clone();
        self.spawn(
            async move {
                let budget = std::time::Duration::from_millis(800);
                let auto_fut = tokio::time::timeout(
                    budget,
                    runtime::request(Action::TaskOverview {
                        version: None,
                        offset: 0,
                    }),
                );
                let cache_fut =
                    tokio::time::timeout(budget, visuals::cache_status(&visuals, paths));
                let status_fut = tokio::time::timeout(budget, runtime::status());
                let (auto_res, cache_res, status_res) =
                    tokio::join!(auto_fut, cache_fut, status_fut);

                let auto_update = match auto_res {
                    Ok(Ok(Response::TaskOverview(p))) => Ok(p.automatic),
                    Ok(Ok(_)) => Err("后台返回了无法识别的响应".into()),
                    Ok(Err(e)) => Err(format!("{e:#}")),
                    Err(_) => Err("读取自动更新状态超时".into()),
                };
                let cache = match cache_res {
                    Ok(Ok(data)) => {
                        let stats = data.stats;
                        let types = data.thumbnail_types;
                        let free_str = stats.free_bytes.map_or("未知".into(), |bytes| {
                            format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
                        });
                        let mut summary = format!(
                            "{} 项 · 已用 {:.2} GB · 所在盘剩余 {}",
                            stats.files,
                            stats.used_bytes as f64 / 1_000_000_000.0,
                            free_str
                        );
                        if data.waiting > 0 || data.active > 0 {
                            summary.push_str(&format!(
                                "\r\n等待 {} · 处理中 {}",
                                data.waiting, data.active
                            ));
                        }
                        Ok(modals::CacheDraft {
                            limit_gb_text: stats.limit_bytes.map_or(String::new(), |n| {
                                format!("{:.2}", n as f64 / 1_000_000_000.0)
                            }),
                            unlimited: stats.limit_bytes.is_none(),
                            images: types.images,
                            videos: types.videos,
                            documents: types.documents,
                            extensions_text: types.extensions.join(","),
                            initial_limit_bytes: stats.limit_bytes,
                            initial_types: types,
                            summary,
                        })
                    }
                    Ok(Err(e)) => Err(e),
                    Err(_) => Err("读取图片缓存状态超时".into()),
                };
                let mut about_lines = vec![format!(
                    "StashFinder {} · Windows 原生工作区",
                    env!("CARGO_PKG_VERSION")
                )];
                match status_res {
                    Ok(Ok(s)) => {
                        about_lines.push(format!("后台模式：{}", s.mode));
                        about_lines.push(format!("后台 PID：{}", s.process_id));
                        about_lines.push(format!("通信协议：v{}", s.version));
                        about_lines.push(format!("已登记分区：{}", s.registered_partitions));
                    }
                    Ok(Err(e)) => {
                        about_lines.push(format!("后台连接失败：{e:#}"));
                        about_lines.push("关闭后可从「帮助 → 关于与诊断」重试。".into());
                    }
                    Err(_) => {
                        about_lines.push("后台状态读取超时。".into());
                    }
                }
                modals::SettingsInit {
                    prefs,
                    auto_update,
                    cache,
                    about_lines,
                    initial_page,
                }
            },
            |app, init| {
                if let Some(outcome) = app.open_settings_dialog(init) {
                    if outcome.exit_requested {
                        app.close(true);
                        return;
                    }
                    if outcome.prefs_changed {
                        app.sync_filter();
                        app.layout();
                        app.status("设置已保存");
                    }
                    if outcome.auto_changed {
                        app.refresh_tasks();
                        app.status("已保存自动更新设置");
                    }
                    if outcome.cache_changed {
                        app.reset_visual_cache_view();
                        app.status("图片缓存设置已更新");
                    }
                }
            },
        );
    }
    pub(super) fn shortcuts(&self) {
        modals::open_reference_dialog(
            self.hwnd,
            "快捷键",
            "以下快捷键在主窗口中全局或按当前上下文生效：",
            "快捷键",
            "功能说明",
            SHORTCUT_ROWS,
        );
    }
    pub(super) fn help(&self) {
        modals::open_reference_dialog(
            self.hwnd,
            "搜索语法",
            "默认搜索所有已登记分区，包括离线分区。可在筛选器中缩小范围。",
            "语法示例",
            "说明",
            SYNTAX_ROWS,
        );
    }
    pub(super) fn update_menu(&self) {
        self.task_buttons();
        let (
            home,
            browse,
            search,
            tasks,
            view,
            preview,
            tree,
            crumbs,
            back,
            next,
            up,
            current,
            options,
        ) = {
            let tabs = self.tabs.borrow();
            let tab = tabs.active();
            let (home, browse, search, tasks, tree, crumbs, back, next, up, options) =
                match &tab.pane {
                    Page::Overview => (
                        true, false, false, false, false, false, false, false, false, None,
                    ),
                    Page::Tasks => (
                        false, false, false, true, false, false, false, false, false, None,
                    ),
                    Page::Browse(b) => (
                        false,
                        true,
                        false,
                        false,
                        b.tree,
                        b.breadcrumbs,
                        b.cursor > 0,
                        b.cursor + 1 < b.places.len(),
                        b.location().is_some_and(|l| l.parent.is_some()),
                        None,
                    ),
                    Page::Search(s) => (
                        false,
                        false,
                        true,
                        false,
                        false,
                        false,
                        false,
                        false,
                        false,
                        Some((
                            s.request.names_only,
                            s.request.options.case_sensitive,
                            s.request.options.mode,
                            s.request.options.online_only,
                            s.request.options.offline_only,
                            s.request.options.include_history,
                        )),
                    ),
                };
            (
                home,
                browse,
                search,
                tasks,
                tab.layout.clone(),
                tab.preview,
                tree,
                crumbs,
                back,
                next,
                up,
                tabs.active != 0,
                options,
            )
        };
        let file = browse || search;
        let asset = self.selected_volume_for_command();
        let analyze = self.single().and_then(|i| self.record(i)).map_or_else(
            || {
                asset
                    .as_ref()
                    .is_some_and(|a| a.registration.state == "ready")
            },
            |record| record.online,
        );
        enable(self.back, back);
        enable(self.forward, next);
        enable(self.up, up);
        // SAFETY: The command IDs refer to the native menu owned by the workspace.
        unsafe {
            let menu = GetMenu(self.hwnd);
            for (id, show) in [
                (CLOSE_TAB, current),
                (FILTER, file),
                (FOCUS_SEARCH, !tasks),
                (PICK_VOLUME, browse || home),
                (library::ASSET_DETAILS, home && asset.is_some()),
                (
                    library::INDEX,
                    home && asset.as_ref().is_some_and(library::eligible)
                        && self.snapshot.borrow().error.is_none(),
                ),
                (library::ANALYZE, analyze),
                (
                    files::OPEN,
                    file && self.may_operate(files::OPEN)
                        || home
                            && asset.as_ref().is_some_and(|a| {
                                matches!(a.registration.state.as_str(), "ready" | "historical")
                            }),
                ),
                (files::OPEN_WITH, file && self.may_operate(files::OPEN_WITH)),
                (files::LOCATE, file && self.may_operate(files::LOCATE)),
                (
                    files::BROWSE_PARENT,
                    file && self.may_operate(files::BROWSE_PARENT),
                ),
                (
                    files::PROPERTIES,
                    file && self.may_operate(files::PROPERTIES),
                ),
                (files::FIT_COLUMNS, file && view == FileView::Details),
                (PREVIEW, file),
                (TREE, browse),
                (BREADCRUMBS, browse),
                (BACK, back),
                (FORWARD, next),
                (UP, up),
                (files::MATCH_PATH, search),
                (files::MATCH_CASE, search),
                (files::MATCH_REGEX, search),
                (files::MATCH_WORD, search),
                (files::EXPORT, search),
                (files::ONLINE, search),
                (files::OFFLINE, search),
                (files::HISTORY, search),
                (files::CANCEL_EXPORT, self.exporting.active()),
                (library::CANCEL_OPERATION, self.file_operation_active()),
                (
                    images::REBUILD_THUMBNAIL,
                    file && self
                        .single()
                        .and_then(|i| self.record(i))
                        .is_some_and(|r| r.online && r.row.kind != "folder"),
                ),
                (files::BOOKMARK, search),
                (files::COLUMNS, file),
                (files::SORT, file),
                (files::DETAILS, file),
                (files::SMALL, file),
                (files::MEDIUM, file),
                (files::LARGE, file),
            ]
            .into_iter()
            .chain(
                files::EDIT_MENU
                    .iter()
                    .filter(|(id, _)| *id != 0)
                    .map(|(id, _)| {
                        (
                            *id,
                            file && (self.may_operate(*id)
                                || !(*id >= files::OPEN && *id <= files::MORE)),
                        )
                    }),
            ) {
                let _ = EnableMenuItem(
                    menu,
                    id as u32,
                    MF_BYCOMMAND | if show { MF_ENABLED } else { MF_GRAYED },
                );
            }
            for (id, check) in [
                (FILTER_BAR, self.preferences.borrow().show_filter_bar),
                (STATUS, self.preferences.borrow().show_status_bar),
                (PIN, self.pinned.get()),
                (PREVIEW, preview),
                (TREE, tree),
                (BREADCRUMBS, crumbs),
                (files::DETAILS, view == FileView::Details),
                (files::SMALL, view == FileView::Small),
                (files::MEDIUM, view == FileView::Medium),
                (files::LARGE, view == FileView::Large),
                (files::MATCH_PATH, options.is_some_and(|(names, ..)| !names)),
                (files::MATCH_CASE, options.is_some_and(|(_, case, ..)| case)),
                (
                    files::ONLINE,
                    options.is_some_and(|(_, _, _, online, ..)| online),
                ),
                (
                    files::OFFLINE,
                    options.is_some_and(|(_, _, _, _, offline, _)| offline),
                ),
                (
                    files::HISTORY,
                    options.is_some_and(|(_, _, _, _, _, history)| history),
                ),
                (
                    files::MATCH_REGEX,
                    options.is_some_and(|(_, _, mode, ..)| mode == MatchMode::Regex),
                ),
                (
                    files::MATCH_WORD,
                    options.is_some_and(|(_, _, mode, ..)| mode == MatchMode::WholeWord),
                ),
            ] {
                CheckMenuItem(
                    menu,
                    id as u32,
                    (MF_BYCOMMAND | if check { MF_CHECKED } else { MF_UNCHECKED }).0,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_categories_keep_video_semantics_and_size_units() {
        let prefs = Preferences {
            categories: vec![
                crate::preferences::Category {
                    name: "视频".into(),
                    extensions: vec!["mp4".into()],
                },
                crate::preferences::Category {
                    name: "图片".into(),
                    extensions: vec!["png".into()],
                },
            ],
            ..Preferences::default()
        };
        let mut options = QueryOptions::default();
        bind_macros(&prefs, r#"<image:|video:> "pic:""#, &mut options);
        assert_eq!(options.filter_macros["image"].extensions, ["png"]);
        assert_eq!(options.filter_macros["video"].video_extensions, ["mp4"]);
        assert!(!options.filter_macros.contains_key("pic"));
        let choices = entries(&prefs);
        let combined = combine_categories([&choices[1].2, &choices[2].2, &choices[3].2]);
        assert!(combined.include_folders);
        assert_eq!(combined.extensions, ["png"]);
        assert_eq!(combined.video_extensions, ["mp4"]);
        assert_eq!(
            combine_categories([&choices[1].2]).kind.as_deref(),
            Some("folder")
        );
        assert_eq!(
            size_input("1.5 MiB".into()).unwrap().as_deref(),
            Some("1572864")
        );
        assert!(size_input("3 X".into()).is_err());
        assert!(size_input("1 2".into()).is_err());
    }

    #[test]
    fn native_date_filter_round_trips_an_inclusive_local_day() {
        let day = "2026-11-25";
        let min = date_boundary(day.into(), false).unwrap().unwrap();
        let max = date_boundary(day.into(), true).unwrap().unwrap();
        assert_eq!(date_input(Some(&min)), day);
        assert_eq!(date_input(Some(&max)), day);
        assert_eq!(
            max.parse::<i64>().unwrap() - min.parse::<i64>().unwrap(),
            864_000_000_000 - 1
        );
        assert!(date_boundary("11/25/2026".into(), true).is_err());
    }
}
