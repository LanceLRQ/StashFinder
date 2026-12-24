use crate::{
    index::{self, Source},
    scan,
};
use anyhow::{Context, Result, ensure};
use stashfinder_core::{
    PAGE_BUDGET,
    assets::{Asset, IdentityMatch, Snapshot},
    index::{IndexMode, IndexStatus},
    tasks::{PartitionIndex, TASK_SNAPSHOT_EXPIRED, Task, TaskOverviewPage, TaskOverviewRow},
};
use stashfinder_store::{catalog::Catalog, search::SearchIndex, tasks::Tasks, volume::Volume};
use stashfinder_windows::{ntfs::VolumeReader, volumes};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) type Cache = Arc<Mutex<HashMap<String, Arc<SearchIndex>>>>;
type SourceFactory = dyn Fn(&Asset) -> Result<Box<dyn Source>> + Send + Sync + 'static;
type ScanFactory = dyn Fn(&Asset) -> Result<Box<dyn scan::Source>> + Send + Sync + 'static;

#[derive(Default)]
pub(crate) struct Startup {
    pending: Mutex<Option<HashSet<String>>>,
    changed: Condvar,
}
impl Startup {
    fn begin<'a>(&self, partitions: impl IntoIterator<Item = &'a str>) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(partitions.into_iter().map(str::to_owned).collect());
        self.changed.notify_all();
    }
    fn finish(&self, partition: &str) {
        if let Some(pending) = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            pending.remove(partition);
        }
        self.changed.notify_all();
    }
    pub(crate) fn wait(&self, partition: &str, cancel: &AtomicBool) -> Result<()> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        while pending.as_ref().is_none_or(|ids| ids.contains(partition)) {
            ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
            (pending, _) = self
                .changed
                .wait_timeout(pending, Duration::from_millis(25))
                .unwrap_or_else(|e| e.into_inner());
        }
        ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
        Ok(())
    }
}

pub struct Runner {
    shared: Arc<Shared>,
    worker: Option<thread::JoinHandle<()>>,
}
struct Shared {
    root: PathBuf,
    tasks: Mutex<Result<Tasks, String>>,
    schedule: Mutex<Schedule>,
    pub states: Arc<Mutex<HashMap<String, IndexStatus>>>,
    pub caches: Cache,
    publications: tokio::sync::watch::Sender<u64>,
    startup: Arc<Startup>,
    active: Mutex<HashMap<String, Running>>,
    stop: AtomicBool,
    ready: AtomicBool,
}
struct Running {
    partition: String,
    disk: String,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct Schedule {
    snapshot: Snapshot,
    // Keep each physical disk on the same worker across refreshes and drive-letter changes.
    workers: HashMap<String, usize>,
}

fn eligible(asset: &Asset) -> bool {
    asset.registration.state == "ready"
        && asset.connection == "online"
        && asset.error.is_none()
        && matches!(
            asset
                .registration
                .observation
                .identity
                .filesystem
                .as_deref(),
            Some("NTFS" | "exFAT" | "FAT32")
        )
}

fn runtime_directories(root: &std::path::Path) -> Result<Vec<PathBuf>> {
    let mut paths = vec![root.to_path_buf()];
    if let Some(layout) =
        stashfinder_windows::portable::Layout::discover(&std::env::current_exe()?)?
    {
        let data = layout.root.join("data");
        if std::fs::canonicalize(root)?.starts_with(&data) {
            paths = vec![data];
        } else {
            paths.push(data);
        }
    } else {
        if crate::library::profile_id(root).is_some() {
            let anchor = stashfinder_windows::storage::program_data()?.join("StashFinder");
            if anchor.is_dir() {
                paths.push(anchor);
            }
        }
        let owner_file = root.join("owner.sid");
        let owner = if owner_file.try_exists()? {
            std::fs::read_to_string(owner_file)?
        } else {
            stashfinder_windows::ipc::current_user_sid()?
        };
        paths.extend(stashfinder_windows::storage::desktop_data_directories(
            owner.trim(),
        )?);
    }
    Ok(paths)
}

impl Runner {
    pub(crate) fn root(&self) -> &std::path::Path {
        &self.shared.root
    }

