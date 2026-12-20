use stashfinder_core::{Action, assets::*};
use stashfinder_service::assets::Assets;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn observation() -> Observation {
    Observation {
        candidate_id: "volume-a".into(),
        disk_number: Some(0),
        model: Some("Test".into()),
        disk_bytes: Some(2000),
        partition_bytes: Some(1000),
        volume_label: None,
        mounts: vec!["X:\\".into()],
        identity: Identity {
            layout: Layout::Gpt {
                disk: "disk".into(),
                partition: "partition".into(),
            },
            filesystem: Some("NTFS".into()),
            serial: Some(Serial {
                source: "ntfs64".into(),
                value: "1".into(),
            }),
        },
        capacity: Some(Capacity {
            total: 1000,
            free: 500,
            sampled_at: 1,
        }),
        error: None,
    }
}
fn settled(assets: &Assets) -> Snapshot {
    let start = Instant::now();
    loop {
        let s = assets.snapshot();
        if !s.busy {
            return s;
        };
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn registration_lists_unmounted_data_and_probe_errors_but_skips_unsupported_partitions() {
    let root = tempfile::tempdir().unwrap();
    let mut data = observation();
    data.mounts.clear();
    let mut inaccessible = data.clone();
    inaccessible.candidate_id = "locked".into();
    inaccessible.identity.layout = Layout::Unknown;
    inaccessible.error = Some("拒绝访问".into());
    let mut system = inaccessible.clone();
    system.candidate_id = "efi".into();
    system.identity.layout = Layout::UnsupportedPartition;
    system.error = Some("不是受支持的基本数据分区".into());

    let assets = Assets::start(root.path().into(), move || {
        Ok(vec![data.clone(), inaccessible.clone(), system.clone()])
    });
    let snapshot = settled(&assets);
    let candidates: Vec<_> = snapshot
        .candidates
        .iter()
        .map(|c| (c.observation.candidate_id.as_str(), c.blocked.as_deref()))
        .collect();
    assert_eq!(
        candidates,
        [("volume-a", None), ("locked", Some("拒绝访问"))]
    );
}

#[test]
fn weak_registration_requires_records_only_and_stronger_evidence_gets_a_new_library() {
    use stashfinder_store::tasks::Tasks;
    let root = tempfile::tempdir().unwrap();
    let mut device = observation();
    device.identity.layout = Layout::Mbr {
        signature: 12,
        offset: 1048576,
        length: 104857600,
        device: None,
    };
    let found = Arc::new(Mutex::new(device));
    let source = found.clone();
    let assets = Assets::start(root.path().into(), move || {
        Ok(vec![source.lock().unwrap().clone()])
    });
    let tasks = Tasks::open(root.path()).unwrap();
    let register = |state: &Snapshot, auto_index| {
        assets
            .submit(Action::Register {
                version: state.version,
                candidate_id: "volume-a".into(),
                name: "A".into(),
                allow_weak: true,
                auto_index: Some(auto_index),
            })
            .unwrap();
        settled(&assets)
    };
    let initial = settled(&assets);
    assert!(initial.candidates[0].weak);
    let rejected = register(&initial, true);
    assert!(rejected.assets.is_empty());
    assert!(rejected.error.as_deref().unwrap().contains("仅登记"));
    assert!(tasks.list().unwrap().is_empty());

    let saved = register(&rejected, false);
    let original = &saved.assets[0];
    assert_eq!(original.connection, "uncertain");
    assert!(original.error.as_deref().unwrap().contains("刷新"));
    assert!(tasks.paused(&original.registration.partition_id).unwrap());
    assert!(tasks.list().unwrap().is_empty());
    assert!(saved.candidates[0].blocked.is_some());

    if let Layout::Mbr { device, .. } = &mut found.lock().unwrap().identity.layout {
        *device = Some("stable-id".into());
    }
    assets.submit(Action::Refresh).unwrap();
    let refreshed = settled(&assets);
    assert!(!refreshed.candidates[0].weak);
    assert!(refreshed.candidates[0].blocked.is_none());
    let registered = register(&refreshed, true);
    assert_eq!(registered.assets.len(), 2);
    let old = registered
        .assets
        .iter()
        .find(|a| a.registration.partition_id == original.registration.partition_id)
        .unwrap();
    assert_eq!(old.connection, "uncertain");
    assert!(old.mounts.is_empty());
    let new = registered
        .assets
        .iter()
        .find(|a| a.connection == "online")
        .unwrap();
    assert_ne!(
        new.registration.filesystem_id,
        old.registration.filesystem_id
    );
    assert_eq!(
        tasks.list().unwrap()[0].partition_id,
        new.registration.partition_id
    );
    assert!(registered.candidates[0].registered);
}

#[test]
fn a_legacy_weak_build_stops_waiting_without_claiming_the_disk() {
    use stashfinder_core::index::IndexMode;
    use stashfinder_service::supervisor::Runner;
    use stashfinder_store::{catalog::Catalog, tasks::Tasks};
    let root = tempfile::tempdir().unwrap();
    let mut found = observation();
    found.identity.serial = None;
    let mut catalog = Catalog::open(root.path()).unwrap();
    let row = catalog.prepare(&found, "Legacy").unwrap();
    catalog.finish(&row.partition_id).unwrap();
    let mut tasks = Tasks::open(root.path()).unwrap();
    let id = tasks
        .enqueue(&row.partition_id, "build", IndexMode::Journal, false)
        .unwrap()
        .id;
    tasks.set_state(&id, "waiting", None).unwrap();
    let assets = Assets::start(root.path().into(), move || Ok(vec![found.clone()]));
    let runner = Runner::start(root.path().into());
    let snapshot = settled(&assets);
    let start = Instant::now();
    while !runner.ready() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    runner.observe(snapshot.clone());
    let task = tasks.get(&id).unwrap();
    assert_eq!(task.state, "failed");
    assert!(task.error.unwrap().contains("身份"));
    assert!(runner.retry(&id, &snapshot).is_err());
    assert_eq!(
        catalog.get(&row.partition_id).unwrap().filesystem_id,
        row.filesystem_id
    );
}

#[test]
fn registration_can_queue_the_first_index_or_leave_it_for_manual_start() {
    for (auto_index, filesystem) in [(true, "NTFS"), (true, "exFAT"), (false, "NTFS")] {
        let root = tempfile::tempdir().unwrap();
        let mut found = observation();
        found.identity.filesystem = Some(filesystem.into());
        let tasks = stashfinder_store::tasks::Tasks::open(root.path()).unwrap();
        tasks.set_enabled(!auto_index).unwrap();
        let assets = Assets::start(root.path().into(), move || Ok(vec![found.clone()]));
        let before = settled(&assets);
        assets
            .submit(Action::Register {
                version: before.version,
                candidate_id: "volume-a".into(),
                name: "A".into(),
                allow_weak: false,
                auto_index: Some(auto_index),
            })
            .unwrap();
        let after = settled(&assets);
        assert!(after.error.is_none(), "{:?}", after.error);
        let id = &after.assets[0].registration.partition_id;
        assert_eq!(after.assets[0].registration.state, "ready");
        assert_eq!(tasks.paused(id).unwrap(), !auto_index);
        let queued = tasks.list().unwrap();
        if auto_index {
            assert_eq!(queued.len(), 1);
            assert_eq!(
                (&queued[0].partition_id, queued[0].state.as_str()),
                (id, "queued")
            );
            use stashfinder_core::index::IndexMode;
            if filesystem == "NTFS" {
                assert!(matches!(queued[0].mode, IndexMode::Journal));
            } else {
                assert!(matches!(queued[0].mode, IndexMode::ScanOnly));
            }
        } else {
            assert!(queued.is_empty());
        }
    }
}

#[test]
fn background_refresh_keeps_the_snapshot_interactive_and_queues_a_write() {
    let root = tempfile::tempdir().unwrap();
    let (entered, refreshing) = std::sync::mpsc::channel();
    let (resume, paused) = std::sync::mpsc::channel();
    let mut discoveries = 0;
    let assets = Assets::start(root.path().into(), move || {
        discoveries += 1;
        if discoveries == 2 {
            entered.send(()).unwrap();
            paused.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        Ok(vec![observation()])
    });
    let before = settled(&assets);
    assets.refresh_in_background().unwrap();
    refreshing.recv_timeout(Duration::from_secs(5)).unwrap();
    let during = assets.snapshot();
    assert!(!during.busy);
    assert_eq!(during.version, before.version);
    assets.refresh_in_background().unwrap();
    assets
        .submit(Action::Register {
            version: before.version,
            candidate_id: "volume-a".into(),
            name: "Queued".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    assert!(assets.snapshot().busy);
    assert!(assets.submit(Action::Refresh).is_err());
    resume.send(()).unwrap();
    let result = settled(&assets);
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.assets[0].registration.name, "Queued");
}

#[test]
fn index_writer_does_not_make_device_refresh_fail() {
    let root = tempfile::tempdir().unwrap();
    let fixtures = Arc::new(Mutex::new(vec![observation()]));
    let source = fixtures.clone();
    let assets = Assets::start(root.path().into(), move || {
        Ok(source.lock().unwrap().clone())
    });
    let snapshot = settled(&assets);
    assets
        .submit(Action::Register {
            version: snapshot.version,
            candidate_id: "volume-a".into(),
            name: "A".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    let registered = settled(&assets);
    let catalog = stashfinder_store::catalog::Catalog::read(root.path()).unwrap();
    let path = catalog
        .volume_path(&registered.assets[0].registration.filesystem_id)
        .unwrap();
    let mut writer = rusqlite::Connection::open(path).unwrap();
    let transaction = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    fixtures.lock().unwrap()[0].capacity.as_mut().unwrap().free = 250;

    assets.submit(Action::Refresh).unwrap();
    let deferred = settled(&assets);
    assert!(deferred.error.is_none());
    assert_eq!(deferred.assets[0].connection, "online");
    assert!(
        deferred.assets[0].error.is_none(),
        "{:?}",
        deferred.assets[0].error
    );
    assert!(deferred.assets[0].capacity_error.is_some());
    assert_eq!(
        deferred.assets[0]
            .registration
            .observation
            .capacity
            .as_ref()
            .unwrap()
            .free,
        500
    );

    transaction.commit().unwrap();
    assets.submit(Action::Refresh).unwrap();
    let refreshed = settled(&assets);
    assert!(refreshed.assets[0].error.is_none());
    assert!(refreshed.assets[0].capacity_error.is_none());
    assert_eq!(
        refreshed.assets[0]
            .registration
            .observation
            .capacity
            .as_ref()
            .unwrap()
            .free,
        250
    );
}

#[test]
fn replaced_filesystem_is_historical_and_new_instance_requires_registration() {
    let root = tempfile::tempdir().unwrap();
    let fixtures = Arc::new(Mutex::new(vec![observation()]));
    let source = fixtures.clone();
    let assets = Assets::start(root.path().into(), move || {
        Ok(source.lock().unwrap().clone())
    });
    let s = settled(&assets);
    assets
        .submit(Action::Register {
            version: s.version,
            candidate_id: "volume-a".into(),
            name: "Old".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    let old = settled(&assets).assets[0].registration.clone();
    fixtures.lock().unwrap()[0]
        .identity
        .serial
        .as_mut()
        .unwrap()
        .value = "2".into();
    assets.submit(Action::Refresh).unwrap();
    let s = settled(&assets);
    assert_eq!(s.assets[0].connection, "historical");
    assert_eq!(s.assets[0].registration.state, "historical");
    assert!(s.candidates[0].blocked.is_none());
    assets
        .submit(Action::Register {
            version: s.version,
            candidate_id: "volume-a".into(),
            name: "New".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    let s = settled(&assets);
    assert_eq!(s.assets.len(), 2);
    assert_eq!(s.assets[0].registration.filesystem_id, old.filesystem_id);
    assert_eq!(s.assets[0].registration.name, "Old");
    assert_eq!(s.assets[1].connection, "online");
    assert_ne!(s.assets[1].registration.filesystem_id, old.filesystem_id);
}
#[test]
fn registers_only_selected_partition_and_rejects_changed_candidate() {
    let root = tempfile::tempdir().unwrap();
    let fixtures = Arc::new(Mutex::new(vec![observation()]));
    let source = fixtures.clone();
    let assets = Assets::start(root.path().into(), move || {
        Ok(source.lock().unwrap().clone())
    });
    let s = settled(&assets);
    assert!(s.assets.is_empty());
    assert_eq!(s.candidates.len(), 1);
    fixtures.lock().unwrap()[0]
        .identity
        .serial
        .as_mut()
        .unwrap()
        .value = "2".into();
    assets
        .submit(Action::Register {
            version: s.version,
            candidate_id: "volume-a".into(),
            name: "A".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    let s = settled(&assets);
    assert!(s.error.is_some());
    assert!(s.assets.is_empty());
    assets.submit(Action::Refresh).unwrap();
    let s = settled(&assets);
    assets
        .submit(Action::Register {
            version: s.version,
            candidate_id: "volume-a".into(),
            name: "A".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    let s = settled(&assets);
    assert_eq!(s.assets.len(), 1);
    assert!(s.error.is_none(), "{:?}", s.error);
    assert!(s.candidates[0].registered);
    let id = s.assets[0].registration.partition_id.clone();
    fixtures.lock().unwrap().clear();
    assets.submit(Action::Refresh).unwrap();
    let s = settled(&assets);
    assert_eq!(s.assets[0].connection, "offline");
    assert_eq!(
        s.assets[0]
            .registration
            .observation
            .capacity
            .as_ref()
            .unwrap()
            .free,
        500
    );
    assets
        .submit(Action::Rename {
            partition_id: id,
            name: "离线盘".into(),
        })
        .unwrap();
    assert_eq!(settled(&assets).assets[0].registration.name, "离线盘");
}

#[test]
fn duplicate_identity_is_blocked_without_registration() {
    let root = tempfile::tempdir().unwrap();
    let a = observation();
    let mut b = a.clone();
    b.candidate_id = "volume-b".into();
    let assets = Assets::start(root.path().into(), move || Ok(vec![a.clone(), b.clone()]));
    let s = settled(&assets);
    assert!(s.candidates.iter().all(|c| c.blocked.is_some()));
    assets
        .submit(Action::Register {
            version: s.version,
            candidate_id: "volume-a".into(),
            name: "A".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    assert!(settled(&assets).assets.is_empty());
}

#[test]
fn failed_discovery_keeps_registration_but_does_not_claim_offline_or_accept_stale_pages() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let root = tempfile::tempdir().unwrap();
    let fail = Arc::new(AtomicBool::new(false));
    let flag = fail.clone();
    let assets = Assets::start(root.path().into(), move || {
        anyhow::ensure!(!flag.load(Ordering::SeqCst), "discovery failed");
        Ok(vec![observation()])
    });
    let initial = settled(&assets);
    assets
        .submit(Action::Register {
            version: initial.version,
            candidate_id: "volume-a".into(),
            name: "A".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    let registered = settled(&assets);
    assert!(registered.error.is_none());
    assert!(assets.page(Some(initial.version), 0).is_err());
    assert!(
        assets
            .submit(Action::Register {
                version: initial.version,
                candidate_id: "volume-a".into(),
                name: "A".into(),
                allow_weak: false,
                auto_index: None,
            })
            .is_err()
    );
    fail.store(true, Ordering::SeqCst);
    assets.submit(Action::Refresh).unwrap();
    let failed = settled(&assets);
    assert!(failed.error.is_some());
    assert_eq!(failed.assets[0].connection, "unconfirmed");
    assert_eq!(
        failed.assets[0].registration.filesystem_id,
        registered.assets[0].registration.filesystem_id
    );
    assert!(failed.candidates.is_empty());
}

#[test]
fn capacity_failure_keeps_last_sample_without_marking_partition_inaccessible() {
    let root = tempfile::tempdir().unwrap();
    let fixtures = Arc::new(Mutex::new(vec![observation()]));
    let source = fixtures.clone();
    let assets = Assets::start(root.path().into(), move || {
        Ok(source.lock().unwrap().clone())
    });
    let s = settled(&assets);
    assets
        .submit(Action::Register {
            version: s.version,
            candidate_id: "volume-a".into(),
            name: "A".into(),
            allow_weak: false,
            auto_index: None,
        })
        .unwrap();
    settled(&assets);
    fixtures.lock().unwrap()[0].capacity = None;
    assets.submit(Action::Refresh).unwrap();
    let s = settled(&assets);
    let a = &s.assets[0];
    assert_eq!(a.connection, "online");
    assert!(a.error.is_none());
    assert!(a.capacity_error.is_some());
    let c = a.registration.observation.capacity.as_ref().unwrap();
    assert_eq!((c.free, c.sampled_at), (500, 1));
    fixtures.lock().unwrap()[0].capacity = Some(Capacity {
        total: 1000,
        free: 250,
        sampled_at: 2,
    });
    assets.submit(Action::Refresh).unwrap();
    let s = settled(&assets);
    assert!(s.assets[0].capacity_error.is_none());
    assert_eq!(
        s.assets[0]
            .registration
            .observation
            .capacity
            .as_ref()
            .unwrap()
            .free,
        250
    );
}
