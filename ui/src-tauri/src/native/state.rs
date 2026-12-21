use crate::preferences::{FileView, Preferences};
use stashfinder_core::{
    assets::Asset,
    browse::{Ancestor, DirectorySort},
    file_operations::EntryRef,
    index::{SearchHit, SearchRequest, SearchRow},
    search::{FileFilter, QueryOptions},
};
use std::collections::BTreeMap;

pub(super) type TabId = u64;
pub(super) type Rows<T> = BTreeMap<usize, T>;
pub(super) type TreeKey = (String, Option<Vec<u8>>);

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Volume {
    pub id: String,
    pub filesystem: String,
    pub name: String,
}
impl From<&Asset> for Volume {
    fn from(asset: &Asset) -> Self {
        let r = &asset.registration;
        Self {
            id: r.partition_id.clone(),
            filesystem: r.filesystem_id.clone(),
            name: r.name.clone(),
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Location {
    pub volume: Volume,
    pub parent: Option<Vec<u8>>,
}
impl Location {
    pub fn tree_key(&self) -> TreeKey {
        (self.volume.id.clone(), self.parent.clone())
    }
}

pub(super) struct Directory {
    pub generation: String,
    pub revision: String,
    pub location: Vec<u8>,
    pub ancestors: Vec<Ancestor>,
    pub records: Rows<SearchRow>,
    pub total: usize,
    pub partial: bool,
    pub indexed_at: Option<u64>,
    pub needs_validation: bool,
}

#[derive(Default)]
pub(super) struct Browse {
    pub navigation: Option<(Location, Option<usize>)>,
    pub places: Vec<Location>,
    pub cursor: usize,
    pub sort: DirectorySort,
    pub filter: Option<FileFilter>,
    pub directory: Option<Directory>,
    pub stale: bool,
    pub tree: bool,
    pub breadcrumbs: bool,
    pub reveal: Option<Vec<u8>>,
    pub expanded: Vec<TreeKey>,
}
impl Browse {
    pub fn at(location: Option<Location>, filter: Option<FileFilter>) -> Self {
        Self {
            places: location.into_iter().collect(),
            filter,
            tree: true,
            breadcrumbs: true,
            ..Self::default()
        }
    }
    pub fn location(&self) -> Option<&Location> {
        self.places.get(self.cursor)
    }
    pub fn directory_reference(&self) -> Option<EntryRef> {
        let place = self.location()?;
        let d = self.directory.as_ref()?;
        Some(EntryRef {
            partition_id: place.volume.id.clone(),
            filesystem_id: place.volume.filesystem.clone(),
            generation: d.generation.clone(),
            revision: d.revision.clone(),
            entry: d.location.clone(),
        })
    }
    pub fn begin_navigation(&mut self, location: Location, cursor: Option<usize>) {
        self.navigation = Some((location, cursor));
    }
    pub fn finish_navigation(&mut self, success: bool) {
        if let Some((place, cursor)) = self.navigation.take()
            && success
        {
            if let Some(cursor) = cursor {
                self.cursor = cursor;
                self.directory = None;
            } else {
                self.visit(place);
            }
        }
    }
    pub fn visit(&mut self, location: Location) {
        self.places.truncate(self.cursor + 1);
        self.cursor = self.places.len();
        self.places.push(location);
        self.directory = None;
        self.stale = false;
        self.reveal = None;
    }
}

pub(super) struct Search {
    pub request: SearchRequest,
    pub originating: Option<Location>,
    pub origin_path: Option<String>,
    pub id: Option<u64>,
    pub pending_id: Option<u64>,
    pub rows: Rows<SearchHit>,
    pub total: usize,
    pub groups: usize,
    pub incomplete: bool,
}
impl Search {
    pub fn select_scope(
        &mut self,
        location: Option<&Location>,
        snapshot: &stashfinder_core::assets::Snapshot,
    ) {
        let request = &mut self.request;
        request.partitions.clear();
        request.filesystem_id = None;
        request.options.scope = None;
        let Some(location) = location else { return };
        let volume = &location.volume;
        request.partitions.push(volume.id.clone());
        request.filesystem_id = Some(volume.filesystem.clone());
        request.options.scope =
            location
                .parent
                .clone()
                .map(|entry| stashfinder_core::search::Scope {
                    partition_id: volume.id.clone(),
                    entry,
                    recursive: true,
                });
        if let Some(asset) = snapshot.assets.iter().find(|a| {
            a.registration.partition_id == volume.id
                && a.registration.filesystem_id == volume.filesystem
        }) {
            request.options.include_history |= asset.registration.state == "historical";
            request.options.online_only &= asset.connection == "online";
            request.options.offline_only &= asset.connection == "offline";
        }
    }
    pub fn new(text: String, prefs: &Preferences) -> Self {
        Self {
            request: SearchRequest {
                text,
                names_only: !prefs.include_path,
                partitions: vec![],
                filesystem_id: None,
                replaces: None,
                options: Box::new(QueryOptions {
                    online_only: prefs.search_online_only,
                    include_history: prefs.search_include_history,
                    ..QueryOptions::default()
                }),
            },
            originating: None,
            origin_path: None,
            id: None,
            pending_id: None,
            rows: Rows::new(),
            total: 0,
            groups: 0,
            incomplete: false,
        }
    }
}

pub(super) enum Page {
    Overview,
    Browse(Box<Browse>),
    Search(Box<Search>),
    Tasks,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) enum Selection {
    #[default]
    None,
    All,
    Positions(Vec<usize>),
}

pub(super) struct Tab {
    pub id: TabId,
    pub origin: TabId,
    pub pane: Page,
    pub filter_id: Option<String>,
    pub epoch: u64,
    pub pending: bool,
    pub index_dirty: bool,
    pub status: String,
    pub top: usize,
    pub grid_inset: usize,
    pub selected: Selection,
    pub layout: FileView,
    pub preview: bool,
}
impl Tab {
    pub fn empty_message(&self) -> Option<(String, bool)> {
        match &self.pane {
            Page::Search(s) if s.total == 0 => {
                if self.pending {
                    Some(("正在搜索…".into(), false))
                } else if s.id.is_none() || s.incomplete {
                    Some((self.status.clone(), true))
                } else {
                    Some(("未找到匹配项".into(), false))
                }
            }
            Page::Browse(b) if b.directory.is_none() && !self.pending => {
                Some((self.status.clone(), b.location().is_some()))
            }
            _ => None,
        }
    }
    pub fn title(&self) -> String {
        match &self.pane {
            Page::Overview => "概览".into(),
            Page::Tasks => "任务".into(),
            Page::Browse(b) => b
                .location()
                .map_or("浏览".into(), |p| p.volume.name.clone()),
            Page::Search(s) if s.request.text.trim().is_empty() => "搜索".into(),
            Page::Search(s) => s.request.text.chars().take(28).collect(),
        }
    }
}

pub(super) struct Tabs {
    pub items: Vec<Tab>,
    pub active: usize,
    next_id: TabId,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedBrowser {
    location: Option<Location>,
    top: usize,
    active: bool,
}
impl Tabs {
    pub fn save_workspace(&self, path: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
        if !enabled {
            return Ok(());
        }
        let pages: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| {
                let Page::Browse(b) = &tab.pane else {
                    return None;
                };
                Some(SavedBrowser {
                    location: b.location().cloned(),
                    top: tab.top,
                    active: self.active == index,
                })
            })
            .collect();
        let folder = path.parent().expect("workspace directory");
        std::fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(&mut file, &pages)?;
        file.persist(path)?;
        Ok(())
    }
    pub fn restore_workspace(
        &mut self,
        path: &std::path::Path,
        prefs: &Preferences,
        filter: Option<FileFilter>,
    ) -> anyhow::Result<()> {
        if !prefs.restore_tabs || !path.try_exists()? {
            return Ok(());
        }
        let pages: Vec<SavedBrowser> = serde_json::from_reader(std::fs::File::open(path)?)?;
        let initial = self.items.len() == 1;
        let mut active = self.active;
        for page in pages {
            let browser = Browse::at(page.location, filter.clone());
            self.add(Page::Browse(Box::new(browser)), prefs);
            self.active_mut().top = page.top;
            if initial && page.active {
                active = self.active;
            }
        }
        self.active = active;
        Ok(())
    }
    pub fn new(prefs: &Preferences) -> Self {
        Self {
            items: vec![Self::tab(0, 0, Page::Overview, prefs)],
            active: 0,
            next_id: 1,
        }
    }
    fn tab(id: TabId, origin: TabId, pane: Page, prefs: &Preferences) -> Tab {
        Tab {
            id,
            origin,
            pane,
            filter_id: prefs.browse_filter.clone(),
            epoch: 0,
            pending: false,
            index_dirty: false,
            status: "".into(),
            top: 0,
            grid_inset: 0,
            selected: Selection::None,
            layout: prefs.default_view.clone(),
            preview: prefs.default_preview,
        }
    }
    pub fn add(&mut self, page: Page, prefs: &Preferences) -> TabId {
        if matches!(page, Page::Tasks)
            && let Some(i) = self
                .items
                .iter()
                .position(|t| matches!(t.pane, Page::Tasks))
        {
            self.active = i;
            return self.items[i].id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.items
            .push(Self::tab(id, self.active().id, page, prefs));
        self.active = self.items.len() - 1;
        id
    }
    pub fn active(&self) -> &Tab {
        &self.items[self.active]
    }
    pub fn active_mut(&mut self) -> &mut Tab {
        &mut self.items[self.active]
    }
    pub fn get(&mut self, id: TabId) -> Option<&mut Tab> {
        self.items.iter_mut().find(|t| t.id == id)
    }
    pub fn close(&mut self, index: usize) -> Option<Tab> {
        if index == 0 || index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
        if self.active > index {
            self.active -= 1;
        } else if self.active == index {
            self.active = self
                .items
                .iter()
                .position(|t| t.id == removed.origin)
                .unwrap_or_else(|| index.min(self.items.len() - 1));
        }
        Some(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_is_opt_in_and_restores_only_browser_locations() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("preferences.tabs.json");
        let mut prefs = Preferences::default();
        assert!(!prefs.restore_tabs);
        let mut tabs = Tabs::new(&prefs);
        let place = Location {
            volume: Volume {
                id: "disk".into(),
                filesystem: "fs".into(),
                name: "Disk".into(),
            },
            parent: Some(vec![1, 2]),
        };
        tabs.add(
            Page::Search(Box::new(Search::new("private search".into(), &prefs))),
            &prefs,
        );
        tabs.add(
            Page::Browse(Box::new(Browse::at(Some(place), None))),
            &prefs,
        );
        tabs.active_mut().top = 18;
        tabs.save_workspace(&path, prefs.restore_tabs)?;
        assert!(!path.exists());
        prefs.restore_tabs = true;
        tabs.save_workspace(&path, prefs.restore_tabs)?;
        assert!(!std::fs::read_to_string(&path)?.contains("private search"));
        let mut restored = Tabs::new(&prefs);
        restored.restore_workspace(&path, &prefs, None)?;
        assert_eq!(restored.items.len(), 2);
        assert_eq!(restored.active().top, 18);
        let Page::Browse(b) = &restored.active().pane else {
            panic!("missing browser")
        };
        assert_eq!(b.location().unwrap().volume.filesystem, "fs");
        assert_eq!(b.location().unwrap().parent, Some(vec![1, 2]));
        tabs.save_workspace(&path, false)?;
        assert!(
            path.exists(),
            "default settings must not delete a saved workspace"
        );
        prefs.restore_tabs = false;
        let mut disabled = Tabs::new(&prefs);
        disabled.restore_workspace(&path, &prefs, None)?;
        assert_eq!(disabled.items.len(), 1);
        Ok(())
    }

    #[test]
    fn failed_history_navigation_keeps_the_current_folder_and_forward_history() {
        let place = |n| Location {
            volume: Volume {
                id: "disk".into(),
                filesystem: "fs".into(),
                name: "Disk".into(),
            },
            parent: Some(vec![n]),
        };
        let mut browse = Browse::at(Some(place(1)), None);
        browse.visit(place(2));
        browse.visit(place(3));
        browse.cursor = 1;
        browse.begin_navigation(place(1), Some(0));
        assert_eq!(browse.location().unwrap().parent, Some(vec![2]));
        browse.finish_navigation(false);
        assert_eq!((browse.cursor, browse.places.len()), (1, 3));
        browse.begin_navigation(place(3), Some(2));
        browse.finish_navigation(true);
        assert_eq!((browse.cursor, browse.places.len()), (2, 3));
    }

    #[test]
    fn empty_search_shows_failure_separately_from_zero_matches() {
        let prefs = Preferences::default();
        let mut tabs = Tabs::new(&prefs);
        tabs.add(
            Page::Search(Box::new(Search::new("missing".into(), &prefs))),
            &prefs,
        );
        let tab = tabs.active_mut();
        tab.status = "后台未连接".into();
        assert_eq!(tab.empty_message().unwrap(), ("后台未连接".into(), true));
        if let Page::Search(s) = &mut tab.pane {
            s.id = Some(1);
        }
        tab.status = "0 个结果".into();
        assert_eq!(tab.empty_message().unwrap(), ("未找到匹配项".into(), false));
    }

    #[test]
    fn tabs_keep_independent_query_settings_and_reveal_the_search_origin_on_close() {
        let prefs = Preferences::default();
        let mut tabs = Tabs::new(&prefs);
        let browse = tabs.add(Page::Browse(Box::default()), &prefs);
        let first = tabs.add(
            Page::Search(Box::new(Search::new("照片".into(), &prefs))),
            &prefs,
        );
        let second = tabs.add(
            Page::Search(Box::new(Search::new("报告".into(), &prefs))),
            &prefs,
        );
        assert!(tabs.close(0).is_none());
        assert_ne!(first, second);
        assert_eq!(tabs.active().title(), "报告");
        assert!(tabs.close(tabs.active).is_some());
        assert_eq!(tabs.active().id, first);
        assert_eq!(tabs.active().title(), "照片");
        assert!(tabs.close(tabs.active).is_some());
        assert_eq!(tabs.active().id, browse);
    }
}