    pub fn start(root: PathBuf) -> Self {
        let excluded = runtime_directories(&root);
        let scan_excluded = excluded
            .as_ref()
            .map(Clone::clone)
            .map_err(ToString::to_string);
        Self::start_with_sources(
            root,
            move |asset| {
                let found = volumes::discover()?;
                let matching = found
                    .iter()
                    .filter(|o| {
                        asset.registration.observation.identity.compare(&o.identity)
                            == IdentityMatch::Same
                    })
                    .collect::<Vec<_>>();
                ensure!(
                    matching.len() == 1 && matching[0].eligible(),
                    "分区已断开、身份变化或无法唯一识别"
                );
                let mut source = VolumeReader::open(&matching[0].candidate_id)?;
                source.exclude_directories(
                    excluded
                        .as_ref()
                        .map_err(|e| anyhow::anyhow!(e.to_string()))?,
                )?;
                ensure!(
                    asset
                        .registration
                        .observation
                        .identity
                        .serial
                        .as_ref()
                        .is_some_and(|s| s.source == "ntfs64"
                            && s.value == format!("{:016x}", source.volume_serial())),
                    "NTFS 序列号与登记不符"
                );
                Ok(Box::new(source))
            },
            move |asset| {
                scan::Native::open_excluding(
                    asset,
                    scan_excluded
                        .as_ref()
                        .map_err(|e| anyhow::anyhow!(e.clone()))?,
                )
            },
        )
    }
    pub fn start_with_source(
        root: PathBuf,
        source: impl Fn(&Asset) -> Result<Box<dyn Source>> + Send + Sync + 'static,
    ) -> Self {
        Self::start_with_sources(root, source, scan::Native::open)
    }
    pub fn start_with_sources(
        root: PathBuf,
        source: impl Fn(&Asset) -> Result<Box<dyn Source>> + Send + Sync + 'static,
        scanner: impl Fn(&Asset) -> Result<Box<dyn scan::Source>> + Send + Sync + 'static,
    ) -> Self {
        let tasks = Tasks::open(&root)
            .and_then(|mut tasks| {
                tasks.recover()?;
                Ok(tasks)
            })
            .map_err(|e| format!("{e:#}"));
        let shared = Arc::new(Shared {
            root,
            tasks: Mutex::new(tasks),
            schedule: Mutex::default(),
            states: Arc::new(Mutex::new(HashMap::new())),
            caches: Arc::new(Mutex::new(HashMap::new())),
            publications: tokio::sync::watch::channel(0).0,
            startup: Arc::new(Startup::default()),
            active: Mutex::default(),
            stop: AtomicBool::new(false),
            ready: AtomicBool::new(false),
        });
        let state = shared.clone();
        let worker = thread::spawn(move || run(state, Box::new(source), Box::new(scanner)));
        Self {
            shared,
            worker: Some(worker),
        }
    }
    pub(crate) fn caches(&self) -> Cache {
        self.shared.caches.clone()
    }
    pub(crate) fn startup(&self) -> Arc<Startup> {
        self.shared.startup.clone()
    }
    pub(crate) fn states(&self) -> Arc<Mutex<HashMap<String, IndexStatus>>> {
        self.shared.states.clone()
    }
    pub fn ready(&self) -> bool {
        self.shared.ready.load(Ordering::Acquire)
    }

