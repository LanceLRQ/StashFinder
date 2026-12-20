use stashfinder_core::assets::*;
use stashfinder_store::catalog::Catalog;

#[test]
fn backup_includes_wal_history_settings_and_only_committed_changes() -> anyhow::Result<()> {
    use stashfinder_core::{index::IndexMode, search::Query};
    use stashfinder_store::{
        backup,
        search::SearchIndex,
        tasks::Tasks,
        volume::{Entry, Object},
    };
    use std::sync::atomic::AtomicBool;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("original");
    let package = tmp.path().join("备份");
    let dest = tmp.path().join("restored");
    let mut catalog = Catalog::open(&root)?;
    let mut tasks = Tasks::open(&root)?;
    let old = catalog.prepare(&observed("old"), "历史盘")?;
    catalog.finish(&old.partition_id)?;
    catalog.archive(&old.partition_id)?;
    let row = catalog.prepare(&observed("live"), "盘")?;
    catalog.finish(&row.partition_id)?;
    catalog.rename(&row.partition_id, "资料盘")?;
    tasks.set_enabled(false)?;
    tasks.set_paused(&row.partition_id, true)?;
    tasks.set_scan_mode(&row.partition_id, true)?;
    let queued = tasks.enqueue(&row.partition_id, "build", IndexMode::CreateJournal, false)?;
    let mut volume = catalog.open_volume(&catalog.get(&row.partition_id)?)?;
    let g = volume.begin_generation()?;
    let objects = [1u8, 2].map(|id| Object {
        id: vec![id],
        kind: if id == 1 { "folder" } else { "file" }.into(),
        source: "path".into(),
        identity: None,
        size: None,
        created: None,
        modified: None,
        attributes: 0,
    });
    let entries = [1u8, 2].map(|id| Entry {
        id: vec![id],
        object: vec![id],
        parent: (id == 2).then_some(vec![1]),
        name: if id == 1 {
            vec![92]
        } else {
            "needle.mkv".encode_utf16().collect()
        },
    });
    volume.write_batch(g, &objects, &entries, &[], None)?;
    volume.complete(g)?;
    volume.publish_snapshot(g)?;
    let writer = rusqlite::Connection::open(catalog.volume_path(&row.filesystem_id)?)?;
    writer.execute_batch(
        "PRAGMA wal_autocheckpoint=0; UPDATE capacity_snapshot SET free=125;
        BEGIN IMMEDIATE; UPDATE capacity_snapshot SET free=1;",
    )?;
    let prefs = br#"{"version":1,"categories":["video"],"search_bookmarks":["saved"],"filter_presets":["film"]}"#;
    backup::create(&root, &package, prefs)?;
    writer.execute_batch("ROLLBACK")?;
    catalog.rename(&row.partition_id, "改名后")?;
    backup::restore(&package, &dest, |_| Ok(()))?;
    let restored = Catalog::read(&dest)?;
    assert_eq!(restored.get(&old.partition_id)?.state, "historical");
    restored.health(&old.filesystem_id)?;
    let current = restored.get(&row.partition_id)?;
    assert_eq!(current.name, "资料盘");
    let volume = restored.open_volume(&current)?;
    assert_eq!(volume.capacity()?.unwrap().free, 125);
    let index = SearchIndex::load(&volume)?.unwrap();
    let results = index.search(
        &Query::parse("needle", true)?,
        &[],
        10,
        &AtomicBool::new(false),
    )?;
    assert_eq!(results.rows[0].path, "needle.mkv");
    let saved = Tasks::open(&dest)?;
    assert!(!saved.enabled()?);
    assert!(saved.paused(&row.partition_id)? && saved.scan_mode(&row.partition_id)?);
    assert_eq!(saved.get(&queued.id)?.state, "interrupted");
    assert_eq!(tasks.get(&queued.id)?.state, "queued");
    assert_eq!(std::fs::read(dest.join("preferences.json"))?, prefs);
    assert_eq!(catalog.get(&row.partition_id)?.name, "改名后");
    Ok(())
}

