use super::*;
use crate::native::files::{choice_label, set_row_state};
use anyhow::bail;
use stashfinder_core::{
    assets::{Asset, Candidate, Observation},
    index::IndexMode,
    tasks::{PartitionIndex, TASK_SNAPSHOT_EXPIRED, TaskOverviewRow},
};

const RENAME: usize = 300;
const REMOVE: usize = 301;
const RETRY_ASSET: usize = 302;
pub(super) const INDEX: usize = 303;
pub(super) const CANCEL_TASK: usize = 304;
pub(super) const RETRY_TASK: usize = 305;
const PAUSE: usize = 306;
pub(super) const RESUME: usize = 307;
pub(super) const TASK_FILTER: usize = 308;
const TASK_DETAIL: usize = 309;
pub(super) const ANALYZE: usize = 310;
pub(super) const REPORT: usize = 311;
pub(super) const CANCEL_OPERATION: usize = 312;
pub(super) const BATCH: usize = 313;
const TASK_CHOOSE: usize = 314;
pub(super) const TASK_GROUP_FIRST: usize = 315;
pub(super) const TASK_PARTITION: usize = 319;
pub(super) const TASK_GROUPS: [&str; 4] = ["最近动态", "当前", "需处理", "历史"];
const RECENT_TASK_LIMIT: usize = 5;
pub(super) const ASSET_MENU: &[(usize, &str)] = &[
    (files::OPEN, "浏览所选分区"),
    (REGISTER, "登记分区…"),
    (INDEX, "索引设置…"),
    (CANCEL_TASK, "取消索引"),
    (RETRY_ASSET, "重试初始化"),
    (ANALYZE, "分析文件…"),
    (RENAME, "重命名…"),
    (REMOVE, "移除登记…"),
    (REFRESH_DEVICES, "刷新设备"),
];
pub(super) const TASK_MENU: &[(usize, &str)] = &[
    (TASK_FILTER, "任务分类与分区…"),
    (TASK_DETAIL, "任务详情…"),
    (CANCEL_TASK, "取消任务"),
    (RETRY_TASK, "重试任务"),
    (PAUSE, "暂停分区"),
    (RESUME, "继续分区…"),
    (TASK_CHOOSE, "选择索引方式…"),
    (BATCH, "缩略图与文件分析进度…"),
    (REFRESH, "刷新任务"),
];
pub(super) const ASSET_COLUMNS: &[(&str, i32)] = &[
    ("分区", 150),
    ("物理硬盘", 152),
    ("挂载点", 96),
    ("文件系统", 76),
    ("连接状态", 104),
    ("容量", 172),
    ("索引", 108),
];
pub(super) const TASK_COLUMNS: &[(&str, i32)] = &[
    ("分区", 156),
    ("任务", 119),
    ("状态", 119),
    ("执行阶段", 165),
    ("更新时间", 155),
    ("原因", 250),
];

pub(super) enum AssetRow {
    Disk(usize),
    Partition(usize),
}