    pub async fn wait_for_index_change(&self, after: Option<u64>) -> u64 {
        let mut published = self.shared.publications.subscribe();
        if Some(*published.borrow_and_update()) == after {
            let _ = tokio::time::timeout(Duration::from_millis(1500), published.changed()).await;
        }
        *published.borrow()
    }
    pub fn directory(
        &self,
        request: &stashfinder_core::browse::DirectoryRequest,
    ) -> Result<stashfinder_core::browse::DirectoryPage> {
        let catalog = Catalog::read(&self.shared.root)?;
        let row = catalog.get(&request.partition_id)?;
        ensure!(
            row.filesystem_id == request.filesystem_id
                && matches!(row.state.as_str(), "ready" | "historical"),
            "目录所属文件系统已变化或登记未完成"
        );
        let status = self
            .shared
            .states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&request.partition_id)
            .cloned();
        let syncing_generation = status.and_then(|status| {
            self.shared
                .caches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&request.partition_id)
                .filter(|index| index.is_live_sync(&status))
                .map(|index| index.generation)
        });
        stashfinder_store::browse::read_with_sync(
            &catalog.volume_path(&row.filesystem_id)?,
            request,
            syncing_generation,
        )
    }
    pub fn video_analysis(
        &self,
        reference: &stashfinder_core::file_operations::EntryRef,
        result: Option<stashfinder_core::file_operations::VideoFinding>,
        snapshot: &Snapshot,
    ) -> Result<stashfinder_core::Response> {
        use stashfinder_core::{Response, file_operations::VideoFinding};
        let catalog = Catalog::read(&self.shared.root)?;
        let row = catalog.get(&reference.partition_id)?;
        ensure!(
            row.filesystem_id == reference.filesystem_id && row.state == "ready",
            "分析分区身份已变化"
        );
        let Some(asset) = snapshot.assets.iter().find(|a| {
            a.registration.partition_id == reference.partition_id
                && a.registration.filesystem_id == reference.filesystem_id
                && a.connection == "online"
                && a.error.is_none()
                && snapshot.error.is_none()
        }) else {
            return Ok(Response::AnalysisOffline);
        };
        if result.is_none()
            && self
                .shared
                .active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .any(|task| task.disk == asset.registration.disk_id)
        {
            return Ok(Response::AnalysisBusy);
        }
        let path = catalog.volume_path(&reference.filesystem_id)?;
        if let Some(result) = result {
            stashfinder_store::file_operations::save_video(
                &path,
                reference,
                match result {
                    VideoFinding::Video => Some(true),
                    VideoFinding::Other => Some(false),
                    VideoFinding::Unknown => None,
                },
            )?;
            Ok(Response::Accepted)
        } else {
            let (file, found) =
                stashfinder_store::file_operations::current_video(&path, reference)?;
            Ok(Response::VideoAnalysis {
                file: Box::new(file),
                finding: found.map(|v| {
                    if v {
                        VideoFinding::Video
                    } else {
                        VideoFinding::Other
                    }
                }),
            })
        }
    }
    pub(crate) fn thumbnail_job(
        &self,
        scope: stashfinder_core::file_operations::ThumbnailScope,
    ) -> Result<crate::thumbnails::ThumbnailJob> {
        let catalog = Catalog::read(&self.shared.root)?;
        let row = catalog.get(&scope.partition_id)?;
        ensure!(
            row.filesystem_id == scope.filesystem_id && row.state == "ready",
            "缩略图范围已变化或登记未完成"
        );
        ensure!(
            !scope.analyse || row.observation.identity.filesystem.as_deref() == Some("NTFS"),
            "视频识别需要 NTFS 分区"
        );
        crate::thumbnails::ThumbnailJob::start(catalog.volume_path(&row.filesystem_id)?, scope)
    }
    pub fn observe(&self, snapshot: Snapshot) {
        let active = self.shared.active.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.shared.with_tasks(|tasks| {
            for task in active.values() {
                if snapshot.error.is_some()
                    || !snapshot
                        .assets
                        .iter()
                        .any(|a| a.registration.partition_id == task.partition && eligible(a))
                {
                    task.cancel.store(true, Ordering::Release);
                }
            }
            if !snapshot.busy && snapshot.error.is_none() {
                for task in tasks.list()? {
                    if !matches!(
                        task.state.as_str(),
                        "running"
                            | "queued"
                            | "waiting"
                            | "needs_confirmation"
                            | "failed"
                            | "interrupted"
                    ) {
                        continue;
                    }
                    let asset = snapshot
                        .assets
                        .iter()
                        .find(|a| a.registration.partition_id == task.partition_id);
                    if asset.is_none_or(|a| a.registration.state == "historical") {
                        let reason = if asset.is_some() {
                            "文件系统已归档，不再更新"
                        } else {
                            "分区已移除登记"
                        };
                        tasks.set_state(&task.id, "superseded", Some(reason))?;
                    } else if matches!(task.state.as_str(), "queued" | "waiting")
                        && asset
                            .is_some_and(|a| !a.registration.observation.identity.can_identify())
                    {
                        tasks.set_state(
                            &task.id,
                            "failed",
                            Some(crate::assets::LIMITED_REGISTRATION),
                        )?;
                    }
                }
                for id in tasks.paused_partitions()? {
                    if snapshot.assets.iter().all(|a| {
                        a.registration.partition_id != id || a.registration.state == "historical"
                    }) {
                        tasks.set_paused(&id, false)?;
                    }
                }
            }
            Ok(())
        });
        if !snapshot.busy && snapshot.error.is_none() {
            let registered = |id: &String| {
                snapshot
                    .assets
                    .iter()
                    .any(|asset| asset.registration.partition_id == *id)
            };
            self.shared
                .caches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|id, _| registered(id));
            self.shared
                .states
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|id, _| registered(id));
        }
        let mut schedule = self
            .shared
            .schedule
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut load = [0usize; 2];
        let online: HashSet<_> = snapshot
            .assets
            .iter()
            .filter(|a| eligible(a))
            .map(|a| &a.registration.disk_id)
            .collect();
        for disk in &online {
            if let Some(&worker) = schedule.workers.get(*disk) {
                load[worker] += 1;
            }
        }
        for disk in online {
            schedule.workers.entry(disk.clone()).or_insert_with(|| {
                let worker = usize::from(load[0] > load[1]);
                load[worker] += 1;
                worker
            });
        }
        schedule.snapshot = snapshot;
    }
    pub fn tasks(&self) -> Result<Vec<Task>> {
        self.shared.with_tasks(|t| t.list())
    }
    pub fn enabled(&self) -> Result<bool> {
        self.shared.with_tasks(|t| t.enabled())
    }
    pub fn paused(&self) -> Result<Vec<String>> {
        self.shared.with_tasks(|t| t.paused_partitions())
    }
    pub fn page(
        &self,
        version: Option<u64>,
        offset: usize,
    ) -> Result<stashfinder_core::tasks::TaskPage> {
        self.shared.with_tasks(|t| {
            let revision = t.revision()?;
            ensure!(
                version.is_none_or(|v| v == revision),
                "{TASK_SNAPSHOT_EXPIRED}"
            );
            let mut rows = t.list()?;
            let states = self.shared.states.lock().unwrap_or_else(|e| e.into_inner());
            for row in &mut rows {
                if row.state == "running" {
                    row.phase = states.get(&row.partition_id).map(|s| s.phase.clone());
                }
            }
            ensure!(offset == 0 || offset < rows.len(), "分页位置无效");
            Ok(stashfinder_core::tasks::TaskPage {
                version: revision,
                row: rows.get(offset).cloned(),
                next: (offset + 1 < rows.len()).then_some(offset + 1),
                automatic: t.enabled()?,
                paused: t.paused_partitions()?,
            })
        })
    }
    pub fn set_enabled(&self, value: bool) -> Result<()> {
        self.shared.with_tasks(|t| t.set_enabled(value))
    }
    pub fn overview(&self, version: Option<&str>, offset: usize) -> Result<TaskOverviewPage> {
        self.shared.with_tasks(|tasks| {
            let mut partitions = BTreeMap::new();
            for (id, index) in self
                .shared
                .caches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
            {
                partitions.insert(
                    id.clone(),
                    PartitionIndex {
                        partition_id: id.clone(),
                        paused: false,
                        index_version: Some(format!(
                            "{}:{}:{}",
                            index.generation, index.revision, index.needs_validation
                        )),
                        indexed_at: index.indexed_at,
                        full_at: None,
                        incremental_at: None,
                    },
                );
            }
            for id in tasks.paused_partitions()? {
                partitions
                    .entry(id.clone())
                    .or_insert(PartitionIndex {
                        partition_id: id,
                        paused: false,
                        index_version: None,
                        indexed_at: None,
                        full_at: None,
                        incremental_at: None,
                    })
                    .paused = true;
            }
            for (id, partition) in &mut partitions {
                (partition.full_at, partition.incremental_at) = tasks.index_times(id)?;
            }
            let mut hash = DefaultHasher::new();
            partitions.hash(&mut hash);
            let current_version = format!("{:x}:{:x}", tasks.revision()?, hash.finish());
            ensure!(
                version.is_none_or(|v| v == current_version),
                "{TASK_SNAPSHOT_EXPIRED}"
            );
            let mut entries = tasks.list()?;
            {
                let states = self.shared.states.lock().unwrap_or_else(|e| e.into_inner());
                for task in &mut entries {
                    if task.state == "running" {
                        task.phase = states.get(&task.partition_id).map(|s| s.phase.clone());
                    }
                }
            }
            let total = partitions.len() + entries.len();
            ensure!(offset == 0 || offset < total, "分页位置无效");
            let mut rows = Vec::new();
            let mut size = 0;
            for mut row in partitions
                .into_values()
                .map(TaskOverviewRow::Partition)
                .chain(entries.into_iter().map(TaskOverviewRow::Task))
                .skip(offset)
            {
                let mut bytes = serde_json::to_vec(&row)?.len() + 1;
                if bytes > PAGE_BUDGET - 512
                    && let TaskOverviewRow::Task(task) = &mut row
                    && let Some(error) = &mut task.error
                {
                    error.truncate(error.floor_char_boundary(2048));
                    error.push('…');
                    bytes = serde_json::to_vec(&row)?.len() + 1;
                }
                size += bytes;
                if size > PAGE_BUDGET - 512 {
                    break;
                }
                rows.push(row);
            }
            ensure!(
                offset == total || !rows.is_empty(),
                "任务信息超过单页传输上限"
            );
            let next = offset + rows.len();
            Ok(TaskOverviewPage {
                version: current_version,
                rows,
                next: (next < total).then_some(next),
                automatic: tasks.enabled()?,
            })
        })
    }
    pub fn status(&self, id: &str) -> IndexStatus {
        let mut status = self
            .shared
            .states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .unwrap_or_else(|| IndexStatus {
                phase: if self.ready() {
                    "not_indexed"
                } else {
                    "loading"
                }
                .into(),
                ..Default::default()
            });
        if let Ok(tasks) = self.tasks()
            && let Some(task) = tasks.iter().find(|t| {
                t.partition_id == id
                    && matches!(
                        t.state.as_str(),
                        "queued" | "running" | "waiting" | "needs_confirmation"
                    )
            })
        {
            if task.state == "needs_confirmation" {
                status.journal_missing = task.kind != "rebuild";
                if task.kind == "rebuild" {
                    status.phase = "needs_rebuild".into();
                    status.error.clone_from(&task.error);
                }
            } else {
                status.task_id = Some(task.id.clone());
                if task.state != "running" {
                    status.phase = task.state.clone();
                }
            }
        }
        status
    }
    pub fn scan(&self, partition: &str, mode: IndexMode, snapshot: &Snapshot) -> Result<String> {
        self.queue_index_task(partition, mode, snapshot, false)
    }
    fn queue_index_task(
        &self,
        partition: &str,
        mode: IndexMode,
        snapshot: &Snapshot,
        incremental: bool,
    ) -> Result<String> {
        ensure!(self.ready(), "正在恢复索引状态");
        let asset = snapshot
            .assets
            .iter()
            .find(|a| a.registration.partition_id == partition)
            .context("分区未登记")?;
        ensure!(
            asset.registration.observation.identity.can_identify(),
            "{}",
            crate::assets::LIMITED_REGISTRATION
        );
        ensure!(eligible(asset), "分区未就绪、离线或身份无法确认");
        ensure!(
            matches!(mode, IndexMode::ScanOnly)
                || asset
                    .registration
                    .observation
                    .identity
                    .filesystem
                    .as_deref()
                    == Some("NTFS"),
            "此文件系统只能使用扫描模式"
        );
        self.observe(snapshot.clone());
        let task = self.shared.with_tasks(|tasks| {
            tasks.set_paused(partition, false)?;
            tasks.set_scan_mode(partition, matches!(mode, IndexMode::ScanOnly))?;
            let kind = if incremental {
                "sync"
            } else if matches!(mode, IndexMode::ScanOnly) {
                "scan"
            } else if tasks.rebuild_confirmation_pending(partition)? {
                "rebuild"
            } else {
                "build"
            };
            tasks.enqueue(partition, kind, mode, false)
        })?;
        Ok(task.id)
    }
    pub fn cancel(&self, id: &str) -> Result<()> {
        let active = self.shared.active.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.with_tasks(|t| t.cancel(id))?;
        if let Some(task) = active.get(id) {
            task.cancel.store(true, Ordering::Release);
        }
        Ok(())
    }
    pub fn pause(&self, partition: &str, paused: bool, snapshot: &Snapshot) -> Result<()> {
        ensure!(
            snapshot.assets.iter().any(
                |a| a.registration.partition_id == partition && a.registration.state == "ready"
            ),
            "分区未登记或已归档"
        );
        let active = self.shared.active.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.with_tasks(|t| {
            t.set_paused(partition, paused)?;
            if paused && let Some(task) = active.values().find(|task| task.partition == partition) {
                task.cancel.store(true, Ordering::Release);
            }
            Ok(())
        })
    }
    pub fn retry(&self, id: &str, snapshot: &Snapshot) -> Result<String> {
        let task = self.shared.with_tasks(|t| t.get(id))?;
        ensure!(
            matches!(
                task.state.as_str(),
                "failed" | "cancelled" | "interrupted" | "needs_confirmation"
            ),
            "当前任务不能重试"
        );
        ensure!(
            task.kind != "rebuild" || task.state != "needs_confirmation",
            "请确认重建索引"
        );
        // A previous explicit grant never authorizes recreating a deleted journal.
        let mode = if matches!(task.mode, IndexMode::CreateJournal) {
            IndexMode::Journal
        } else {
            task.mode
        };
        self.queue_index_task(&task.partition_id, mode, snapshot, task.kind == "sync")
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        {
            let active = self.shared.active.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.stop.store(true, Ordering::Release);
            for task in active.values() {
                task.cancel.store(true, Ordering::Release);
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        let caches = self
            .shared
            .caches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for (partition, index) in &caches {
            if Instant::now() >= deadline {
                break;
            }
            if let Ok(volume) = self.shared.load(partition) {
                let _ = index.save_startup_cache(&volume, deadline);
            }
        }
    }
}
impl Shared {
    fn with_tasks<T>(&self, f: impl FnOnce(&mut Tasks) -> Result<T>) -> Result<T> {
        let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        f(guard
            .as_mut()
            .map_err(|e| anyhow::anyhow!("任务库不可用：{e}"))?)
    }
    fn load(&self, partition: &str) -> Result<Volume> {
        let catalog = Catalog::read(&self.root)?;
        let row = catalog.get(partition)?;
        catalog.open_volume(&row)
    }
    fn publish(&self, partition: &str, db: &Volume, startup: bool) -> Result<()> {
        let index = if startup {
            SearchIndex::load_startup(db, &self.stop)?
        } else {
            SearchIndex::load_cancelled(db, &self.stop)?
        };
        let status = db.index_status_with_index(index.as_ref())?;
        self.install_index(partition, status, index);
        Ok(())
    }

    fn install_index(&self, partition: &str, status: IndexStatus, index: Option<SearchIndex>) {
        let published = index.is_some();
        if let Some(index) = index {
            self.caches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(partition.into(), Arc::new(index));
        }
        self.states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(partition.into(), status);
        if published {
            self.publications.send_modify(|version| *version += 1);
        }
    }
}

fn run(shared: Arc<Shared>, factory: Box<SourceFactory>, scan_factory: Box<ScanFactory>) {
    let mut rows = Catalog::read(&shared.root)
        .and_then(|catalog| catalog.list())
        .unwrap_or_default();
    rows.sort_by_key(|row| row.state != "ready");
    shared
        .startup
        .begin(rows.iter().map(|row| row.partition_id.as_str()));
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(3);
    thread::scope(|scope| {
        let load = || {
            while !shared.stop.load(Ordering::Relaxed)
                && let Some(row) = rows.get(next.fetch_add(1, Ordering::Relaxed))
            {
                let result = (|| -> Result<()> {
                    let catalog = Catalog::read(&shared.root)?;
                    let mut db = catalog.open_volume(row)?;
                    if let Some((generation, phase)) = db.latest_generation()? {
                        if phase == "initial_paths" {
                            db.discard_initial(generation, "上次构建中断，将重新建立")?;
                        } else if phase == "building" {
                            db.fail_generation(generation, "上次构建中断，将重新建立")?;
                        }
                    }
                    shared.publish(&row.partition_id, &db, true)
                })();
                if let Err(e) = result {
                    shared
                        .states
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(
                            row.partition_id.clone(),
                            IndexStatus {
                                phase: "failed".into(),
                                error: Some(format!("{e:#}")),
                                ..Default::default()
                            },
                        );
                }
                shared.startup.finish(&row.partition_id);
            }
        };
        for _ in 1..workers.min(rows.len()) {
            scope.spawn(load);
        }
        load();
    });
    shared.ready.store(true, Ordering::Release);
    thread::scope(|scope| {
        scope.spawn(|| run_tasks(&shared, &*factory, &*scan_factory, 1));
        run_tasks(&shared, &*factory, &*scan_factory, 0);
    });
}

fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(5u64.saturating_pow(failures).min(300))
}