#[test]
fn backup_is_never_published_incomplete_and_restore_never_overwrites() -> anyhow::Result<()> {
    use stashfinder_store::{backup, tasks::Tasks};
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("source");
    let package = temp.path().join("backup");
    let dest = temp.path().join("new");
    let mut catalog = Catalog::open(&root)?;
    Tasks::open(&root)?;
    let row = catalog.prepare(&observed("disk"), "保留")?;
    let prefs = br#"{"version":1}"#;
    assert!(backup::create(&root, &package, prefs).is_err());
    assert!(!package.exists());
    catalog.finish(&row.partition_id)?;
    let other = catalog.prepare(&observed("other"), "其他分区")?;
    catalog.finish(&other.partition_id)?;
    backup::create(&root, &package, prefs)?;
    assert!(backup::create(&root, &package, prefs).is_err());
    assert!(backup::restore(&package, &root, |_| Ok(())).is_err());
    let manifest = package.join("manifest.json");
    let original = std::fs::read(&manifest)?;
    let mut future: serde_json::Value = serde_json::from_slice(&original)?;
    future["format"] = 999.into();
    std::fs::write(&manifest, serde_json::to_vec(&future)?)?;
    assert!(backup::restore(&package, &dest, |_| Ok(())).is_err());
    std::fs::remove_file(&manifest)?;
    assert!(backup::restore(&package, &dest, |_| Ok(())).is_err());
    std::fs::write(&manifest, &original)?;
    std::fs::write(package.join("preferences.json"), br#"{"version":2}"#)?;
    assert!(backup::restore(&package, &dest, |_| Ok(())).is_err());
    std::fs::write(package.join("preferences.json"), prefs)?;
    let child = package
        .join("volumes")
        .join(format!("{}.sqlite", row.filesystem_id));
    let other_name = format!("volumes/{}.sqlite", other.filesystem_id);
    let mut swapped: serde_json::Value = serde_json::from_slice(&original)?;
    swapped["files"][format!("volumes/{}.sqlite", row.filesystem_id)] =
        swapped["files"][&other_name].clone();
    std::fs::write(&manifest, serde_json::to_vec(&swapped)?)?;
    std::fs::copy(package.join(&other_name), &child)?;
    assert!(
        backup::restore(&package, &dest, |_| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("归属")
    );
    std::fs::write(child, b"broken")?;
    assert!(backup::restore(&package, &dest, |_| Ok(())).is_err());
    assert!(!dest.exists());
    catalog.health(&row.filesystem_id)?;
    Ok(())
}

#[test]
fn removing_a_partition_removes_only_its_catalog_and_index_and_allows_registration_again() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(root.path()).unwrap();
    let source = root.path().join("source.txt");
    std::fs::write(&source, "keep").unwrap();
    let first = catalog.prepare(&observed("a"), "A").unwrap();
    let second = catalog.prepare(&observed("b"), "B").unwrap();
    for row in [&first, &second] {
        catalog.finish(&row.partition_id).unwrap();
    }
    catalog.remove(&first.partition_id).unwrap();
    assert!(catalog.get(&first.partition_id).is_err());
    assert!(!catalog.volume_path(&first.filesystem_id).unwrap().exists());
    catalog.health(&second.filesystem_id).unwrap();
    assert_eq!(std::fs::read_to_string(source).unwrap(), "keep");
    let replacement = catalog.prepare(&observed("a"), "A").unwrap();
    assert_ne!(replacement.filesystem_id, first.filesystem_id);
    catalog.finish(&replacement.partition_id).unwrap();
}

#[test]
fn opening_a_registered_volume_checks_ownership_and_recovery_revision() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(root.path()).unwrap();
    let row = catalog.prepare(&observed("a"), "A").unwrap();
    assert!(catalog.open_volume(&row).is_err());
    catalog.finish(&row.partition_id).unwrap();
    let row = catalog.get(&row.partition_id).unwrap();
    let child = catalog.open_volume(&row).unwrap();
    let mut foreign = row.clone();
    foreign.partition_id = "foreign".into();
    child
        .set_manifest(&serde_json::to_string(&foreign).unwrap())
        .unwrap();
    assert!(
        catalog
            .open_volume(&row)
            .err()
            .unwrap()
            .to_string()
            .contains("归属不一致")
    );
    let mut stale = row.clone();
    stale.name = "Old name".into();
    child
        .set_manifest(&serde_json::to_string(&stale).unwrap())
        .unwrap();
    assert!(
        catalog
            .open_volume(&row)
            .err()
            .unwrap()
            .to_string()
            .contains("恢复副本")
    );
}