fn connection(asset: &Asset) -> &str {
    match asset.registration.state.as_str() {
        "preparing" => "正在初始化",
        "historical" => "历史记录",
        _ => choice_label(&asset.connection),
    }
}
pub(super) fn bytes(count: u64) -> String {
    for (unit, divisor) in [
        ("PiB", 1_u64 << 50),
        ("TiB", 1_u64 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ] {
        if count >= divisor {
            return format!("{:.1} {unit}", count as f64 / divisor as f64);
        }
    }
    format!("{count} B")
}
pub(super) fn disk_label(model: Option<&str>, size: Option<u64>, id: &str) -> String {
    let model = model.filter(|s| !s.trim().is_empty()).unwrap_or("型号未知");
    let capacity = size.map_or_else(|| "容量未知".into(), bytes);
    let short = id.chars().take(8).collect::<String>();
    format!("{model} · {capacity} · {short}")
}
pub(super) fn scope_label(asset: &Asset) -> String {
    let name = &asset.registration.name;
    let label = match name.trim_end_matches('\\').strip_suffix(':') {
        Some(letter) if letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic() => {
            format!("{letter} 盘")
        }
        _ => name.clone(),
    };
    if asset.connection == "online" && asset.registration.state == "ready" {
        label
    } else {
        format!("{label} · {}", connection(asset))
    }
}
pub(super) fn date(time: Option<u64>) -> String {
    time.and_then(|t| i64::try_from(t).ok())
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map_or("未知".into(), |t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
}
fn volume_name(o: &Observation) -> String {
    o.volume_label
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| o.mounts.first().map(String::as_str))
        .unwrap_or("未命名分区")
        .into()
}
fn eligible(asset: &Asset) -> bool {
    asset.connection == "online"
        && asset.error.is_none()
        && asset.registration.state == "ready"
        && asset.registration.observation.eligible()
}
fn task_group(task: &Task) -> usize {
    match task.state.as_str() {
        "queued" | "running" | "waiting" => 1,
        "failed" | "interrupted" | "needs_confirmation" => 2,
        _ => 3,
    }
}
fn task_label(task: &Task) -> &str {
    match task.kind.as_str() {
        "scan" => "扫描校验",
        "build" => "建立索引",
        "rebuild" => "完整校验",
        "sync" => "增量更新",
        other => other,
    }
}

fn filtered_task_group(task: &Task, partition: Option<&str>) -> Option<usize> {
    let group = task_group(task);
    ((!task.automatic || group == 2) && partition.is_none_or(|id| id == task.partition_id))
        .then_some(group)
}

pub(super) fn status_sync_count(tasks: &[Task], now: u64) -> usize {
    tasks
        .iter()
        .filter(|task| {
            task.state == "running"
                && task.kind == "sync"
                && (!task.automatic || now.saturating_sub(task.updated) >= 3)
        })
        .count()
}

fn task_counts(tasks: &[Task], partition: Option<&str>) -> [usize; 4] {
    let mut counts = [0; 4];
    for group in tasks
        .iter()
        .filter_map(|t| filtered_task_group(t, partition))
    {
        counts[group] += 1;
    }
    counts[0] = counts[1..].iter().sum::<usize>().min(RECENT_TASK_LIMIT);
    counts
}
fn task_state(task: &Task) -> &str {
    match task.state.as_str() {
        "queued" => "等待执行",
        "running" => "进行中",
        "waiting" => "等待接入或恢复",
        "completed" => "已完成",
        "cancelled" => "已取消",
        "failed" => "失败",
        "interrupted" => "已中断",
        "needs_confirmation" => "等待确认",
        "superseded" => "已重试",
        other => other,
    }
}
fn phase(phase: &str) -> &str {
    stashfinder_native_search::phase_label(phase)
}

fn task_badge(task: &Task) -> (String, inspector::BadgeTone) {
    use inspector::BadgeTone::*;
    let tone = match task.state.as_str() {
        "running" | "queued" => Accent,
        "completed" => Success,
        "failed" | "interrupted" => Danger,
        "waiting" | "needs_confirmation" => Warning,
        _ => Muted,
    };
    (task_state(task).into(), tone)
}

pub(super) async fn accepted(action: Action) -> Result<()> {
    ensure!(
        matches!(runtime::request(action).await?, Response::Accepted),
        "后台响应无效"
    );
    Ok(())
}
async fn assets(refresh: bool) -> Result<Snapshot> {
    if refresh {
        accepted(Action::Refresh).await?;
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let snapshot = runtime::snapshot().await?;
        if !snapshot.busy || snapshot.error.is_some() || tokio::time::Instant::now() >= deadline {
            return Ok(snapshot);
        }
        tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    }
}

struct TaskSnapshot {
    rows: Vec<Task>,
    partitions: Vec<PartitionIndex>,
    automatic: bool,
}
async fn read_tasks() -> Result<TaskSnapshot> {
    for _ in 0..3 {
        let mut rows = vec![];
        let mut partitions = vec![];
        let mut offset = 0;
        let mut version = None;
        loop {
            let response = runtime::request(Action::TaskOverview {
                version: version.clone(),
                offset,
            })
            .await;
            let page = match response {
                Ok(Response::TaskOverview(page)) => page,
                Err(e) if e.to_string() == TASK_SNAPSHOT_EXPIRED => break,
                Err(e) => return Err(e),
                _ => bail!("任务概览响应无效"),
            };
            ensure!(
                version.as_ref().is_none_or(|v| v == &page.version),
                "任务概览版本不一致"
            );
            let count = page.rows.len();
            for row in page.rows {
                match row {
                    TaskOverviewRow::Task(task) => rows.push(task),
                    TaskOverviewRow::Partition(p) => partitions.push(p),
                }
            }
            if let Some(next) = page.next {
                ensure!(
                    count > 0 && offset.checked_add(count) == Some(next),
                    "任务分页无效"
                );
                offset = next;
                version = Some(page.version);
            } else {
                return Ok(TaskSnapshot {
                    rows,
                    partitions,
                    automatic: page.automatic,
                });
            }
        }
    }
    bail!("任务持续更新，请稍后刷新");
}

impl Desktop {
    fn partition_at(&self, row: usize) -> Option<usize> {
        match self.asset_rows.borrow().get(row)? {
            AssetRow::Partition(index) => Some(*index),
            AssetRow::Disk(_) => None,
        }
    }
    fn rebuild_asset_rows(&self, selected: Option<&str>) -> Option<usize> {
        let snapshot = self.snapshot.borrow();
        let mut rows = self.asset_rows.borrow_mut();
        rows.clear();
        if checked(self.group_assets) {
            let mut by_disk = std::collections::HashMap::new();
            let mut groups = Vec::<Vec<usize>>::new();
            for (index, asset) in snapshot.assets.iter().enumerate() {
                let i = by_disk
                    .entry(&asset.registration.disk_id)
                    .or_insert_with(|| {
                        groups.push(vec![]);
                        groups.len() - 1
                    });
                groups[*i].push(index);
            }
            for group in groups {
                rows.push(AssetRow::Disk(group[0]));
                rows.extend(group.into_iter().map(AssetRow::Partition));
            }
        } else {
            rows.extend((0..snapshot.assets.len()).map(AssetRow::Partition));
        }
        let selected = selected?;
        rows.iter().position(|row| {
            matches!(row, AssetRow::Partition(index)
                if snapshot.assets[*index].registration.partition_id == selected)
        })
    }
    pub(super) fn group_assets(&self) {
        if matches!(self.tabs.borrow().active().pane, Page::Overview) {
            let selected = self.selected_asset().map(|a| a.registration.partition_id);
            let position = self.rebuild_asset_rows(selected.as_deref());
            self.present_assets(position);
        }
    }
    pub(super) fn has_active_tasks(&self) -> bool {
        self.tasks.borrow().iter().any(|t| task_group(t) == 1)
    }
    fn present_assets(&self, selection: Option<usize>) {
        let same_selection = self.single() == selection;
        if !same_selection {
            self.apply_selection(&Selection::None);
        }
        self.present(false);
        if !same_selection && let Some(row) = selection {
            set_row_state(self.list, row, true);
            send(self.list, LVM_ENSUREVISIBLE, row, 0);
        }
    }
    pub(super) fn selected_asset(&self) -> Option<Asset> {
        if !matches!(self.tabs.borrow().active().pane, Page::Overview) {
            return None;
        }
        let index = self.partition_at(self.single()?)?;
        self.snapshot.borrow().assets.get(index).cloned()
    }
    pub(super) fn asset_cell(&self, row: usize, col: usize) -> String {
        let data = self.snapshot.borrow();
        let rows = self.asset_rows.borrow();
        let asset = match rows.get(row) {
            Some(AssetRow::Disk(index)) if col == 0 => {
                let r = &data.assets[*index].registration;
                return disk_label(
                    r.observation.model.as_deref(),
                    r.observation.disk_bytes,
                    &r.disk_id,
                );
            }
            Some(AssetRow::Partition(index)) => &data.assets[*index],
            _ => return String::new(),
        };
        let r = &asset.registration;
        let o = &r.observation;
        match col {
            0 => r.name.clone(),
            1 => disk_label(o.model.as_deref(), o.disk_bytes, &r.disk_id),
            2 => {
                if asset.mounts.is_empty() && !o.mounts.is_empty() {
                    format!("上次 {}", o.mounts.join("、"))
                } else {
                    asset.mounts.join("、")
                }
            }
            3 => o
                .identity
                .filesystem
                .clone()
                .unwrap_or_else(|| "未知".into()),
            4 => connection(asset).into(),
            5 => o.capacity.as_ref().map_or("未知".into(), |c| {
                format!(
                    "{} / {}",
                    bytes(c.total.saturating_sub(c.free)),
                    bytes(c.total)
                )
            }),
            6 => {
                if self
                    .task_indexes
                    .borrow()
                    .iter()
                    .any(|p| p.partition_id == r.partition_id && p.paused)
                {
                    return "已暂停".into();
                }
                self.tasks
                    .borrow()
                    .iter()
                    .find(|t| t.partition_id == r.partition_id && task_group(t) < 3)
                    .map_or_else(
                        || {
                            if self
                                .task_indexes
                                .borrow()
                                .iter()
                                .any(|p| p.partition_id == r.partition_id && p.indexed_at.is_some())
                            {
                                "索引已建立".into()
                            } else {
                                "尚未索引".into()
                            }
                        },
                        |t| task_state(t).into(),
                    )
            }
            _ => "".into(),
        }
    }
    pub(super) fn disk_group_header(&self, row: usize) -> Option<String> {
        let rows = self.asset_rows.borrow();
        let AssetRow::Disk(first) = *rows.get(row)? else {
            return None;
        };
        let data = self.snapshot.borrow();
        let disk_id = &data.assets.get(first)?.registration.disk_id;
        let model = data.assets[first]
            .registration
            .observation
            .model
            .as_deref()
            .unwrap_or("硬盘型号未知");
        let count = data
            .assets
            .iter()
            .filter(|a| &a.registration.disk_id == disk_id)
            .count();
        Some(format!("{model}  ·  {count} 个分区"))
    }
    pub(super) fn asset_connection_badge(&self, row: usize) -> (String, inspector::BadgeTone) {
        let data = self.snapshot.borrow();
        let Some(index) = self.partition_at(row) else {
            return (String::new(), inspector::BadgeTone::Muted);
        };
        let Some(asset) = data.assets.get(index) else {
            return (String::new(), inspector::BadgeTone::Muted);
        };
        let label = connection(asset).to_owned();
        let tone = if asset.error.is_some() {
            inspector::BadgeTone::Danger
        } else {
            match asset.registration.state.as_str() {
                "preparing" => inspector::BadgeTone::Accent,
                "historical" => inspector::BadgeTone::Warning,
                _ => match asset.connection.as_str() {
                    "online" => inspector::BadgeTone::Success,
                    "offline" => inspector::BadgeTone::Muted,
                    _ => inspector::BadgeTone::Warning,
                },
            }
        };
        (label, tone)
    }
    pub(super) fn asset_capacity_cell(&self, row: usize) -> (String, Option<f32>) {
        let data = self.snapshot.borrow();
        let Some(index) = self.partition_at(row) else {
            return (String::new(), None);
        };
        let Some(asset) = data.assets.get(index) else {
            return (String::new(), None);
        };
        match &asset.registration.observation.capacity {
            Some(c) if c.total > 0 => {
                let used = c.total.saturating_sub(c.free);
                let ratio = (used as f64 / c.total as f64).clamp(0.0, 1.0) as f32;
                (format!("{} / {}", bytes(used), bytes(c.total)), Some(ratio))
            }
            _ => ("未知".into(), None),
        }
    }
    pub(super) fn asset_index_badge(&self, row: usize) -> (String, inspector::BadgeTone) {
        let label = self.asset_cell(row, 6);
        let tone = match label.as_str() {
            "进行中" | "等待执行" => inspector::BadgeTone::Accent,
            "已暂停" | "等待接入或恢复" | "等待确认" => inspector::BadgeTone::Warning,
            "失败" | "已中断" => inspector::BadgeTone::Danger,
            "索引已建立" => inspector::BadgeTone::Success,
            _ => inspector::BadgeTone::Muted,
        };
        (label, tone)
    }
    pub(super) fn task_status_badge(&self, row: usize) -> (String, inspector::BadgeTone) {
        let ids = self.visible_tasks.borrow();
        let tasks = self.tasks.borrow();
        let Some(task) = ids
            .get(row)
            .and_then(|id| tasks.iter().find(|t| &t.id == id))
        else {
            return (String::new(), inspector::BadgeTone::Muted);
        };
        task_badge(task)
    }
    pub(super) fn task_inspector_model(&self) -> inspector::InspectorModel {
        let automatic = self.automatic.get();
        let action = |command_id, label, enabled| inspector::InspectorAction {
            command_id,
            label,
            enabled,
        };
        let mut model = inspector::InspectorModel::default();
        if let Some(task) = self.selected_task() {
            model.title = self.asset_name(&task.partition_id);
            model.subtitle = Some(task_label(&task).into());
            model.badge = Some(task_badge(&task));
            model.fields = vec![
                (
                    "执行阶段".into(),
                    task.phase.as_deref().map(phase).unwrap_or("未知").into(),
                ),
                ("创建时间".into(), date(Some(task.created))),
                ("更新时间".into(), date(Some(task.updated))),
            ];
            model.warnings.extend(task.error.clone());
            if task_group(&task) == 1 {
                model
                    .actions
                    .push(action(CANCEL_TASK, "取消任务", automatic.is_some()));
                model
                    .actions
                    .push(action(PAUSE, "暂停分区", automatic.is_some()));
            } else if self.retry_eligible(&task) {
                model
                    .actions
                    .push(action(RETRY_TASK, "重试", automatic.is_some()));
            } else if task.state == "needs_confirmation" {
                let available = self
                    .selected_volume_for_command()
                    .as_ref()
                    .is_some_and(eligible);
                model.actions.push(action(
                    TASK_CHOOSE,
                    "选择索引方式",
                    automatic.is_some() && available,
                ));
            }
        } else {
            model.title = "索引任务概览".into();
            model.subtitle = Some("选择任务可查看阶段、时间和错误详情。".into());
            if let Some(enabled) = automatic {
                let tasks = self.tasks.borrow();
                let partition = self.task_partition.borrow();
                let in_scope = |id: &str| partition.as_deref().is_none_or(|p| p == id);
                let running = tasks
                    .iter()
                    .filter(|t| in_scope(&t.partition_id) && t.state == "running")
                    .count();
                let attention = task_counts(&tasks, partition.as_deref())[2];
                let paused = self
                    .task_indexes
                    .borrow()
                    .iter()
                    .filter(|p| p.paused && in_scope(&p.partition_id))
                    .count();
                model.fields = vec![
                    (
                        "自动更新".into(),
                        if enabled { "已开启" } else { "已关闭" }.into(),
                    ),
                    ("运行中".into(), running.to_string()),
                    ("需处理".into(), attention.to_string()),
                    ("已暂停分区".into(), paused.to_string()),
                ];
                if paused > 0 {
                    model.actions.push(action(RESUME, "继续分区…", true));
                }
            }
            model.actions.push(action(REFRESH, "刷新任务", true));
        }
        if automatic.is_none() {
            model
                .warnings
                .push("任务状态和自动更新设置尚未确认，可按 F5 刷新。".into());
        }
        model.actions.push(action(BATCH, "分析进度", true));
        model
    }
    pub(super) fn asset_inspector_model(&self) -> inspector::InspectorModel {
        let snapshot = self.snapshot.borrow();
        let Some(asset) = self.selected_asset() else {
            if snapshot.assets.is_empty()
                && (runtime::deferred()
                    || snapshot.error.is_some()
                    || snapshot.busy
                    || snapshot.version == 0)
            {
                let deferred = runtime::deferred();
                return inspector::InspectorModel {
                    title: if deferred {
                        "索引后台尚未启动"
                    } else if snapshot.error.is_some() {
                        "暂时无法读取登记"
                    } else {
                        "正在读取登记…"
                    }
                    .into(),
                    subtitle: Some("登记数量未知".into()),
                    warnings: if deferred {
                        vec![]
                    } else {
                        snapshot.error.clone().into_iter().collect()
                    },
                    actions: vec![inspector::InspectorAction {
                        command_id: if deferred { REGISTER } else { REFRESH_DEVICES },
                        label: if deferred {
                            "启动索引后台"
                        } else {
                            "刷新设备"
                        },
                        enabled: deferred || snapshot.error.is_some(),
                    }],
                    ..Default::default()
                };
            }
            let disks = snapshot
                .assets
                .iter()
                .map(|a| &a.registration.disk_id)
                .collect::<std::collections::HashSet<_>>()
                .len();
            let mut warnings = vec![];
            if let Some(e) = &snapshot.error {
                warnings.push(format!("设备读取失败：{e}（按 F5 重试）"));
            }
            return inspector::InspectorModel {
                title: "已登记存储概览".into(),
                subtitle: Some(format!(
                    "已登记 {} 个分区 · 涉及 {} 块物理硬盘",
                    snapshot.assets.len(),
                    disks
                )),
                badge: Some((
                    if snapshot.error.is_some() {
                        "设备读取异常".into()
                    } else if snapshot.assets.is_empty() {
                        "尚未登记分区".into()
                    } else {
                        "就绪".into()
                    },
                    if snapshot.error.is_some() {
                        inspector::BadgeTone::Danger
                    } else if snapshot.assets.is_empty() {
                        inspector::BadgeTone::Muted
                    } else {
                        inspector::BadgeTone::Success
                    },
                )),
                capacity: None,
                thumbnail_caption: None,
                fields: vec![(
                    "使用提示".into(),
                    if snapshot.assets.is_empty() {
                        "点击上方「登记分区」选择需要纳入目录管理的硬盘分区。".into()
                    } else {
                        "选中分区可查看详情与容量；双击直接浏览目录，右键管理索引。".into()
                    },
                )],
                warnings,
                copy_path: None,
                actions: if snapshot.assets.is_empty() {
                    vec![inspector::InspectorAction {
                        command_id: REGISTER,
                        label: "登记分区…",
                        enabled: true,
                    }]
                } else {
                    vec![inspector::InspectorAction {
                        command_id: REFRESH_DEVICES,
                        label: "刷新设备",
                        enabled: true,
                    }]
                },
            };
        };
        let r = &asset.registration;
        let o = &r.observation;
        let mounts = if asset.mounts.is_empty() {
            o.mounts.join("、")
        } else {
            asset.mounts.join("、")
        };
        let badge_tone = if asset.error.is_some() {
            inspector::BadgeTone::Danger
        } else {
            match r.state.as_str() {
                "preparing" => inspector::BadgeTone::Accent,
                "historical" => inspector::BadgeTone::Warning,
                _ => match asset.connection.as_str() {
                    "online" => inspector::BadgeTone::Success,
                    "offline" => inspector::BadgeTone::Muted,
                    _ => inspector::BadgeTone::Warning,
                },
            }
        };
        let capacity = o.capacity.as_ref().filter(|c| c.total > 0).map(|c| {
            let used = c.total.saturating_sub(c.free);
            inspector::CapacityInfo {
                ratio: (used as f64 / c.total as f64).clamp(0.0, 1.0) as f32,
                primary: format!("已用 {} / 共 {}", bytes(used), bytes(c.total)),
                detail: format!(
                    "剩余 {}（{:.1}%）· 采样于 {}",
                    bytes(c.free),
                    c.free as f64 / c.total as f64 * 100.0,
                    date(Some(c.sampled_at))
                ),
            }
        });
        let mut fields = vec![
            (
                "文件系统".into(),
                o.identity
                    .filesystem
                    .clone()
                    .unwrap_or_else(|| "未知".into()),
            ),
            (
                if asset.mounts.is_empty() && !mounts.is_empty() {
                    "上次挂载"
                } else {
                    "挂载点"
                }
                .into(),
                if mounts.is_empty() {
                    "未挂载".into()
                } else {
                    mounts
                },
            ),
            ("上次在线".into(), date(r.last_seen)),
        ];
        if let Some(index) = self
            .task_indexes
            .borrow()
            .iter()
            .find(|p| p.partition_id == r.partition_id)
        {
            let mut idx_text = date(index.indexed_at);
            if index.paused {
                idx_text.push_str("（自动更新已暂停）");
            }
            fields.push(("最近索引".into(), idx_text));
            fields.push(("最近增量".into(), date(index.incremental_at)));
            fields.push(("完整扫描".into(), date(index.full_at)));
        }
        fields.push(("分区 ID".into(), r.partition_id.clone()));
        fields.push(("文件系统 ID".into(), r.filesystem_id.clone()));
        let warnings = [asset.error.clone(), asset.capacity_error.clone()]
            .into_iter()
            .flatten()
            .collect();
        let can_browse = matches!(r.state.as_str(), "ready" | "historical");
        let can_index = eligible(&asset) && snapshot.error.is_none();
        inspector::InspectorModel {
            title: r.name.clone(),
            subtitle: Some(disk_label(o.model.as_deref(), o.disk_bytes, &r.disk_id)),
            badge: Some((connection(&asset).into(), badge_tone)),
            capacity,
            thumbnail_caption: None,
            fields,
            warnings,
            copy_path: None,
            actions: vec![
                inspector::InspectorAction {
                    command_id: files::OPEN,
                    label: "浏览",
                    enabled: can_browse,
                },
                inspector::InspectorAction {
                    command_id: INDEX,
                    label: "索引设置",
                    enabled: can_index,
                },
                inspector::InspectorAction {
                    command_id: ANALYZE,
                    label: "分析文件",
                    enabled: r.state == "ready",
                },
            ],
        }
    }
    pub(super) fn refresh_assets(&self, refresh: bool) {
        if self.assets_pending.replace(true) {
            return;
        }
        self.spawn(assets(refresh), move |app, result| {
            app.assets_pending.set(false);
            let home = matches!(app.tabs.borrow().active().pane, Page::Overview);
            match result {
                Ok(snapshot) => {
                    let selected = if home {
                        app.selected_asset().map(|a| a.registration.partition_id)
                    } else {
                        let tabs = app.tabs.borrow();
                        match &tabs.items[0].selected {
                            Selection::Positions(positions) if positions.len() == 1 => {
                                app.partition_at(positions[0]).map(|i| {
                                    app.snapshot.borrow().assets[i]
                                        .registration
                                        .partition_id
                                        .clone()
                                })
                            }
                            _ => None,
                        }
                    };
                    let changed = {
                        let previous = app.snapshot.borrow();
                        previous.version != snapshot.version
                            || previous.error != snapshot.error
                            || previous.busy != snapshot.busy
                            || previous.assets.len() != snapshot.assets.len()
                    };
                    if !changed && !refresh {
                        app.refresh_tasks();
                        return;
                    }
                    let status = if let Some(e) = &snapshot.error {
                        format!("设备读取失败：{e}（F5 重试）")
                    } else if snapshot.busy {
                        "正在读取设备…".into()
                    } else if snapshot.assets.is_empty() {
                        "尚未登记分区".into()
                    } else {
                        format!("{} 个已登记分区", snapshot.assets.len())
                    };
                    *app.snapshot.borrow_mut() = snapshot;
                    let next = app.rebuild_asset_rows(selected.as_deref());
                    if home && (changed || refresh) {
                        app.status(&status);
                        app.present_assets(next);
                    } else if !home {
                        app.tabs.borrow_mut().items[0].selected =
                            next.map_or(Selection::None, |i| Selection::Positions(vec![i]));
                    }
                    if changed && matches!(app.tabs.borrow().active().pane, Page::Browse(_)) {
                        app.rebuild_tree_on_refresh();
                    } else if changed && matches!(app.tabs.borrow().active().pane, Page::Search(_))
                    {
                        app.show_search_scope();
                    } else if changed && matches!(app.tabs.borrow().active().pane, Page::Tasks) {
                        app.present_tasks();
                    }
                    app.refresh_status_right();
                }
                Err(e) => {
                    let error = format!("无法读取分区：{e:#}");
                    let changed = app.snapshot.borrow().error.as_deref() != Some(error.as_str());
                    if changed {
                        app.snapshot.borrow_mut().error = Some(error.clone());
                        app.refresh_status_right();
                        if home {
                            app.status(&error);
                            app.update_preview();
                        }
                    }
                }
            }
            app.refresh_tasks();
        });
    }
    pub(super) fn task_cell(&self, row: usize, col: usize) -> String {
        let ids = self.visible_tasks.borrow();
        let tasks = self.tasks.borrow();
        let Some(task) = ids
            .get(row)
            .and_then(|id| tasks.iter().find(|t| &t.id == id))
        else {
            return "".into();
        };
        match col {
            0 => self.asset_name(&task.partition_id),
            1 => task_label(task).into(),
            2 => task_state(task).into(),
            3 => task.phase.as_deref().map(phase).unwrap_or("—").into(),
            4 => date(Some(task.updated)),
            5 => task.error.clone().unwrap_or_default(),
            _ => "".into(),
        }
    }
    fn asset_name(&self, id: &str) -> String {
        self.snapshot
            .borrow()
            .assets
            .iter()
            .find(|a| a.registration.partition_id == id)
            .map_or_else(|| id.into(), |a| a.registration.name.clone())
    }
    fn selected_task(&self) -> Option<Task> {
        if !matches!(self.tabs.borrow().active().pane, Page::Tasks) {
            return None;
        }
        let index = self.single()?;
        let ids = self.visible_tasks.borrow();
        let id = ids.get(index)?;
        self.tasks.borrow().iter().find(|t| &t.id == id).cloned()
    }
    pub(super) fn task_buttons(&self) {
        let task = self.selected_task();
        let fresh = self.automatic.get().is_some();
        let can_retry = fresh && task.as_ref().is_some_and(|t| self.retry_eligible(t));
        let can_cancel = fresh && task.as_ref().is_some_and(|t| task_group(t) == 1);
        let paused = fresh && self.task_indexes.borrow().iter().any(|p| p.paused);
        enable(self.task_cancel, can_cancel);
        enable(self.task_retry, can_retry);
        enable(self.task_resume, paused);
    }
    fn retry_eligible(&self, task: &Task) -> bool {
        let snapshot = self.snapshot.borrow();
        matches!(task.state.as_str(), "failed" | "interrupted" | "cancelled")
            && !snapshot.busy
            && snapshot.error.is_none()
            && snapshot
                .assets
                .iter()
                .any(|a| a.registration.partition_id == task.partition_id && eligible(a))
            && !self
                .tasks
                .borrow()
                .iter()
                .any(|t| t.partition_id == task.partition_id && task_group(t) == 1)
    }
    pub(super) fn watch_indexes(&self) {
        if self.tasks_pending.get()
            || self.automatic.get().is_none()
            || runtime::deferred()
            || !matches!(
                self.tabs.borrow().active().pane,
                Page::Browse(_) | Page::Search(_)
            )
            || self.index_watch_pending.replace(true)
        {
            return;
        }
        let after = self.index_version.get();
        self.spawn(
            runtime::request(Action::WaitForIndexChange { after }),
            move |app, result| {
                app.index_watch_pending.set(false);
                // If a snapshot is already in flight, keep the old version and retry next tick.
                if let Ok(Response::IndexVersion(version)) = result
                    && Some(version) != after
                    && !app.tasks_pending.get()
                {
                    app.index_version.set(Some(version));
                    app.refresh_tasks();
                }
            },
        );
    }

    pub(super) fn refresh_tasks(&self) {
        if self.tasks_pending.replace(true) {
            return;
        }
        self.spawn(read_tasks(), |app, result| {
            app.tasks_pending.set(false);
            let tasks_open = matches!(app.tabs.borrow().active().pane, Page::Tasks);
            match result {
                Ok(data) => {
                    let auto_changed =
                        app.automatic.replace(Some(data.automatic)) != Some(data.automatic);
                    let indexes_changed = *app.task_indexes.borrow() != data.partitions;
                    let tasks_changed = *app.tasks.borrow() != data.rows;
                    if tasks_changed {
                        *app.tasks.borrow_mut() = data.rows;
                    }
                    if tasks_changed || app.has_active_tasks() {
                        app.refresh_status_right();
                    }
                    if !auto_changed && !indexes_changed && !tasks_changed {
                        return;
                    }
                    if indexes_changed {
                        app.mark_changed_indexes(&data.partitions);
                        *app.task_indexes.borrow_mut() = data.partitions;
                        if app.tabs.borrow().active().index_dirty {
                            app.files_tick();
                        }
                    }
                    if tasks_open {
                        app.present_tasks();
                    } else if matches!(app.tabs.borrow().active().pane, Page::Overview)
                        && (indexes_changed || tasks_changed)
                    {
                        app.present(false);
                    }
                }
                Err(e) => {
                    let was_known = app.automatic.replace(None).is_some();
                    if was_known {
                        app.task_buttons();
                        if tasks_open {
                            app.update_task_filter_controls();
                            app.update_preview();
                        }
                    }
                    if tasks_open {
                        app.status(&format!("无法读取索引任务：{e:#}（保留上次结果，F5 重试）"));
                    }
                }
            }
        });
    }
    fn mark_changed_indexes(&self, next: &[PartitionIndex]) {
        let previous = self.task_indexes.borrow();
        let changed = previous
            .iter()
            .chain(next)
            .filter_map(|p| {
                let id = &p.partition_id;
                let old = previous
                    .iter()
                    .find(|p| &p.partition_id == id)
                    .and_then(|p| p.index_version.as_ref());
                let new = next
                    .iter()
                    .find(|p| &p.partition_id == id)
                    .and_then(|p| p.index_version.as_ref());
                (old != new).then_some(id)
            })
            .collect::<std::collections::HashSet<_>>();
        if changed.is_empty() {
            return;
        }
        let mut tabs = self.tabs.borrow_mut();
        for tab in &mut tabs.items {
            let affected = match &tab.pane {
                Page::Browse(b) => b
                    .location()
                    .is_some_and(|place| changed.contains(&place.volume.id)),
                Page::Search(s) => {
                    s.id.is_some()
                        && (s.request.partitions.is_empty()
                            || s.request.partitions.iter().any(|id| changed.contains(id)))
                }
                _ => false,
            };
            tab.index_dirty |= affected;
        }
    }
    pub(super) fn update_task_filter_controls(&self) {
        let mut options = self.task_filter_options.borrow_mut();
        let available = self
            .snapshot
            .borrow()
            .assets
            .iter()
            .map(|asset| {
                let registration = &asset.registration;
                (registration.partition_id.clone(), registration.name.clone())
            })
            .collect::<Vec<_>>();
        let selected = self
            .task_partition
            .borrow()
            .as_ref()
            .and_then(|id| {
                available
                    .iter()
                    .position(|(part, _)| part == id)
                    .map(|i| i + 1)
            })
            .unwrap_or(0);
        if *options != available || send(self.task_partition_picker, CB_GETCOUNT, 0, 0) == 0 {
            let names = std::iter::once("全部分区".into())
                .chain(available.iter().map(|(_, name)| name.clone()))
                .collect::<Vec<_>>();
            combo_fill(self.task_partition_picker, &names, selected);
            *options = available;
        } else if send(self.task_partition_picker, CB_GETCURSEL, 0, 0) != selected as isize {
            send(self.task_partition_picker, CB_SETCURSEL, selected, 0);
        }
        if selected == 0 {
            self.task_partition.borrow_mut().take();
        }
        let counts = task_counts(
            &self.tasks.borrow(),
            self.task_partition.borrow().as_deref(),
        );
        for (i, button) in self.task_groups.into_iter().enumerate() {
            check(button, i == self.task_filter.get());
            let label = if self.automatic.get().is_some() {
                format!("{} ({})", TASK_GROUPS[i], counts[i])
            } else {
                TASK_GROUPS[i].into()
            };
            set_text(button, &label);
        }
    }
    pub(super) fn change_task_partition(&self) {
        let selected = send(self.task_partition_picker, CB_GETCURSEL, 0, 0);
        let partition = usize::try_from(selected - 1).ok().and_then(|i| {
            self.task_filter_options
                .borrow()
                .get(i)
                .map(|(id, _)| id.clone())
        });
        *self.task_partition.borrow_mut() = partition;
        self.present_tasks();
    }
    fn present_tasks(&self) {
        self.update_task_filter_controls();
        let selected = self.selected_task().map(|t| t.id);
        let group = self.task_filter.get();
        let partition = self.task_partition.borrow();
        let tasks = self.tasks.borrow();
        let mut rows = tasks
            .iter()
            .filter(|t| {
                filtered_task_group(t, partition.as_deref())
                    .is_some_and(|g| group == 0 || group == g)
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|t| std::cmp::Reverse(t.updated));
        if group == 0 {
            rows.truncate(RECENT_TASK_LIMIT);
        }
        let rows = rows.into_iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let position = selected
            .as_ref()
            .and_then(|id| rows.iter().position(|row| row == id));
        let summary = if rows.is_empty() {
            "暂无索引任务".into()
        } else {
            format!("{} · {} 项索引任务", TASK_GROUPS[group], rows.len())
        };
        drop(tasks);
        drop(partition);
        if *self.visible_tasks.borrow() != rows {
            self.apply_selection(&Selection::None);
            *self.visible_tasks.borrow_mut() = rows;
            self.present(false);
            if let Some(i) = position {
                set_row_state(self.list, i, true);
            }
        } else {
            self.present(false);
        }
        self.status(&summary);
    }

    pub(super) fn register_partition(&self) {
        if self.registering.get() || self.assets_pending.replace(true) {
            return;
        }
        self.status("正在读取可登记分区…");
        self.spawn(assets(true), |app, result| {
            app.assets_pending.set(false);
            let result = result.and_then(|s| {
                if let Some(e) = &s.error {
                    bail!(e.clone());
                }
                ensure!(!s.busy, "设备仍在读取，请刷新后再试");
                Ok(s)
            });
            let snapshot = match result {
                Ok(s) => s,
                Err(e) => {
                    app.status(&format!("无法读取可登记分区：{e:#}"));
                    return;
                }
            };
            let items = snapshot
                .candidates
                .iter()
                .filter(|c| !c.registered && c.blocked.is_none() && c.observation.eligible())
                .collect::<Vec<_>>();
            if items.is_empty() {
                info(app.hwnd, "登记分区", "没有可登记的分区。");
                return;
            }
            let choices = items
                .iter()
                .map(|c| (volume_name(&c.observation), candidate_label(c)))
                .collect();
            let Some(mut pick) = app.ask(
                "登记分区",
                &[
                    Field::Registration(choices),
                    Field::Check("登记后自动建立索引", true),
                ],
            ) else {
                return;
            };
            let selected = pick.registrations();
            let automatic = pick.check();
            let mut batch = Vec::with_capacity(selected.len());
            for (index, name) in selected {
                let candidate = items[index];
                if candidate.weak
                    && !confirm(
                        app.hwnd,
                        "确认登记分区",
                        &format!(
                            "分区「{name}」身份信息不足，无法建立索引。请检查硬盘连接并刷新设备。仍要仅登记此分区吗？"
                        ),
                    )
                {
                    return;
                }
                batch.push((candidate.clone(), name.trim().to_owned()));
            }
            app.registering.set(true);
            app.status("正在登记分区…");
            app.spawn(
                async move {
                    let mut version = snapshot.version;
                    let mut success = 0;
                    let mut errors = vec![];
                    for (candidate, name) in batch {
                        let result = stashfinder_native_search::register_named(
                            runtime::pipe(),
                            version,
                            &candidate,
                            name.clone(),
                            candidate.weak,
                            automatic,
                        )
                        .await;
                        match result {
                            Ok((_, updated)) => {
                                success += 1;
                                version = updated;
                            }
                            Err(error) => errors.push(format!("{name}：{error:#}")),
                        }
                    }
                    (success, errors)
                },
                |app, (success, errors)| {
                    app.registering.set(false);
                    app.refresh_assets(false);
                    if !errors.is_empty() {
                        info(
                            app.hwnd,
                            "分区登记结果",
                            &format!("已登记 {success} 个分区\n\n{}", errors.join("\n")),
                        );
                    }
                },
            );
        });
    }
    pub(super) fn pick_volume(&self) {
        let assets = self
            .snapshot
            .borrow()
            .assets
            .iter()
            .filter(|a| matches!(a.registration.state.as_str(), "ready" | "historical"))
            .cloned()
            .collect::<Vec<_>>();
        if assets.is_empty() {
            info(self.hwnd, "切换浏览分区", "尚无可浏览的已登记分区。");
            return;
        }
        let choices = assets
            .iter()
            .map(|a| format!("{} · {}", a.registration.name, connection(a)))
            .collect();
        if let Some(mut choice) = self.ask("切换浏览分区", &[Field::Choice("分区", choices, 0)])
            && let Some(asset) = assets.get(choice.choice())
        {
            let location = Location {
                volume: Volume::from(asset),
                parent: None,
            };
            if matches!(self.tabs.borrow().active().pane, Page::Browse(_)) {
                self.visit(location);
            } else {
                self.new_browse(Some(location));
            }
        }
    }
    fn asset_command_finished(&self, result: Result<()>) {
        match result {
            Ok(()) => {
                self.status("操作已提交");
                self.refresh_assets(false);
            }
            Err(e) => info(self.hwnd, "分区操作失败", &format!("{e:#}")),
        }
    }
    fn asset_command(&self, action: Action) {
        self.spawn(accepted(action), |app, result| {
            app.asset_command_finished(result)
        });
    }
    fn selected_volume_for_command(&self) -> Option<Asset> {
        if let Some(asset) = self.selected_asset() {
            return Some(asset);
        }
        let partition = self.selected_task().map(|t| t.partition_id).or_else(|| {
            let tabs = self.tabs.borrow();
            if let Page::Browse(b) = &tabs.active().pane {
                b.location().map(|p| p.volume.id.clone())
            } else {
                None
            }
        })?;
        self.snapshot
            .borrow()
            .assets
            .iter()
            .find(|a| a.registration.partition_id == partition)
            .cloned()
    }
    fn index_dialog(&self, asset: Asset, rebuild: bool) {
        if !eligible(&asset) || self.snapshot.borrow().error.is_some() {
            info(self.hwnd, "索引设置", "分区未就绪、离线或身份待确认。");
            return;
        }
        let id = asset.registration.partition_id.clone();
        self.spawn(runtime::request(Action::IndexState { partition_id: id.clone() }), move |app, reply| {
            let index = match reply { Ok(Response::Index(i)) => i, Ok(_) => return, Err(e) => { info(app.hwnd, "索引状态", &format!("{e:#}")); return; } };
            let ntfs = asset.registration.observation.identity.filesystem.as_deref() == Some("NTFS");
            let mut options = vec![("基础扫描（不创建日志）", IndexMode::ScanOnly)];
            if ntfs {
                if !index.journal_missing { options.insert(0, ("使用已有 USN 日志", IndexMode::Journal)); }
                options.push(("创建 USN 日志并索引", IndexMode::CreateJournal));
            }
            let title = format!("{} · {}", if rebuild { "重建索引" } else { "选择索引方式" }, asset.registration.name);
            let Some(mut values) = app.ask(&title, &[Field::Choice("执行方式", options.iter().map(|(s, _)| (*s).into()).collect(), 0)]) else { return; };
            let mode = options[values.choice()].1;
            if matches!(mode, IndexMode::CreateJournal) && !confirm(app.hwnd, "授权创建 USN 日志",
                "允许在所选 NTFS 分区创建 USN 日志？新日志最大 32 MiB，分配增量 8 MiB。已有日志保留原配置。") { return; }
            if rebuild && !confirm(app.hwnd, "确认重建索引", "重建完成前保留已有索引。是否继续？") { return; }
            app.asset_command(Action::IndexStart { partition_id: id, mode });
        });
    }
    fn task_dialog_filter(&self) {
        let assets = self.snapshot.borrow().assets.clone();
        let mut names = vec!["全部分区".into()];
        names.extend(assets.iter().map(|a| a.registration.name.clone()));
        let id = self.task_partition.borrow().clone();
        let selected = assets
            .iter()
            .position(|a| Some(&a.registration.partition_id) == id.as_ref())
            .map_or(0, |i| i + 1);
        if let Some(mut fields) = self.ask(
            "筛选索引任务",
            &[
                Field::Choice(
                    "任务分类",
                    TASK_GROUPS.map(str::to_string).to_vec(),
                    self.task_filter.get(),
                ),
                Field::Choice("分区", names, selected),
            ],
        ) {
            self.task_filter.set(fields.choice());
            *self.task_partition.borrow_mut() = fields
                .choice()
                .checked_sub(1)
                .and_then(|i| assets.get(i))
                .map(|a| a.registration.partition_id.clone());
            self.present_tasks();
        }
    }
    pub(super) fn library_command(&self, id: usize) -> bool {
        match id {
            TASK_GROUP_FIRST..TASK_PARTITION => {
                if matches!(self.tabs.borrow().active().pane, Page::Tasks) {
                    self.task_filter.set(id - TASK_GROUP_FIRST);
                    self.present_tasks();
                }
            }
            RENAME | REMOVE | RETRY_ASSET | INDEX | TASK_CHOOSE => {
                let Some(asset) = self.selected_volume_for_command() else {
                    return true;
                };
                let r = &asset.registration;
                match id {
                    RENAME => {
                        if let Some(mut fields) =
                            self.ask("重命名分区", &[Field::Edit("名称", r.name.clone())])
                        {
                            self.asset_command(Action::Rename {
                                partition_id: r.partition_id.clone(),
                                name: fields.text(),
                            });
                        }
                    }
                    REMOVE => {
                        if confirm(
                            self.hwnd,
                            "移除登记",
                            &format!(
                                "移除「{}」的登记并删除此分区的索引？磁盘上的原文件会保留。",
                                r.name
                            ),
                        ) {
                            self.asset_command(Action::Unregister {
                                partition_id: r.partition_id.clone(),
                            });
                        }
                    }
                    RETRY_ASSET if r.state == "preparing" && asset.connection == "online" => self
                        .asset_command(Action::Retry {
                            version: self.snapshot.borrow().version,
                            partition_id: r.partition_id.clone(),
                            candidate_id: r.observation.candidate_id.clone(),
                        }),
                    INDEX | TASK_CHOOSE => {
                        let rebuild = self.tasks.borrow().iter().any(|t| {
                            t.partition_id == r.partition_id
                                && t.kind == "rebuild"
                                && t.state == "needs_confirmation"
                        });
                        self.index_dialog(asset, rebuild);
                    }
                    _ => {}
                }
            }
            TASK_FILTER => self.task_dialog_filter(),
            TASK_DETAIL => {
                if let Some(t) = self.selected_task() {
                    info(
                        self.hwnd,
                        "索引任务详情",
                        &format!(
                            "{}\n{} · {}\n执行阶段：{}\n创建：{}\n更新：{}\n{}",
                            self.asset_name(&t.partition_id),
                            task_label(&t),
                            task_state(&t),
                            t.phase.as_deref().map(phase).unwrap_or("—"),
                            date(Some(t.created)),
                            date(Some(t.updated)),
                            t.error.as_deref().unwrap_or("")
                        ),
                    );
                }
            }
            CANCEL_TASK | RETRY_TASK | PAUSE => {
                if self.automatic.get().is_none() {
                    return true;
                }
                let task = self.selected_task().or_else(|| {
                    let asset = self.selected_asset()?;
                    self.tasks
                        .borrow()
                        .iter()
                        .find(|t| {
                            t.partition_id == asset.registration.partition_id && task_group(t) == 1
                        })
                        .cloned()
                });
                let Some(task) = task else {
                    return true;
                };
                let action = match id {
                    CANCEL_TASK if task_group(&task) == 1 => Action::TaskCancel { id: task.id },
                    RETRY_TASK if self.retry_eligible(&task) => Action::TaskRetry { id: task.id },
                    PAUSE if task_group(&task) == 1 => Action::PartitionPause {
                        partition_id: task.partition_id,
                        paused: true,
                    },
                    _ => return true,
                };
                self.asset_command(action);
            }
            RESUME => {
                if self.automatic.get().is_none() {
                    return true;
                }
                let available = self
                    .task_indexes
                    .borrow()
                    .iter()
                    .filter(|p| p.paused)
                    .map(|p| p.partition_id.clone())
                    .collect::<Vec<_>>();
                if available.is_empty() {
                    info(self.hwnd, "继续分区", "没有已暂停的分区。");
                    return true;
                }
                let names = available.iter().map(|id| self.asset_name(id)).collect();
                if let Some(mut fields) =
                    self.ask("继续分区", &[Field::Choice("已暂停的分区", names, 0)])
                {
                    self.asset_command(Action::PartitionPause {
                        partition_id: available[fields.choice()].clone(),
                        paused: false,
                    });
                }
            }
            ANALYZE => {
                let selected = self.single().and_then(|i| self.record(i));
                let asset = if let Some(record) = &selected {
                    if !record.online {
                        self.status("所选记录没有已确认的在线身份");
                        return true;
                    }
                    match self.menu_asset(&record.source) {
                        Ok(asset) => Some(asset),
                        Err(e) => {
                            self.status(&e.to_string());
                            return true;
                        }
                    }
                } else {
                    self.selected_volume_for_command()
                };
                let folder = if let Some(record) = selected {
                    (record.row.kind == "folder").then_some((
                        record.source.id,
                        record.row.entry,
                        record.reference.generation,
                    ))
                } else if let Page::Browse(b) = &self.tabs.borrow().active().pane {
                    b.location().zip(b.directory.as_ref()).and_then(|(p, d)| {
                        Some((p.volume.id.clone(), p.parent.clone()?, d.generation.clone()))
                    })
                } else {
                    None
                };
                self.analyze_files(asset, folder)
            }
            BATCH => self.batch_progress(),
            REPORT => self.operation_report(),
            CANCEL_OPERATION => self.cancel_operation(),
            _ => return false,
        }
        true
    }
}

fn candidate_label(candidate: &Candidate) -> String {
    let o = &candidate.observation;
    format!(
        "{} · {} · {}{}",
        o.mounts.join("、"),
        o.identity.filesystem.as_deref().unwrap_or("未知"),
        o.model.as_deref().unwrap_or("型号未知"),
        if candidate.weak {
            " · 仅可登记，无法建索引"
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(partition: &str, state: &str, automatic: bool) -> Task {
        Task {
            id: state.into(),
            partition_id: partition.into(),
            kind: "scan".into(),
            mode: IndexMode::ScanOnly,
            automatic,
            state: state.into(),
            created: 1,
            updated: 2,
            error: None,
            phase: None,
        }
    }

    #[test]
    fn disk_labels_distinguish_identical_models_and_keep_unknown_capacity_explicit() {
        assert_ne!(
            disk_label(Some("SSD"), Some(1024), "12345678-a"),
            disk_label(Some("SSD"), Some(1024), "87654321-b")
        );
        assert!(disk_label(None, None, "disk").contains("容量未知"));
        assert!(disk_label(Some("SSD"), Some(1024), "disk").contains("KiB"));
    }

    #[test]
    fn inspector_badges_distinguish_failed_waiting_and_successful_tasks() {
        for (state, label, tone) in [
            ("failed", "失败", inspector::BadgeTone::Danger),
            (
                "needs_confirmation",
                "等待确认",
                inspector::BadgeTone::Warning,
            ),
            ("completed", "已完成", inspector::BadgeTone::Success),
        ] {
            let badge = task_badge(&task("a", state, false));
            assert_eq!(badge.0, label);
            assert!(badge.1 == tone);
        }
    }

    #[test]
    fn status_bar_only_shows_manual_or_long_running_syncs() {
        let mut automatic = task("a", "running", true);
        automatic.kind = "sync".into();
        automatic.updated = 100;
        let mut manual = task("b", "running", false);
        manual.kind = "sync".into();
        manual.updated = 100;
        let mut tasks = [automatic, manual, task("c", "running", false)];
        assert_eq!(status_sync_count(&tasks, 100), 1);
        assert_eq!(status_sync_count(&tasks, 102), 1);
        assert_eq!(status_sync_count(&tasks, 103), 2);
        tasks[0].state = "completed".into();
        tasks[1].state = "failed".into();
        assert_eq!(status_sync_count(&tasks, 104), 0);
    }

    #[test]
    fn task_counts_follow_partition_and_automatic_task_filters() {
        let rows = [
            task("a", "running", false),
            task("a", "completed", true),
            task("a", "needs_confirmation", true),
            task("b", "cancelled", false),
        ];
        assert_eq!(task_counts(&rows, None), [3, 1, 1, 1]);
        assert_eq!(task_counts(&rows, Some("a")), [2, 1, 1, 0]);
        assert_eq!(task_counts(&rows, Some("b")), [1, 0, 0, 1]);
        assert_eq!(
            task_counts(&vec![task("a", "running", false); 8], None),
            [5, 8, 0, 0]
        );
    }
}
