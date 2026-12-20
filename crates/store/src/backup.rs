//! A backup is a sealed directory. Only a verified, private copy may become a live database.
use crate::{catalog::Catalog, tasks::Tasks, volume::Volume};
use anyhow::{Context, Result, ensure};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use stashfinder_core::assets::{Registration, now};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    path::Path,
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    application: String,
    completed_at: u64,
    files: BTreeMap<String, Member>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    snapshot_at: u64,
    version: u32,
    bytes: u64,
    sha256: String,
}

fn digest(path: &Path) -> Result<(u64, String)> {
    let mut hash = Sha256::new();
    let bytes = io::copy(&mut File::open(path)?, &mut hash)?;
    Ok((bytes, format!("{:x}", hash.finalize())))
}

fn regular(path: &Path) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    let metadata = path
        .symlink_metadata()
        .with_context(|| format!("缺少文件 {}", path.display()))?;
    ensure!(
        metadata.is_file() && metadata.file_attributes() & 0x400 == 0,
        "不是普通文件：{}",
        path.display()
    );
    Ok(())
}

fn member_version(path: &Path, name: &str) -> Result<u32> {
    if name == "preferences.json" {
        let value: serde_json::Value = serde_json::from_reader(File::open(path)?)?;
        ensure!(value["version"] == 1, "用户设置版本不支持");
        return Ok(1);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version = db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))?;
    let max = match name {
        "catalog.sqlite" | "tasks.sqlite" => 3,
        _ => 7,
    };
    ensure!((1..=max).contains(&version), "{name} 的数据库版本不支持");
    // Volume::inspect_manifest performs the volume quick_check during ownership verification.
    ensure!(
        (name.starts_with("volumes/")
            || db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok")
            && !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "{name} 的数据库完整性检查失败"
    );
    Ok(version)
}

fn snapshot(source: &Path, target: &Path) -> Result<u64> {
    regular(source)?;
    let reader = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // Pin a WAL read transaction. Concurrent writers cannot restart the copy indefinitely.
    let tx = reader.unchecked_transaction()?;
    tx.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
    let at = now();
    let mut output = Connection::open(target)?;
    {
        let backup = Backup::new(&tx, &mut output)?;
        loop {
            match backup.step(2048)? {
                StepResult::Done => break,
                StepResult::More => continue,
                _ => anyhow::bail!("数据正在使用，请稍后重试"),
            }
        }
    }
    // The package must be self-contained even when the original database uses WAL.
    let mode: String = output.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
    ensure!(mode == "delete", "无法将快照写入独立数据库");
    Ok(at)
}

fn volume_name(row: &Registration) -> Result<String> {
    ensure!(
        matches!(row.state.as_str(), "ready" | "historical"),
        "分区「{}」尚未完成登记",
        row.name
    );
    let id = Uuid::parse_str(&row.filesystem_id)?;
    ensure!(id.to_string() == row.filesystem_id, "分区库编号无效");
    Ok(format!("volumes/{id}.sqlite"))
}

fn check_owner(path: &Path, row: &Registration) -> Result<()> {
    let saved: Registration = serde_json::from_str(&Volume::inspect_manifest(path)?)?;
    ensure!(
        saved.filesystem_id == row.filesystem_id
            && saved.partition_id == row.partition_id
            && saved.disk_id == row.disk_id
            && saved.observation.identity == row.observation.identity
            && saved.revision == row.revision
            && saved.name == row.name
            && saved.state == row.state,
        "分区「{}」的归属或登记版本不一致，请重试",
        row.name
    );
    Ok(())
}

fn stage(destination: &Path) -> Result<tempfile::TempDir> {
    ensure!(
        destination.is_absolute() && !destination.try_exists()?,
        "目标必须是尚不存在的新目录"
    );
    let dir = tempfile::Builder::new()
        .prefix(".stashfinder-incomplete-")
        .tempdir_in(destination.parent().context("缺少目标父目录")?)?;
    fs::create_dir(dir.path().join("volumes"))?;
    Ok(dir)
}

fn write_new(path: &Path, contents: &[u8]) -> Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

