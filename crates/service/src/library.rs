//! The original data directory is a stable anchor for the backend lock and atomic selector.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use stashfinder_store::{backup, catalog::Catalog, tasks::Tasks};
use stashfinder_windows::{storage, volumes};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const SELECTOR: &str = "library-location.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Location {
    version: u32,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    current: Option<PathBuf>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    previous: Option<PathBuf>,
}

pub enum Change<'a> {
    Restore {
        package: &'a Path,
        parent: &'a Path,
        validate_preferences: fn(&Path) -> Result<()>,
    },
    Migrate {
        parent: &'a Path,
        preferences: &'a [u8],
    },
    Rollback,
}

fn location(base: &Path) -> Result<Option<Location>> {
    let path = base.join(SELECTOR);
    if !path.try_exists()? {
        return Ok(None);
    }
    let value: Location = serde_json::from_reader(fs::File::open(path)?)
        .context("目录库位置记录损坏，未切换或新建目录库")?;
    ensure!(value.version == 1, "目录库位置记录版本不支持");
    ensure!(value.current != value.previous, "目录库位置记录无效");
    Ok(Some(value))
}

pub fn profile_id(root: &Path) -> Option<String> {
    if root.file_name()? != "index" {
        return None;
    }
    let name = root
        .parent()?
        .file_name()?
        .to_str()?
        .strip_prefix("StashFinder-")?;
    Uuid::parse_str(name).ok().map(|id| id.to_string())
}

fn checked(base: &Path, selected: Option<&Path>, protected: bool) -> Result<PathBuf> {
    let root = selected.unwrap_or(base);
    if selected.is_some() {
        ensure!(
            root.is_absolute() && profile_id(root).is_some(),
            "活动目录库位置无效"
        );
        volumes::require_fixed_storage(root)?;
        if protected {
            storage::validate_private_tree(root.parent().context("目录库位置无效")?)?;
        }
    }
    ensure!(
        root.join("catalog.sqlite").is_file()
            && root.join("tasks.sqlite").is_file()
            && root.join("volumes").is_dir(),
        "目录库不完整或磁盘已断开，未创建空库。请检查磁盘或回退到上次位置"
    );
    Ok(root.to_owned())
}

pub fn resolve(base: &Path, protected: bool) -> Result<PathBuf> {
    if let Some(state) = location(base)? {
        return checked(base, state.current.as_deref(), protected);
    }
    // First launch creates the catalog before the task database. Never reset
    // update policy to its defaults if registrations or child stores remain.
    let volumes = base.join("volumes");
    if !base.join("tasks.sqlite").try_exists()?
        && (!volumes.try_exists()? || fs::read_dir(volumes)?.next().is_none())
        && (!base.join("catalog.sqlite").try_exists()? || Catalog::read(base)?.list()?.is_empty())
    {
        return Ok(base.to_owned());
    }
    checked(base, None, protected)
}

pub fn switch(base: &Path, change: Change<'_>, protected: bool) -> Result<PathBuf> {
    let _lock = storage::lock_backend(base)
        .context("请完全退出主窗口、快速搜索和索引后台，再切换目录库")?;
    let state = location(base)?;
    let previous = state.as_ref().and_then(|s| s.current.clone());
    let current = match change {
        Change::Rollback => state.context("尚无可回退的位置")?.previous,
        Change::Restore { parent, .. } | Change::Migrate { parent, .. } => {
            ensure!(
                parent.is_absolute() && parent.is_dir(),
                "请选择已存在的本地目录"
            );
            let parent = parent.canonicalize()?;
            volumes::require_fixed_storage(&parent)?;
            ensure!(
                !parent.starts_with(base.canonicalize()?),
                "新位置不能位于原始目录库内部"
            );
            if let Some(source) = &previous {
                ensure!(!parent.starts_with(source), "新位置不能位于活动目录库内部");
            }
            let container = parent.join(format!("StashFinder-{}", Uuid::new_v4()));
            if protected {
                storage::create_private_directory(&container)?;
            } else {
                fs::create_dir(&container)?;
            }
            let next = container.join("index");
            let prepared = match change {
                Change::Restore {
                    package,
                    validate_preferences,
                    ..
                } => backup::restore(package, &next, validate_preferences),
                Change::Migrate { preferences, .. } => {
                    resolve(base, protected).and_then(|source| {
                        backup::create(&source, &next, preferences)?;
                        backup::verify_migration(&next)?;
                        fs::remove_file(next.join("manifest.json"))?;
                        Ok(())
                    })
                }
                Change::Rollback => unreachable!(),
            };
            prepared.inspect_err(|_| {
                // Remove only the empty container created for this attempt.
                let _ = fs::remove_dir(&container);
            })?;
            if protected {
                fs::copy(base.join("owner.sid"), next.join("owner.sid"))?;
            }
            Some(next)
        }
    };
    let root = checked(base, current.as_deref(), protected)?;
    let catalog = Catalog::read(&root)?;
    for row in catalog.list()? {
        catalog.open_volume(&row)?;
    }
    Tasks::open(&root)?.enabled()?;
    let mut pointer = tempfile::NamedTempFile::new_in(base)?;
    pointer.write_all(&serde_json::to_vec(&Location {
        version: 1,
        current,
        previous,
    })?)?;
    pointer.as_file().sync_all()?;
    pointer
        .persist(base.join(SELECTOR))
        .map_err(|e| e.error)
        .context("切换位置失败，原目录库保留")?;
    Ok(root)
}