fn run_tasks(shared: &Shared, factory: &SourceFactory, scan_factory: &ScanFactory, worker: usize) {
    let mut failures: HashMap<String, (u32, Instant)> = HashMap::new();
    let mut last_check = Instant::now() - Duration::from_secs(3);
    let mut interval = Duration::from_secs(2);
    let mut position = 0usize;
    let mut watchers: HashMap<String, Box<dyn scan::Source>> = HashMap::new();
    let mut observed = HashMap::<String, index::ObservedCursor>::new();
    let mut dirty = HashSet::<String>::new();
    let mut scanned = HashMap::<String, Instant>::new();
    while !shared.stop.load(Ordering::Acquire) {
        let snapshot = {
            let schedule = shared.schedule.lock().unwrap_or_else(|e| e.into_inner());
            let mut snapshot = schedule.snapshot.clone();
            snapshot.assets.retain(|asset| {
                schedule
                    .workers
                    .get(&asset.registration.disk_id)
                    .copied()
                    .unwrap_or(0)
                    == worker
            });
            snapshot
        };
        failures.retain(|id, _| {
            snapshot
                .assets
                .iter()
                .any(|a| a.registration.partition_id == *id && a.connection == "online")
        });
        watchers.retain(|id, _| {
            snapshot.error.is_none()
                && snapshot
                    .assets
                    .iter()
                    .any(|a| a.registration.partition_id == *id && eligible(a))
                && shared
                    .with_tasks(|t| Ok(t.enabled()? && !t.paused(id)?))
                    .unwrap_or(false)
        });
        if snapshot.assets.is_empty() {
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        let selected = shared.with_tasks(|tasks| {
            let enabled = tasks.enabled()?;
            for task in tasks.pending()? {
                if (task.automatic && !enabled) || tasks.paused(&task.partition_id)? {
                    continue;
                }
                let Some(asset) = snapshot
                    .assets
                    .iter()
                    .find(|a| a.registration.partition_id == task.partition_id)
                else {
                    continue;
                };
                if snapshot.error.is_some() || !eligible(asset) {
                    if task.state != "waiting" {
                        tasks.set_state(&task.id, "waiting", Some("等待分区接入且身份确认"))?;
                    }
                    continue;
                }
                return Ok(Some((task, asset.clone())));
            }
            Ok(None)
        });
        let mut selected = selected.unwrap_or(None);
        let mut detected_source = None;
        if selected.is_none()
            && last_check.elapsed() >= interval
            && snapshot.error.is_none()
            && !snapshot.busy
        {
            last_check = Instant::now();
            interval = (interval * 2).min(Duration::from_secs(2));
            let candidates = snapshot
                .assets
                .iter()
                .filter(|a| eligible(a))
                .collect::<Vec<_>>();
            for step in 0..candidates.len() {
                let asset = candidates[(position + step) % candidates.len()];
                let id = &asset.registration.partition_id;
                if failures
                    .get(id)
                    .is_some_and(|(n, at)| at.elapsed() < retry_delay(*n))
                {
                    continue;
                }
                if !shared
                    .with_tasks(|t| Ok(t.enabled()? && !t.paused(id)?))
                    .unwrap_or(false)
                {
                    continue;
                }
                let mut detected_mode = IndexMode::Journal;
                let detected = (|| -> Result<Option<Task>> {
                    let scan_mode = asset
                        .registration
                        .observation
                        .identity
                        .filesystem
                        .as_deref()
                        != Some("NTFS")
                        || shared.with_tasks(|t| t.scan_mode(id))?;
                    if scan_mode {
                        detected_mode = IndexMode::ScanOnly;
                        if !watchers.contains_key(id) {
                            watchers.insert(id.clone(), scan_factory(asset)?);
                            dirty.insert(id.clone());
                            scanned.remove(id);
                        }
                        if watchers.get_mut(id).expect("inserted").changed()? {
                            dirty.insert(id.clone());
                        }
                        if scanned
                            .get(id)
                            .is_some_and(|at| at.elapsed() >= Duration::from_secs(900))
                        {
                            dirty.insert(id.clone());
                        }
                        if dirty.contains(id)
                            && scanned
                                .get(id)
                                .is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
                        {
                            return shared.with_tasks(|t| {
                                t.enqueue(id, "scan", IndexMode::ScanOnly, true).map(Some)
                            });
                        }
                        return Ok(None);
                    }
                    watchers.remove(id);
                    let source = factory(asset)?;
                    let mut db = shared.load(id)?;
                    let active = db.active_generation()?;
                    if let Some(g) = active
                        && index::exclude_runtime_paths(source.as_ref(), &mut db, g)?
                    {
                        shared.publish(id, &db, false)?;
                    }
                    let journal = source.journal()?;
                    let Some(journal) = journal else {
                        if let Some(g) = active {
                            db.mark_stale(g, "USN 日志不可用，等待选择扫描方式或单独授权", true)?;
                            shared
                                .states
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(id.clone(), db.index_status()?);
                        }
                        return shared.with_tasks(|t| {
                            if t.list()?.iter().any(|r| {
                                r.partition_id == *id
                                    && r.state == "needs_confirmation"
                                    && r.kind != "rebuild"
                            }) {
                                return Ok(None);
                            }
                            let task = t.enqueue(id, "build", IndexMode::Journal, true)?;
                            if !task.automatic {
                                return Ok(None);
                            }
                            t.set_state(
                                &task.id,
                                "needs_confirmation",
                                Some("此分区没有 USN 日志"),
                            )?;
                            Ok(None)
                        });
                    };
                    let cursor = active.map(|g| db.cursor(g)).transpose()?.flatten();
                    let pending = shared.with_tasks(|t| t.rebuild_confirmation_pending(id))?;
                    let kind = match cursor {
                        Some(c) if index::cursor_matches_journal(&c, &journal) => {
                            // An unfinished successor does not invalidate the active cursor.
                            let check_changes = !pending
                                && db.latest_generation()?.is_some_and(|(g, phase)| {
                                    Some(g) != active || phase == "ready"
                                });
                            if c.next == journal.next
                                && check_changes
                                && let Some(generation) = active
                                && !db.has_pending_metadata(generation)?
                            {
                                return Ok(None);
                            }
                            if check_changes
                                && !index::has_relevant_changes(
                                    source.as_ref(),
                                    &db,
                                    observed
                                        .entry(asset.registration.filesystem_id.clone())
                                        .or_default(),
                                )?
                            {
                                return Ok(None);
                            }
                            "sync"
                        }
                        Some(_) => "rebuild",
                        None if pending => return Ok(None),
                        None if active.is_some() => "sync",
                        _ => "build",
                    };
                    let task =
                        shared.with_tasks(|t| t.enqueue(id, kind, IndexMode::Journal, true))?;
                    if task.kind == "sync" {
                        detected_source = Some(source);
                    }
                    Ok(Some(task))
                })();
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                match detected {
                    Ok(Some(task)) => {
                        selected = Some((task, asset.clone()));
                        position = (position + step + 1) % candidates.len();
                        break;
                    }
                    Ok(None) => (),
                    Err(e) => {
                        if matches!(detected_mode, IndexMode::ScanOnly) {
                            watchers.remove(id);
                            dirty.insert(id.clone());
                            scanned.remove(id);
                        }
                        {
                            let mut states =
                                shared.states.lock().unwrap_or_else(|e| e.into_inner());
                            let state = states.entry(id.clone()).or_default();
                            state.phase = "failed".into();
                            state.error = Some(format!("{e:#}"));
                        }
                        let count = failures.get(id).map_or(1, |(n, _)| n.saturating_add(1));
                        failures.insert(id.clone(), (count, Instant::now()));
                        let _ = shared.with_tasks(|t| {
                            let kind = if matches!(detected_mode, IndexMode::ScanOnly) {
                                "scan"
                            } else {
                                "sync"
                            };
                            let row = t.enqueue(id, kind, detected_mode, true)?;
                            t.set_state(&row.id, "failed", Some(&format!("{e:#}")))
                        });
                    }
                }
            }
        }
        if let Some((task, asset)) = selected {
            let cancel = Arc::new(AtomicBool::new(false));
            let started = {
                let mut active = shared.active.lock().unwrap_or_else(|e| e.into_inner());
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                shared
                    .with_tasks(|t| {
                        let current = t.get(&task.id)?;
                        if !matches!(current.state.as_str(), "queued" | "waiting")
                            || t.paused(&task.partition_id)?
                            || (task.automatic && !t.enabled()?)
                        {
                            return Ok(false);
                        }
                        t.set_state(&task.id, "running", None)?;
                        active.insert(
                            task.id.clone(),
                            Running {
                                partition: task.partition_id.clone(),
                                disk: asset.registration.disk_id.clone(),
                                cancel: cancel.clone(),
                            },
                        );
                        Ok(true)
                    })
                    .unwrap_or(false)
            };
            if !started {
                continue;
            }
            {
                let mut states = shared.states.lock().unwrap_or_else(|e| e.into_inner());
                let status = states.entry(task.partition_id.clone()).or_default();
                status.phase = if task.kind == "sync" {
                    "syncing"
                } else {
                    "building"
                }
                .into();
                status.error = None;
            }
            let result = (|| -> Result<()> {
                let catalog = Catalog::read(&shared.root)?;
                let current = catalog.get(&task.partition_id)?;
                ensure!(
                    current.state == "ready"
                        && current.filesystem_id == asset.registration.filesystem_id,
                    "登记已变化"
                );
                let mut db = shared.load(&task.partition_id)?;
                let result = if matches!(task.mode, IndexMode::ScanOnly) {
                    let id = &task.partition_id;
                    if !watchers.contains_key(id) {
                        watchers.insert(id.clone(), scan_factory(&asset)?);
                    }
                    let watcher = watchers.get_mut(id).expect("inserted");
                    scanned.insert(id.clone(), Instant::now());
                    shared
                        .states
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .entry(id.clone())
                        .or_default()
                        .phase = "scanning".into();
                    let result = if asset
                        .registration
                        .observation
                        .identity
                        .filesystem
                        .as_deref()
                        == Some("NTFS")
                    {
                        let source = factory(&asset)?;
                        watcher.changed()?;
                        index::build_checked(
                            source.as_ref(),
                            &mut db,
                            IndexMode::ScanOnly,
                            &cancel,
                            &mut |_| {},
                            &mut || {
                                watcher.verify()?;
                                ensure!(!watcher.changed()?, "扫描期间发生变化，需要重新校验");
                                Ok(())
                            },
                        )
                        .map(Some)
                    } else {
                        scan::build(watcher.as_mut(), &mut db, &cancel).map(|_| None)
                    };
                    if result.is_ok() {
                        dirty.remove(id);
                    } else {
                        watchers.remove(id);
                        dirty.insert(id.clone());
                    }
                    result
                } else if task.kind == "sync" {
                    // Only reuse within this turn. synchronize verifies the volume again.
                    let source = detected_source.map_or_else(|| factory(&asset), Ok)?;
                    let cached = shared
                        .caches
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&task.partition_id)
                        .cloned();
                    if cached.is_some() {
                        db.track_file_changes();
                    }
                    match index::synchronize(source.as_ref(), &mut db, &cancel) {
                        Ok(false) if cached.is_some() => {
                            shared.install_index(
                                &task.partition_id,
                                db.index_status_with_index(cached.as_deref())?,
                                None,
                            );
                            return Ok(());
                        }
                        Ok(_) => match cached {
                            Some(index) => index.refresh_files(&db),
                            None => Ok(None),
                        },
                        Err(error) => {
                            if !error.is::<index::JournalMissing>()
                                && !error.is::<index::JournalCursorInvalid>()
                                && let Some(index) = cached
                                && let Ok(Some(stale)) = index.after_sync_failure(&db)
                            {
                                let status = db.index_status_with_index(Some(&stale))?;
                                shared.install_index(&task.partition_id, status, Some(stale));
                                return Err(error);
                            }
                            Err(error)
                        }
                    }
                } else {
                    let source = factory(&asset)?;
                    let mode = if task.automatic && task.kind == "rebuild" {
                        let generation =
                            db.active_generation()?.ok_or(index::JournalCursorInvalid)?;
                        let cursor = db.cursor(generation)?.ok_or(index::JournalCursorInvalid)?;
                        match source.journal()? {
                            Some(journal) if index::cursor_matches_journal(&cursor, &journal) => {
                                shared.publish(&task.partition_id, &db, false)?;
                                shared.with_tasks(|t| {
                                    if t.get(&task.id)?.state == "running" {
                                        t.set_state(&task.id, "superseded", None)?;
                                    }
                                    Ok(())
                                })?;
                                return Ok(());
                            }
                            Some(_) => {
                                db.mark_stale(
                                    generation,
                                    &index::JournalCursorInvalid.to_string(),
                                    true,
                                )?;
                                Ok(IndexMode::Journal)
                            }
                            None => Err(index::JournalMissing.into()),
                        }
                    } else {
                        Ok(task.mode)
                    };
                    mode.and_then(|mode| {
                        index::build_registered(
                            source.as_ref(),
                            &mut db,
                            mode,
                            &cancel,
                            &mut |phase| {
                                let mut states =
                                    shared.states.lock().unwrap_or_else(|e| e.into_inner());
                                let state = states.entry(task.partition_id.clone()).or_default();
                                state.phase = phase.into();
                                state.error = None;
                            },
                            |mut diagnostic| {
                                diagnostic["task_id"] = serde_json::json!(task.id);
                                diagnostic["partition_id"] = serde_json::json!(task.partition_id);
                                diagnostic["finished_unix_seconds"] =
                                    serde_json::json!(stashfinder_core::assets::now());
                                let last_fallback = diagnostic
                                    .get("fallback_reason")
                                    .map(|_| "last-first-index-fallback.json");
                                for name in
                                    ["last-first-index.json"].into_iter().chain(last_fallback)
                                {
                                    let result = (|| -> Result<()> {
                                        let mut file =
                                            tempfile::NamedTempFile::new_in(&shared.root)?;
                                        serde_json::to_writer_pretty(&mut file, &diagnostic)?;
                                        file.persist(shared.root.join(name))?;
                                        Ok(())
                                    })();
                                    if let Err(error) = result {
                                        eprintln!("cannot save {name}: {error:#}");
                                    }
                                }
                            },
                        )
                        .map(Some)
                    })
                };
                if result
                    .as_ref()
                    .is_err_and(|e| e.is::<index::JournalMissing>())
                    && let Some(g) = db.active_generation()?
                {
                    db.mark_stale(g, "USN 日志不可用，等待选择扫描方式或单独授权", true)?;
                }
                if task.automatic
                    && task.kind == "rebuild"
                    && let Err(error) = &result
                    && error.is::<index::JournalCursorInvalid>()
                    && let Some(g) = db.active_generation()?
                {
                    db.mark_stale(g, &error.to_string(), true)?;
                }
                match result {
                    Ok(Some(index)) => {
                        let status = db.index_status_with_index(Some(&index))?;
                        shared.install_index(&task.partition_id, status, Some(index));
                        Ok(())
                    }
                    result => {
                        shared.publish(&task.partition_id, &db, false)?;
                        result.map(drop)
                    }
                }
            })();
            let mut active = shared.active.lock().unwrap_or_else(|e| e.into_inner());
            let _ = shared.with_tasks(|t| {
                if matches!(t.get(&task.id)?.state.as_str(), "cancelled" | "superseded") {
                    return Ok(());
                }
                if cancel.load(Ordering::Acquire) {
                    return t.set_state(&task.id, "waiting", Some("已暂停，从已提交边界恢复"));
                }
                match &result {
                    Ok(()) => {
                        failures.remove(&task.partition_id);
                        if task.kind == "sync" {
                            last_check = Instant::now();
                            interval = Duration::from_millis(500);
                        }
                        let catching_up = shared
                            .states
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&task.partition_id)
                            .is_some_and(|s| s.phase == "syncing");
                        t.set_state(
                            &task.id,
                            if catching_up { "queued" } else { "completed" },
                            None,
                        )
                    }
                    Err(e) if e.is::<index::JournalMissing>() => {
                        failures.remove(&task.partition_id);
                        let kind = if task.kind == "rebuild" {
                            "build"
                        } else {
                            &task.kind
                        };
                        t.require_confirmation(&task.id, kind, &e.to_string())
                    }
                    Err(e)
                        if e.is::<index::JournalCursorInvalid>()
                            && (task.kind == "sync"
                                || (task.automatic && task.kind == "rebuild")) =>
                    {
                        failures.remove(&task.partition_id);
                        t.require_confirmation(&task.id, "rebuild", &e.to_string())
                    }
                    Err(e) => {
                        {
                            let mut states =
                                shared.states.lock().unwrap_or_else(|e| e.into_inner());
                            let status = states.entry(task.partition_id.clone()).or_default();
                            status.phase = "failed".into();
                            status.error = Some(format!("{e:#}"));
                        }
                        let count = failures
                            .get(&task.partition_id)
                            .map_or(1, |(n, _)| n.saturating_add(1));
                        failures.insert(task.partition_id.clone(), (count, Instant::now()));
                        t.set_state(&task.id, "failed", Some(&format!("{e:#}")))
                    }
                }
            });
            active.remove(&task.id);
        } else {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn automatic_retries_continue_after_three_failures_with_bounded_delay() {
        for (attempt, seconds) in [(1, 5), (2, 25), (3, 125), (4, 300), (u32::MAX, 300)] {
            assert_eq!(retry_delay(attempt), Duration::from_secs(seconds));
        }
    }

    #[test]
    fn search_waits_only_for_its_partition_and_can_cancel() {
        let startup = Startup::default();
        startup.begin(["C", "D"]);
        startup.finish("C");
        let cancel = AtomicBool::new(false);
        startup.wait("C", &cancel).unwrap();
        startup.wait("registered-later", &cancel).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                cancel.store(true, Ordering::Release);
            });
            assert!(startup.wait("D", &cancel).is_err());
        });
        startup.finish("D");
        startup.wait("D", &AtomicBool::new(false)).unwrap();
    }
}