pub fn create(source: &Path, destination: &Path, preferences: &[u8]) -> Result<()> {
    let staging = stage(destination)?;
    let target = staging.path();
    let mut files = BTreeMap::new();
    let mut add = |name: &str| -> Result<()> {
        let path = target.join(name);
        let snapshot_at = if name == "preferences.json" {
            write_new(&path, preferences)?;
            now()
        } else {
            snapshot(&source.join(name), &path).with_context(|| format!("无法备份 {name}"))?
        };
        let version = member_version(&path, name)?;
        let (bytes, sha256) = digest(&path)?;
        files.insert(
            name.to_owned(),
            Member {
                snapshot_at,
                version,
                bytes,
                sha256,
            },
        );
        Ok(())
    };
    add("catalog.sqlite")?;
    let rows = Catalog::read(target)?.list()?;
    add("tasks.sqlite")?;
    add("preferences.json")?;
    for row in &rows {
        let name = volume_name(row)?;
        add(&name)?;
        check_owner(&target.join(name), row)?;
    }
    let manifest = Manifest {
        format: 1,
        application: env!("CARGO_PKG_VERSION").into(),
        completed_at: now(),
        files,
    };
    write_new(
        &target.join("manifest.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
    fs::rename(target, destination).context("无法发布备份目录")?;
    Ok(())
}

pub fn verify_migration(package: &Path) -> Result<()> {
    let manifest: Manifest = serde_json::from_reader(File::open(package.join("manifest.json"))?)?;
    let rows = Catalog::read(package)?.list()?;
    let mut names = vec![
        "catalog.sqlite".to_owned(),
        "tasks.sqlite".into(),
        "preferences.json".into(),
    ];
    for row in rows {
        names.push(volume_name(&row)?);
    }
    ensure!(
        manifest.format == 1 && manifest.files.len() == names.len(),
        "迁移清单无效"
    );
    for name in names {
        let expected = manifest.files.get(&name).context("迁移清单不完整")?;
        let (bytes, hash) = digest(&package.join(&name))?;
        ensure!(
            bytes == expected.bytes && hash == expected.sha256,
            "迁移校验失败：{name}"
        );
    }
    Ok(())
}

pub fn restore(
    package: &Path,
    destination: &Path,
    validate_preferences: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let path = package.join("manifest.json");
    regular(&path).context("备份未完成或缺少清单")?;
    let manifest: Manifest =
        serde_json::from_reader(File::open(&path)?).context("无法读取备份清单")?;
    ensure!(manifest.format == 1, "不支持此备份格式");
    let staging = stage(destination)?;
    let target = staging.path();
    // Never interpret a path supplied by the manifest. Derive members from the verified catalog.
    let copy = |name: &str| -> Result<()> {
        let expected = manifest
            .files
            .get(name)
            .with_context(|| format!("备份清单缺少 {name}"))?;
        let input = package.join(name);
        regular(&input)?;
        let local = target.join(name);
        let mut output = File::create_new(&local)?;
        io::copy(&mut File::open(input)?, &mut output)?;
        output.sync_all()?;
        drop(output);
        let (bytes, hash) = digest(&local)?;
        ensure!(
            bytes == expected.bytes && hash == expected.sha256,
            "备份文件校验失败：{name}"
        );
        ensure!(
            member_version(&local, name)? == expected.version,
            "备份文件版本不符：{name}"
        );
        Ok(())
    };
    copy("catalog.sqlite")?;
    let rows = Catalog::read(target)?.list()?;
    ensure!(
        manifest.files.len() == rows.len() + 3,
        "备份清单与分区数量不符"
    );
    copy("tasks.sqlite")?;
    copy("preferences.json")?;
    validate_preferences(&target.join("preferences.json"))?;
    for row in &rows {
        let name = volume_name(row)?;
        copy(&name)?;
        check_owner(&target.join(name), row)?;
    }
    // Migrate and validate only the private copy. Never replay saved journal creation consent.
    let catalog = Catalog::open(target)?;
    for row in &rows {
        catalog.open_volume(row)?;
    }
    drop(catalog);
    let mut tasks = Tasks::open(target)?;
    for task in tasks.list()? {
        if matches!(task.state.as_str(), "queued" | "running" | "waiting") {
            tasks.set_state(&task.id, "interrupted", Some("从备份恢复，请重新确认任务"))?;
        }
    }
    drop(tasks);
    fs::rename(target, destination).context("无法发布已恢复的目录库")?;
    Ok(())
}