#[test]
fn read_only_catalog_does_not_initialize_pending_children() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(root.path()).unwrap();
    let pending = catalog.prepare(&observed("pending"), "Pending").unwrap();
    let path = catalog.volume_path(&pending.filesystem_id).unwrap();
    drop(catalog);
    let reader = Catalog::read(root.path()).unwrap();
    assert_eq!(
        reader.get(&pending.partition_id).unwrap().state,
        "preparing"
    );
    assert!(!path.exists());
    assert!(Catalog::read(&root.path().join("missing")).is_err());
    assert!(!root.path().join("missing").exists());
}

#[test]
fn foreign_m1_database_is_not_migrated_during_health_or_startup() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(root.path()).unwrap();
    let row = catalog.prepare(&observed("a"), "A").unwrap();
    catalog.finish(&row.partition_id).unwrap();
    let path = catalog.volume_path(&row.filesystem_id).unwrap();
    let mut foreign = catalog.get(&row.partition_id).unwrap();
    foreign.partition_id = "foreign".into();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "UPDATE manifest SET value=?1",
        [serde_json::to_string(&foreign).unwrap()],
    )
    .unwrap();
    db.execute_batch(
        "ALTER TABLE objects DROP COLUMN attributes;
        ALTER TABLE generations DROP COLUMN phase; ALTER TABLE generations DROP COLUMN started;
        ALTER TABLE generations DROP COLUMN completed; ALTER TABLE generations DROP COLUMN error;
        DROP INDEX paths_parent; PRAGMA user_version=1;",
    )
    .unwrap();
    drop(db);
    assert!(catalog.health(&row.filesystem_id).is_err());
    drop(catalog);
    drop(Catalog::open(root.path()).unwrap());
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

fn observed(partition: &str) -> Observation {
    Observation {
        candidate_id: format!("volume-{partition}"),
        disk_number: Some(1),
        model: Some("test".into()),
        disk_bytes: Some(1000),
        partition_bytes: Some(500),
        volume_label: None,
        mounts: vec!["X:\\".into()],
        identity: Identity {
            layout: Layout::Gpt {
                disk: "disk-a".into(),
                partition: partition.into(),
            },
            filesystem: Some("NTFS".into()),
            serial: Some(Serial {
                source: "ntfs64".into(),
                value: partition.into(),
            }),
        },
        capacity: Some(Capacity {
            total: 500,
            free: 250,
            sampled_at: 123,
        }),
        error: None,
    }
}

#[test]
fn observation_defers_during_index_write_and_recovers_on_next_refresh() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(root.path()).unwrap();
    let row = catalog.prepare(&observed("busy"), "Busy").unwrap();
    catalog.finish(&row.partition_id).unwrap();
    let before = catalog.get(&row.partition_id).unwrap();
    let path = catalog.volume_path(&row.filesystem_id).unwrap();
    let mut writer = rusqlite::Connection::open(&path).unwrap();
    let transaction = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let mut fresh = observed("busy");
    fresh.capacity.as_mut().unwrap().free = 100;
    fresh.capacity.as_mut().unwrap().sampled_at = 456;
    fresh.mounts = vec!["Y:\\".into()];

    // A held index transaction must not turn an online partition into an error.
    assert!(!catalog.observe(&row.partition_id, &fresh).unwrap());
    let deferred = catalog.get(&row.partition_id).unwrap();
    assert_eq!(deferred.observation.mounts, ["X:\\"]);
    assert_eq!(deferred.observation.capacity.unwrap().sampled_at, 123);
    assert_eq!(deferred.last_seen, before.last_seen);
    catalog.health(&row.filesystem_id).unwrap();
    transaction.commit().unwrap();

    assert!(catalog.observe(&row.partition_id, &fresh).unwrap());
    let updated = catalog.get(&row.partition_id).unwrap();
    assert_eq!(updated.observation.mounts, ["Y:\\"]);
    assert_eq!(updated.observation.capacity.unwrap().free, 100);
    let volume = stashfinder_store::volume::Volume::open(&path).unwrap();
    assert_eq!(volume.capacity().unwrap().unwrap().sampled_at, 456);
    let saved: Registration = serde_json::from_str(&volume.manifest().unwrap()).unwrap();
    assert_eq!(saved.observation.mounts, ["Y:\\"]);
    assert_eq!(saved.observation.capacity.unwrap().free, 100);
}

