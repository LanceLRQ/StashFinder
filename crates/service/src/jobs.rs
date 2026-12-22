use anyhow::{Context, Result, ensure};
use stashfinder_core::{
    PAGE_BUDGET, SEARCH_CATALOG_LOADING, SEARCH_SNAPSHOT_EXPIRED,
    assets::{Asset, Snapshot},
    index::*,
    search::{Query, QueryOptions},
};
use stashfinder_store::{
    catalog::Catalog,
    search::{
        SearchIndex,
        query::{LiveSearch, ResultSet, Source},
    },
};
use stashfinder_windows::{ipc::allocate_operation_id, portable::Process};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::sync::Notify;
const MAX_SEARCH_SNAPSHOTS: usize = 64;

struct SearchJob {
    id: u64,
    query: Query,
    options: QueryOptions,
    assets: Vec<Asset>,
    cancel: Arc<AtomicBool>,
    filesystem_id: Option<String>,
}
#[derive(Default)]
struct SearchState {
    owner: Option<Process>,
    cancel: Arc<AtomicBool>,
    finished: Arc<Notify>,
    partitions: Vec<String>,
    done: bool,
    result: Option<Arc<ResultSet>>,
    error: Option<String>,
    unavailable: Vec<String>,
}
#[derive(Default)]
struct Mailbox {
    jobs: VecDeque<SearchJob>,
    searches: HashMap<u64, SearchState>,
    stop: bool,
}
pub struct Indexes {
    selection: Mutex<crate::file_operations::Selection>,
    pub runner: crate::supervisor::Runner,
    mailbox: Arc<(Mutex<Mailbox>, Condvar)>,
}
impl Indexes {
    pub fn start(root: PathBuf) -> Self {
        let selection = Mutex::new(crate::file_operations::Selection::new(root.clone()));
        let runner = crate::supervisor::Runner::start(root.clone());
        let caches = runner.caches();
        let states = runner.states();
        let startup = runner.startup();
        let mailbox = Arc::new((Mutex::new(Mailbox::default()), Condvar::new()));
        let work_mailbox = mailbox.clone();
        // A duplicate search must not block ordinary lookups in other windows.
        let work = move |ordinary: bool| {
            let mut live = LiveSearch::default();
            loop {
                let job = {
                    let (lock, wake) = &*work_mailbox;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if state.stop {
                            return;
                        }
                        if let Some(i) = state
                            .jobs
                            .iter()
                            .position(|job| job.query.duplicate().is_empty() == ordinary)
                        {
                            break state.jobs.remove(i).expect("queued job");
                        }
                        state = wake.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let mut unavailable = Vec::new();
                let result = (|| -> Result<Arc<ResultSet>> {
                    let catalog = Catalog::read(&root)?;
                    let mut sources = Vec::new();
                    for asset in job.assets {
                        ensure!(!job.cancel.load(Ordering::Relaxed), "搜索已取消");
                        let partition = &asset.registration.partition_id;
                        if let Some(filesystem) = &job.filesystem_id {
                            ensure!(
                                catalog.get(partition)?.filesystem_id == *filesystem,
                                "书签的搜索范围已失效，请重新选择分区范围"
                            );
                        }
                        startup.wait(partition, &job.cancel)?;
                        let index = (|| -> Result<Option<Arc<SearchIndex>>> {
                            if asset.error.is_some() {
                                catalog.health(&asset.registration.filesystem_id)?;
                            }
                            if let Some(index) = caches
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get(partition)
                                .cloned()
                            {
                                return Ok(Some(index));
                            }
                            let row = catalog.get(partition)?;
                            ensure!(
                                row.filesystem_id == asset.registration.filesystem_id,
                                "搜索分区的文件系统已变化"
                            );
                            let db = catalog.open_volume(&row)?;
                            let index =
                                SearchIndex::load_cancelled(&db, &job.cancel)?.map(Arc::new);
                            Ok(index.map(|index| {
                                caches
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .entry(partition.clone())
                                    .or_insert(index)
                                    .clone()
                            }))
                        })();
                        let source = index.and_then(|index| {
                            let Some(index) = index else { return Ok(None) };
                            let needs_validation = index.needs_validation
                                || states
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .get(partition)
                                    .is_some_and(|s| s.phase != "ready" && !index.is_live_sync(s));
                            let video_results = if !job.query.uses_video() {
                                Default::default()
                            } else {
                                stashfinder_store::file_operations::video_results(
                                    &catalog.volume_path(&asset.registration.filesystem_id)?,
                                    index.generation,
                                )?
                            };
                            Ok(Some(Source {
                                video_results,
                                id: partition.clone(),
                                name: asset.registration.name.clone(),
                                filesystem: asset.registration.filesystem_id.clone(),
                                connection: asset.connection.clone(),
                                mounts: if asset.connection == "online" {
                                    asset.mounts.clone()
                                } else {
                                    vec![]
                                },
                                index,
                                needs_validation,
                            }))
                        });
                        match source {
                            Ok(Some(source)) => {
                                if source.index.partial {
                                    unavailable.push(format!("{}：部分索引", source.name));
                                } else if source.needs_validation {
                                    unavailable.push(format!("{}：索引待校验", source.name));
                                }
                                sources.push(source);
                            }
                            Ok(None) => unavailable
                                .push(format!("{}：尚无可搜索索引", asset.registration.name)),
                            Err(e) => {
                                unavailable.push(format!("{}：{e:#}", asset.registration.name))
                            }
                        }
                    }
                    live.run(sources, job.query, job.options, &job.cancel)
                })();
                let mut state = work_mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(current) = state.searches.get_mut(&job.id) {
                    current.done = true;
                    match result {
                        Ok(result) => current.result = Some(result),
                        Err(error) => current.error = Some(format!("{error:#}")),
                    }
                    current.unavailable = unavailable;
                    current.finished.notify_waiters();
                }
            }
        };
        for ordinary in [true, false] {
            let worker = work.clone();
            thread::spawn(move || worker(ordinary));
        }
        Self {
            selection,
            runner,
            mailbox,
        }
    }
    pub fn scan(&self, partition: &str, mode: IndexMode, snapshot: &Snapshot) -> Result<()> {
        self.runner.scan(partition, mode, snapshot).map(|_| ())
    }
    pub fn selection_begin(
        &self,
        origin: stashfinder_core::file_operations::SelectionOrigin,
        snapshot: &Snapshot,
    ) -> Result<u64> {
        self.begin_selection(origin, snapshot, false)
    }
    pub fn selection_begin_records(
        &self,
        origin: stashfinder_core::file_operations::SelectionOrigin,
        snapshot: &Snapshot,
    ) -> Result<u64> {
        self.begin_selection(origin, snapshot, true)
    }
    fn begin_selection(
        &self,
        origin: stashfinder_core::file_operations::SelectionOrigin,
        snapshot: &Snapshot,
        records_only: bool,
    ) -> Result<u64> {
        let query = if let stashfinder_core::file_operations::SelectionOrigin::Search {
            id, ..
        } = &origin
        {
            let mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
            let state = mailbox.searches.get(id).context(SEARCH_SNAPSHOT_EXPIRED)?;
            ensure!(state.done, "搜索尚未完成");
            Some(
                state
                    .result
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("搜索结果不可用"))?,
            )
        } else {
            None
        };
        let id = allocate_operation_id()?;
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin(id, origin, query, snapshot, records_only)
    }
    pub fn selection_add(
        &self,
        id: u64,
        chunk: stashfinder_core::file_operations::SelectionChunk,
    ) -> Result<()> {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add(id, chunk)
    }
    pub fn selection_seal(&self, id: u64) -> Result<usize> {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seal(id)
    }
    pub fn selection_page(
        &self,
        id: u64,
        offset: usize,
        snapshot: &Snapshot,
    ) -> Result<stashfinder_core::file_operations::SelectionPage> {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .page(id, offset, snapshot)
    }
    pub fn selection_cancel(&self, id: u64) {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel(id);
    }
    pub fn selection_destination(
        &self,
        reference: &stashfinder_core::file_operations::EntryRef,
        snapshot: &Snapshot,
    ) -> Result<stashfinder_core::file_operations::PreparedTarget> {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .destination(reference, snapshot)
    }
    pub fn thumbnail_review(
        &self,
        proofs: &[stashfinder_core::file_operations::ThumbnailProof],
        snapshot: &Snapshot,
    ) -> Result<Vec<Option<bool>>> {
        anyhow::ensure!((1..=256).contains(&proofs.len()), "缩略图检查批次无效");
        let status = self.status(&proofs[0].partition_id);
        if status.phase != "ready"
            || status.error.is_some()
            || status.journal_missing
            || status.active_generation != status.generation
        {
            return Ok(vec![None; proofs.len()]);
        }
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .thumbnail_review(proofs, snapshot)
    }
    pub fn selection_inspect(
        &self,
        reference: &stashfinder_core::file_operations::EntryRef,
        snapshot: &Snapshot,
    ) -> Result<stashfinder_core::file_operations::VisualRecord> {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .inspect(reference, snapshot, None)
    }
    pub fn selection_preview(
        &self,
        reference: &stashfinder_core::file_operations::EntryRef,
        expected: &SearchRow,
        snapshot: &Snapshot,
    ) -> Result<stashfinder_core::file_operations::VisualRecord> {
        self.selection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .inspect(reference, snapshot, Some(expected))
    }
    pub fn status(&self, partition: &str) -> IndexStatus {
        self.runner.status(partition)
    }
    pub fn observe(&self, snapshot: Snapshot) {
        if !snapshot.busy && snapshot.error.is_none() {
            let mut mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
            mailbox.searches.retain(|_, state| {
                let registered = state.partitions.iter().all(|id| {
                    snapshot
                        .assets
                        .iter()
                        .any(|a| a.registration.partition_id == *id)
                });
                if !registered {
                    state.cancel.store(true, Ordering::Release);
                    state.finished.notify_waiters();
                }
                registered
            });
            mailbox
                .jobs
                .retain(|job| !job.cancel.load(Ordering::Acquire));
        }
        self.runner.observe(snapshot);
    }
    pub fn search(&self, request: SearchRequest, snapshot: &Snapshot) -> Result<u64> {
        self.search_for_client(request, snapshot, None)
    }
    pub(crate) fn search_for_client(
        &self,
        request: SearchRequest,
        snapshot: &Snapshot,
        owner: Option<Process>,
    ) -> Result<u64> {
        ensure!(
            snapshot.error.is_none() || snapshot.discovery_failed,
            "资产目录不可用：{}",
            snapshot.error.as_deref().unwrap_or_default()
        );
        ensure!(
            !request.options.online_only || !request.options.offline_only,
            "仅在线和仅离线不能同时启用"
        );
        ensure!(
            !(request.options.online_only || request.options.offline_only)
                || !snapshot.discovery_failed,
            "设备发现失败，无法确认分区连接状态，请刷新设备或取消在线和离线筛选"
        );
        ensure!(
            !snapshot.busy || !snapshot.assets.is_empty(),
            SEARCH_CATALOG_LOADING
        );
        let mut assets = snapshot.assets.clone();
        let query = Query::compile(&request.text, request.names_only, &request.options)?;
        ensure!(request.partitions.len() <= 4096, "分区筛选过多");
        if let Some(filesystem) = &request.filesystem_id {
            ensure!(
                matches!(request.partitions.as_slice(), [partition] if
                    assets.iter().any(|a| a.registration.partition_id == *partition &&
                        a.registration.filesystem_id == *filesystem)),
                "书签的搜索范围已失效，请重新选择分区范围"
            );
        }
        ensure!(
            request
                .partitions
                .iter()
                .all(|id| assets.iter().any(|a| a.registration.partition_id == *id)),
            "搜索分区未登记"
        );
        if let Some(scope) = &request.options.scope {
            ensure!(
                assets
                    .iter()
                    .any(|a| a.registration.partition_id == scope.partition_id),
                "搜索目录分区未登记"
            );
        }
        if let [id] = request.partitions.as_slice()
            && let Some(asset) = assets.iter().find(|a| a.registration.partition_id == *id)
        {
            ensure!(
                request.options.include_history || asset.registration.state != "historical",
                "这是历史分区，请启用「包含历史记录」"
            );
            ensure!(
                !request.options.online_only || asset.connection == "online",
                "所选分区未确认在线，请取消「仅在线」"
            );
            ensure!(
                !request.options.offline_only || asset.connection == "offline",
                "所选分区并非已确认离线，请取消「仅离线」"
            );
        }
        assets.retain(|a| {
            (request.partitions.is_empty()
                || request.partitions.contains(&a.registration.partition_id))
                && (request.options.include_history || a.registration.state != "historical")
                && (!request.options.online_only || a.connection == "online")
                && (!request.options.offline_only || a.connection == "offline")
        });
        assets.sort_by(|a, b| {
            a.registration
                .partition_id
                .cmp(&b.registration.partition_id)
        });
        let id = allocate_operation_id()?;
        let cancel = Arc::new(AtomicBool::new(false));
        let mut mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = request.replaces {
            mailbox.cancel(previous);
        }
        if mailbox.searches.len() >= MAX_SEARCH_SNAPSHOTS {
            mailbox.reap_exited_clients();
        }
        ensure!(
            mailbox.searches.len() < MAX_SEARCH_SNAPSHOTS,
            "搜索快照过多，请关闭不需要的搜索标签页"
        );
        mailbox.searches.insert(
            id,
            SearchState {
                owner,
                cancel: cancel.clone(),
                partitions: assets
                    .iter()
                    .map(|a| a.registration.partition_id.clone())
                    .collect(),
                ..Default::default()
            },
        );
        mailbox.jobs.push_back(SearchJob {
            id,
            query,
            options: *request.options,
            filesystem_id: request.filesystem_id,
            assets,
            cancel,
        });
        self.mailbox.1.notify_all();
        Ok(id)
    }
    pub(crate) fn reap_exited_clients(&self) {
        self.mailbox
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reap_exited_clients();
    }
    pub fn cancel_search(&self, id: u64) {
        let mut mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        mailbox.cancel(id);
    }
    pub(crate) async fn wait_batch(
        &self,
        id: u64,
        offset: usize,
        limit: usize,
        wait: Duration,
    ) -> Result<SearchPage> {
        ensure!((1..=100).contains(&limit), "搜索页大小无效");
        let finished = {
            let mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
            let state = mailbox.searches.get(&id).context(SEARCH_SNAPSHOT_EXPIRED)?;
            // Register before releasing the lock so completion or cancellation cannot be missed.
            (!state.done).then(|| state.finished.clone().notified_owned())
        };
        if let Some(finished) = finished {
            let _ = tokio::time::timeout(wait, finished).await;
        }
        self.batch(id, offset, limit)
    }
    #[cfg(test)]
    pub(crate) fn insert_pending_for_test(&self, id: u64) {
        self.mailbox
            .0
            .lock()
            .unwrap()
            .searches
            .insert(id, SearchState::default());
    }
    pub fn page(&self, id: u64, offset: usize) -> Result<SearchPage> {
        let mut page = self.batch(id, offset, 1)?;
        page.row = page.rows.pop();
        Ok(page)
    }
    pub fn reselect(&self, id: u64, previous: u64, offset: usize) -> Result<Option<usize>> {
        let (result, previous) = {
            let mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
            let get = |id| {
                mailbox
                    .searches
                    .get(&id)
                    .and_then(|state| state.result.clone())
                    .context("搜索结果不可用")
            };
            (get(id)?, get(previous)?)
        };
        result.reselect(&previous, offset)
    }
    pub fn batch(&self, id: u64, offset: usize, limit: usize) -> Result<SearchPage> {
        let mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        let state = mailbox.searches.get(&id).context(SEARCH_SNAPSHOT_EXPIRED)?;
        ensure!((1..=100).contains(&limit), "搜索页大小无效");
        let result = state.result.clone();
        let mut page = SearchPage {
            id,
            done: state.done,
            row: None,
            rows: vec![],
            total: result.as_ref().map_or(0, |r| r.len()),
            groups: result.as_ref().map_or(0, |r| r.groups),
            missing: result.as_ref().map_or(0, |r| r.missing),
            next: None,
            more: false,
            error: state.error.clone(),
            unavailable: vec![],
        };
        let mut bytes = 0;
        for value in &state.unavailable {
            let value = value.chars().take(512).collect::<String>();
            if bytes + value.len() > 4096 {
                page.unavailable
                    .push("更多分区未能参与搜索，请在概览检查".into());
                break;
            }
            bytes += value.len();
            page.unavailable.push(value);
        }
        drop(mailbox);
        if let Some(result) = result {
            let rows = result.page(offset, limit)?;
            let mut size = serde_json::to_vec(&page)?.len();
            for row in rows {
                let bytes = serde_json::to_vec(&row)?.len();
                if !page.rows.is_empty() && size + bytes + 1 > PAGE_BUDGET - 256 {
                    break;
                }
                size += bytes + 1;
                page.rows.push(row);
            }
            page.next = (offset + page.rows.len() < page.total).then_some(offset + page.rows.len());
            page.more = page.next.is_some();
        }
        Ok(page)
    }
}
impl Mailbox {
    fn reap_exited_clients(&mut self) {
        // Only a signalled process handle proves exit. A closed request pipe does not.
        let exited = self
            .searches
            .iter()
            .filter_map(|(&id, state)| state.owner.as_ref()?.wait(0).ok()?.then_some(id))
            .collect::<Vec<_>>();
        for id in exited {
            self.cancel(id);
        }
    }
    fn cancel(&mut self, id: u64) {
        if let Some(state) = self.searches.remove(&id) {
            state.cancel.store(true, Ordering::Release);
            state.finished.notify_waiters();
            self.jobs.retain(|job| job.id != id);
        }
    }
}
impl Drop for Indexes {
    fn drop(&mut self) {
        let mut mailbox = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        mailbox.stop = true;
        for state in mailbox.searches.values() {
            state.cancel.store(true, Ordering::Release);
        }
        self.mailbox.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[cfg(feature = "query-bench")]
    #[test]
    fn ordinary_query_finishes_while_duplicate_groups_are_still_building() -> Result<()> {
        use stashfinder_core::assets::*;
        use std::time::Instant;
        let dir = tempfile::tempdir()?;
        let mut catalog = Catalog::open(dir.path())?;
        let disk = Observation {
            candidate_id: "fixture".into(),
            disk_number: None,
            model: None,
            disk_bytes: None,
            partition_bytes: None,
            volume_label: None,
            mounts: vec![],
            capacity: None,
            error: None,
            identity: Identity {
                layout: Layout::Gpt {
                    disk: "disk".into(),
                    partition: "fixture".into(),
                },
                filesystem: Some("NTFS".into()),
                serial: Some(Serial {
                    source: "ntfs64".into(),
                    value: "1".into(),
                }),
            },
        };
        let registration = catalog.prepare(&disk, "fixture")?;
        catalog.finish(&registration.partition_id)?;
        let jobs = Indexes::start(dir.path().to_owned());
        let mut snapshot = Snapshot::default();
        let sources = stashfinder_store::search::query::synthetic_sources(1_000_000);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !jobs.runner.ready() {
            ensure!(Instant::now() < deadline, "index startup timed out");
            thread::sleep(Duration::from_millis(10));
        }
        for source in sources {
            let mut row = registration.clone();
            row.partition_id = source.id.clone();
            row.filesystem_id = source.filesystem;
            row.state = "ready".into();
            jobs.runner
                .caches()
                .lock()
                .unwrap()
                .insert(source.id, source.index);
            snapshot.assets.push(Asset {
                registration: row,
                connection: "offline".into(),
                mounts: vec![],
                error: None,
                capacity_error: None,
            });
        }
        let start = |text: &str| {
            jobs.search(
                SearchRequest {
                    text: text.into(),
                    names_only: false,
                    partitions: vec![],
                    replaces: None,
                    filesystem_id: None,
                    options: Default::default(),
                },
                &snapshot,
            )
        };
        let timer = Instant::now();
        let heavy = start("dupe:name;size")?;
        let quick = start("rare-00000001")?;
        let wait = |id| -> Result<usize> {
            loop {
                let page = jobs.page(id, 0)?;
                if page.done {
                    return Ok(page.total);
                }
                ensure!(timer.elapsed() < Duration::from_secs(30), "query timed out");
                thread::sleep(Duration::from_millis(2));
            }
        };
        assert_eq!(wait(quick)?, 1);
        let elapsed = timer.elapsed();
        let blocked = jobs.page(heavy, 0)?.done;
        assert_eq!(wait(heavy)?, 999_999);
        eprintln!(
            "ordinary query {elapsed:?}, both queries {:?}",
            timer.elapsed()
        );
        assert!(!blocked, "ordinary query waited for all duplicate groups");
        Ok(())
    }

    #[tokio::test]
    async fn waiters_receive_completion_and_cancellation_without_polling() {
        let dir = tempfile::tempdir().unwrap();
        let indexes = Indexes::start(dir.path().to_owned());
        for (id, cancelled) in [(1, false), (2, true)] {
            indexes
                .mailbox
                .0
                .lock()
                .unwrap()
                .searches
                .insert(id, SearchState::default());
            let wait = indexes.wait_batch(id, 0, 32, Duration::from_secs(1));
            let change = async {
                tokio::task::yield_now().await;
                if cancelled {
                    indexes.cancel_search(id);
                } else {
                    let mut mailbox = indexes.mailbox.0.lock().unwrap();
                    let state = mailbox.searches.get_mut(&id).unwrap();
                    state.done = true;
                    state.finished.notify_waiters();
                }
            };
            let (page, ()) = tokio::time::timeout(Duration::from_millis(500), async {
                tokio::join!(wait, change)
            })
            .await
            .unwrap();
            if cancelled {
                assert!(page.is_err());
            } else {
                assert!(page.unwrap().done);
            }
        }
    }

    #[test]
    fn replacing_a_query_releases_its_snapshot_and_leaves_other_tabs_alone() {
        let dir = tempfile::tempdir().unwrap();
        let indexes = Indexes::start(dir.path().to_owned());
        indexes.insert_pending_for_test(100);
        indexes.insert_pending_for_test(200);
        let id = indexes
            .search(
                SearchRequest {
                    text: "latest".into(),
                    names_only: false,
                    partitions: vec![],
                    replaces: Some(100),
                    filesystem_id: None,
                    options: Default::default(),
                },
                &Snapshot::default(),
            )
            .unwrap();
        assert!(indexes.batch(100, 0, 32).is_err());
        assert!(indexes.batch(200, 0, 32).is_ok());
        assert!(indexes.batch(id, 0, 32).is_ok());
    }
}