#[test]
fn interrupted_registration_recovers_and_rename_survives_restart() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let a = db.prepare(&observed("a"), "Movies").unwrap();
    assert_eq!(a.state, "preparing");
    drop(db);
    let mut db = Catalog::open(root.path()).unwrap();
    let rows = db.list().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, "ready");
    assert_eq!(rows[0].filesystem_id, a.filesystem_id);
    db.rename(&a.partition_id, "电影").unwrap();
    drop(db);
    let db = Catalog::open(root.path()).unwrap();
    assert_eq!(db.list().unwrap()[0].name, "电影");
    assert!(db.health(&a.filesystem_id).is_ok());
}

#[test]
fn missing_ready_database_is_not_recreated_and_other_partition_survives() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let a = db.prepare(&observed("a"), "A").unwrap();
    db.finish(&a.partition_id).unwrap();
    let b = db.prepare(&observed("b"), "B").unwrap();
    db.finish(&b.partition_id).unwrap();
    let path = db.volume_path(&a.filesystem_id).unwrap();
    std::fs::remove_file(&path).unwrap();
    drop(db);
    let db = Catalog::open(root.path()).unwrap();
    assert!(!path.exists());
    assert!(db.health(&a.filesystem_id).is_err());
    assert!(db.health(&b.filesystem_id).is_ok());
    assert_eq!(db.list().unwrap().len(), 2);
}

#[test]
fn corrupt_catalog_is_not_replaced_and_recovery_is_separate() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let a = db.prepare(&observed("a"), "A").unwrap();
    db.finish(&a.partition_id).unwrap();
    drop(db);
    let file = root.path().join("catalog.sqlite");
    std::fs::write(&file, b"corrupt catalog").unwrap();
    assert!(Catalog::open(root.path()).is_err());
    let recovered = root.path().join("recovered");
    let report = Catalog::recover(root.path(), &recovered).unwrap();
    assert!(report.is_empty());
    assert_eq!(
        Catalog::open(&recovered).unwrap().list().unwrap()[0].name,
        "A"
    );
    assert_eq!(std::fs::read(file).unwrap(), b"corrupt catalog");
}

#[test]
fn foreign_child_is_not_modified_by_observation() {
    use stashfinder_store::volume::Volume;
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let a = db.prepare(&observed("a"), "A").unwrap();
    db.finish(&a.partition_id).unwrap();
    let child = Volume::open(&db.volume_path(&a.filesystem_id).unwrap()).unwrap();
    let mut foreign = db.get(&a.partition_id).unwrap();
    foreign.partition_id = "foreign".into();
    child
        .set_manifest(&serde_json::to_string(&foreign).unwrap())
        .unwrap();
    let mut fresh = observed("a");
    fresh.capacity.as_mut().unwrap().free = 100;
    assert!(db.observe(&a.partition_id, &fresh).is_err());
    assert_eq!(child.capacity().unwrap().unwrap().free, 250);
}

#[test]
fn missing_catalog_with_existing_children_requires_recovery() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let row = db.prepare(&observed("a"), "A").unwrap();
    db.finish(&row.partition_id).unwrap();
    drop(db);
    std::fs::remove_file(root.path().join("catalog.sqlite")).unwrap();
    assert!(Catalog::open(root.path()).is_err());
    assert!(!root.path().join("catalog.sqlite").exists());
}

#[test]
fn completed_child_before_catalog_commit_recovers_and_corrupt_child_is_isolated() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let a = db.prepare(&observed("a"), "A").unwrap();
    let mut ready = a.clone();
    ready.state = "ready".into();
    drop(
        stashfinder_store::volume::Volume::create(
            &db.volume_path(&a.filesystem_id).unwrap(),
            &serde_json::to_string(&ready).unwrap(),
        )
        .unwrap(),
    );
    drop(db);
    let mut db = Catalog::open(root.path()).unwrap();
    assert_eq!(db.get(&a.partition_id).unwrap().state, "ready");
    let b = db.prepare(&observed("b"), "B").unwrap();
    db.finish(&b.partition_id).unwrap();
    let broken = db.volume_path(&a.filesystem_id).unwrap();
    std::fs::write(&broken, b"broken child").unwrap();
    drop(db);
    let db = Catalog::open(root.path()).unwrap();
    assert!(db.health(&a.filesystem_id).is_err());
    assert!(db.health(&b.filesystem_id).is_ok());
    assert_eq!(std::fs::read(broken).unwrap(), b"broken child");
}

#[test]
fn retry_allocates_a_new_child_and_missing_capacity_keeps_last_success() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let a = db.prepare(&observed("a"), "A").unwrap();
    let broken = db.volume_path(&a.filesystem_id).unwrap();
    std::fs::write(&broken, b"incomplete").unwrap();
    assert!(db.finish(&a.partition_id).is_err());
    db.retry(&a.partition_id, &observed("a")).unwrap();
    let ready = db.get(&a.partition_id).unwrap();
    assert_ne!(a.filesystem_id, ready.filesystem_id);
    assert_eq!(std::fs::read(broken).unwrap(), b"incomplete");
    let mut fresh = observed("a");
    fresh.capacity = None;
    fresh.mounts = vec!["Y:\\".into()];
    db.observe(&a.partition_id, &fresh).unwrap();
    let row = db.get(&a.partition_id).unwrap();
    assert_eq!(row.observation.capacity.unwrap().sampled_at, 123);
    assert_eq!(row.observation.mounts, ["Y:\\"]);
}

#[test]
fn recovery_does_not_choose_arbitrarily_between_conflicting_manifests() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(root.path()).unwrap();
    let a = db.prepare(&observed("a"), "Original").unwrap();
    db.finish(&a.partition_id).unwrap();
    let mut conflicting = db.get(&a.partition_id).unwrap();
    conflicting.filesystem_id = uuid::Uuid::new_v4().to_string();
    conflicting.name = "Conflicting".into();
    drop(
        stashfinder_store::volume::Volume::create(
            &db.volume_path(&conflicting.filesystem_id).unwrap(),
            &serde_json::to_string(&conflicting).unwrap(),
        )
        .unwrap(),
    );
    drop(db);
    let destination = root.path().join("recovered");
    assert_eq!(
        Catalog::recover(root.path(), &destination).unwrap().len(),
        2
    );
    assert!(
        Catalog::open(&destination)
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn crash_child() {
    let Ok(root) = std::env::var("STASHFINDER_TEST_CRASH_ROOT") else {
        return;
    };
    let stage = std::env::var("STASHFINDER_TEST_CRASH_STAGE").unwrap();
    let mut db = Catalog::open(std::path::Path::new(&root)).unwrap();
    let mut row = db.prepare(&observed("crash"), "Crash fixture").unwrap();
    if stage == "child" {
        row.state = "ready".into();
        let _child = stashfinder_store::volume::Volume::create(
            &db.volume_path(&row.filesystem_id).unwrap(),
            &serde_json::to_string(&row).unwrap(),
        )
        .unwrap();
        std::process::exit(43);
    }
    if stage == "ready" {
        db.finish(&row.partition_id).unwrap();
    }
    // Bypass Rust destructors/checkpointing; the OS closes SQLite handles.
    std::process::exit(43);
}

#[test]
fn all_registration_commit_boundaries_survive_abrupt_process_exit() {
    for stage in ["preparing", "child", "ready"] {
        let root = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_child"])
            .env("STASHFINDER_TEST_CRASH_ROOT", root.path())
            .env("STASHFINDER_TEST_CRASH_STAGE", stage)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(43));
        let db = Catalog::open(root.path()).unwrap();
        let rows = db.list().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, "ready");
        assert!(db.health(&rows[0].filesystem_id).is_ok(), "{stage}");
    }
}
