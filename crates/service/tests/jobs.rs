use stashfinder_core::{assets::*, index::*};
use stashfinder_service::jobs::Indexes;
use stashfinder_store::{catalog::Catalog, volume::*};
use std::time::{Duration, Instant};

#[test]
fn offline_filter_excludes_unknown_connections_and_reports_scope_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(temp.path()).unwrap();
    let offline = indexed_asset(&mut catalog, "Offline", "needle.txt");
    let mut online = indexed_asset(&mut catalog, "Online", "needle.txt");
    online.connection = "online".into();
    let mut unknown = indexed_asset(&mut catalog, "Unknown", "needle.txt");
    unknown.connection = "unconfirmed".into();
    let partial = asset_with_index(&mut catalog, "Partial", "other.txt", false);
    let mut snapshot = Snapshot {
        assets: vec![offline, online, unknown, partial],
        ..Default::default()
    };
    let jobs = Indexes::start(temp.path().into());
    let mut request = SearchRequest {
        replaces: None,
        filesystem_id: None,
        text: "needle".into(),
        names_only: false,
        partitions: vec![],
        options: Default::default(),
    };
    request.options.offline_only = true;
    let id = jobs.search(request.clone(), &snapshot).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let page = jobs.page(id, 0).unwrap();
        if page.done {
            assert_eq!(page.total, 1);
            assert_eq!(page.row.unwrap().partition_name, "Offline");
            assert!(
                page.unavailable
                    .iter()
                    .any(|s| s.contains("Partial：部分索引"))
            );
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    request
        .partitions
        .push(snapshot.assets[1].registration.partition_id.clone());
    assert!(
        jobs.search(request.clone(), &snapshot)
            .unwrap_err()
            .to_string()
            .contains("离线")
    );
    request.options.offline_only = false;
    snapshot.assets[1].registration.state = "historical".into();
    assert!(
        jobs.search(request, &snapshot)
            .unwrap_err()
            .to_string()
            .contains("历史")
    );
}

#[test]
fn offline_search_survives_worker_restart_and_rejects_unregistered_scans() {
    let temp = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(temp.path()).unwrap();
    let asset = indexed_asset(&mut catalog, "Offline", "offline.txt");
    let registered = asset.registration.clone();
    let snapshot = Snapshot {
        assets: vec![asset],
        ..Default::default()
    };
    drop(catalog);
    for _ in 0..2 {
        let jobs = Indexes::start(temp.path().into());
        let request = stashfinder_core::browse::DirectoryRequest {
            partition_id: registered.partition_id.clone(),
            filesystem_id: registered.filesystem_id.clone(),
            parent: None,
            generation: None,
            revision: None,
            offset: 0,
            folders_only: false,
            sort: Default::default(),
            filter: None,
        };
        let directory = jobs.runner.directory(&request).unwrap();
        assert_eq!(directory.entries[0].name, "offline.txt");
        assert_eq!(directory.entries[0].entry, [2]);
        assert_eq!(directory.entries[0].parent, [1]);
        assert!(
            jobs.runner
                .directory(&stashfinder_core::browse::DirectoryRequest {
                    filesystem_id: "wrong".into(),
                    ..request.clone()
                })
                .is_err()
        );
        assert!(
            jobs.runner
                .directory(&stashfinder_core::browse::DirectoryRequest {
                    partition_id: "unregistered".into(),
                    ..request
                })
                .is_err()
        );
        assert!(jobs.scan("missing", IndexMode::Journal, &snapshot).is_err());
        assert!(
            jobs.scan(&registered.partition_id, IndexMode::Journal, &snapshot)
                .is_err()
        );
        let scoped = |filesystem_id| SearchRequest {
            replaces: None,
            filesystem_id: Some(filesystem_id),
            text: "offline".into(),
            names_only: false,
            partitions: vec![registered.partition_id.clone()],
            options: Default::default(),
        };
        assert!(
            jobs.search(scoped("replaced".into()), &snapshot)
                .unwrap_err()
                .to_string()
                .contains("搜索范围已失效")
        );
        let id = jobs
            .search(scoped(registered.filesystem_id.clone()), &snapshot)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let page = loop {
            let page = jobs.page(id, 0).unwrap();
            if page.done {
                break page;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(page.error.is_none(), "{:?}", page.error);
        let row = page.row.unwrap();
        assert_eq!(row.file.path, "offline.txt");
        assert_eq!(row.connection, "offline");
        assert_eq!(row.partition_name, "Offline");
        assert!(row.mounts.is_empty());
        assert!(!row.partial);
        assert!(row.indexed_at.is_some());
        assert!(!row.needs_validation);
        let batch = jobs.batch(id, 0, 100).unwrap();
        assert_eq!(batch.total, 1);
        assert_eq!(batch.rows[0].file.path, "offline.txt");
        assert!(batch.row.is_none());
        assert!(jobs.batch(id, 0, 0).is_err());
        assert!(jobs.batch(id, 3, 100).is_err());
        let first_id = id;
        let mut inaccessible = snapshot.clone();
        inaccessible.assets[0].connection = "inaccessible".into();
        inaccessible.assets[0].error = Some("device access unavailable".into());
        let id = jobs
            .search(
                SearchRequest {
                    replaces: None,
                    filesystem_id: None,
                    text: "offline".into(),
                    names_only: false,
                    partitions: vec![],
                    options: Default::default(),
                },
                &inaccessible,
            )
            .unwrap();
        let page = loop {
            let page = jobs.page(id, 0).unwrap();
            if page.done {
                break page;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(page.unavailable.is_empty(), "{:?}", page.unavailable);
        assert_eq!(page.row.unwrap().connection, "inaccessible");
        assert_eq!(
            jobs.page(first_id, 0).unwrap().row.unwrap().connection,
            "offline"
        );
        jobs.cancel_search(first_id);
        assert!(jobs.page(first_id, 0).is_err());
        assert_eq!(
            jobs.page(id, 0).unwrap().row.unwrap().connection,
            "inaccessible"
        );
        jobs.observe(Snapshot::default());
        assert!(jobs.page(id, 0).is_err());
    }
}

#[test]
fn discovery_failure_keeps_local_results_without_reusing_a_mount() {
    use stashfinder_core::Action;
    use stashfinder_service::assets::Assets;

    let temp = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(temp.path()).unwrap();
    let mut device = indexed_asset(&mut catalog, "Disk", "needle.txt")
        .registration
        .observation;
    device.mounts.push("X:\\".into());
    drop(catalog);
    let mut attempt = 0;
    let assets = Assets::start(temp.path().into(), move || {
        attempt += 1;
        match attempt {
            1 => Ok(vec![device.clone()]),
            2 => anyhow::bail!("device discovery failed"),
            _ => Ok(vec![]),
        }
    });
    let jobs = Indexes::start(temp.path().into());
    let deadline = Instant::now() + Duration::from_secs(5);
    for connection in ["online", "unconfirmed", "offline"] {
        if connection != "online" {
            assets.submit(Action::Refresh).unwrap();
        }
        let snapshot = loop {
            let state = assets.snapshot();
            if !state.busy {
                break state;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(snapshot.error.is_some(), connection == "unconfirmed");
        let mut request = SearchRequest {
            replaces: None,
            filesystem_id: None,
            text: "needle".into(),
            names_only: false,
            partitions: vec![],
            options: Default::default(),
        };
        let id = jobs.search(request.clone(), &snapshot).unwrap();
        let row = loop {
            let page = jobs.page(id, 0).unwrap();
            if page.done {
                assert_eq!(page.total, 1);
                break page.row.unwrap();
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(row.connection, connection);
        assert_eq!(row.mounts.is_empty(), connection != "online");
        assert_eq!(row.file.path, "needle.txt");
        if connection == "unconfirmed" {
            use stashfinder_core::file_operations::{SelectionOrigin, record_text};
            request.options.online_only = true;
            assert!(jobs.search(request, &snapshot).is_err());
            let origin = SelectionOrigin::Search {
                id,
                range: Some([0, 0]),
            };
            assert!(jobs.selection_begin(origin.clone(), &snapshot).is_err());
            let selection = jobs.selection_begin_records(origin, &snapshot).unwrap();
            assert_eq!(jobs.selection_seal(selection).unwrap(), 1);
            let records = jobs.selection_page(selection, 0, &snapshot).unwrap();
            assert_eq!(
                String::from_utf16(&record_text(&records.rows, false)).unwrap(),
                "Disk / needle.txt"
            );
        }
    }
}

#[test]
fn catalog_error_is_not_reported_as_an_empty_search() {
    let temp = tempfile::tempdir().unwrap();
    let jobs = Indexes::start(temp.path().into());
    let snapshot = Snapshot {
        error: Some("catalog unavailable".into()),
        ..Default::default()
    };
    assert!(
        jobs.search(
            SearchRequest {
                replaces: None,
                filesystem_id: None,
                text: "".into(),
                names_only: false,
                partitions: vec![],
                options: Default::default()
            },
            &snapshot
        )
        .is_err()
    );
}

fn indexed_asset(catalog: &mut Catalog, name: &str, filename: &str) -> Asset {
    asset_with_index(catalog, name, filename, true)
}

fn asset_with_index(catalog: &mut Catalog, name: &str, filename: &str, complete: bool) -> Asset {
    let observation = Observation {
        candidate_id: "not a source volume".into(),
        disk_number: None,
        model: None,
        disk_bytes: None,
        partition_bytes: None,
        volume_label: None,
        mounts: vec![],
        identity: Identity {
            layout: Layout::Gpt {
                disk: "disk".into(),
                partition: name.into(),
            },
            filesystem: Some("NTFS".into()),
            serial: Some(Serial {
                source: "ntfs64".into(),
                value: "1".into(),
            }),
        },
        capacity: None,
        error: None,
    };
    let registered = catalog.prepare(&observation, name).unwrap();
    catalog.finish(&registered.partition_id).unwrap();
    let mut db = Volume::open(&catalog.volume_path(&registered.filesystem_id).unwrap()).unwrap();
    let g = db.begin_generation().unwrap();
    let objects = [(1u64, "folder", None), (2, "file", Some(7))].map(|(id, kind, size)| Object {
        identity: None,
        id: id.to_le_bytes().to_vec(),
        source: "ntfs64".into(),
        kind: kind.into(),
        size,
        created: None,
        modified: None,
        attributes: 0,
    });
    let entries = [
        Entry {
            id: vec![1],
            object: objects[0].id.clone(),
            parent: None,
            name: vec![92],
        },
        Entry {
            id: vec![2],
            object: objects[1].id.clone(),
            parent: Some(vec![1]),
            name: filename.encode_utf16().collect(),
        },
    ];
    db.write_batch(g, &objects, &entries, &[], None).unwrap();
    if complete {
        db.complete(g).unwrap();
        db.publish(g).unwrap();
    } else {
        db.fail_generation(g, "interrupted").unwrap();
    }
    drop(db);
    Asset {
        registration: catalog.get(&registered.partition_id).unwrap(),
        connection: "offline".into(),
        mounts: vec![],
        error: None,
        capacity_error: None,
    }
}

#[test]
fn video_search_preserves_healthy_partition_when_a_peer_analysis_table_fails() {
    let temp = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(temp.path()).unwrap();
    let healthy = indexed_asset(&mut catalog, "Healthy", "movie.mp4");
    let damaged = indexed_asset(&mut catalog, "Damaged", "movie.mp4");
    let path = catalog
        .volume_path(&damaged.registration.filesystem_id)
        .unwrap();
    let snapshot = Snapshot {
        assets: vec![healthy, damaged],
        ..Default::default()
    };
    let jobs = Indexes::start(temp.path().into());
    let search = || {
        let options = stashfinder_core::search::QueryOptions {
            video_extensions: vec!["mp4".into()],
            ..Default::default()
        };
        let id = jobs
            .search(
                SearchRequest {
                    replaces: None,
                    filesystem_id: None,
                    text: "movie".into(),
                    names_only: false,
                    partitions: vec![],
                    options: Box::new(options),
                },
                &snapshot,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let page = jobs.page(id, 0).unwrap();
            if page.done {
                break page;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    assert_eq!(search().total, 2);
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch("DROP TABLE video_analysis")
        .unwrap();
    let page = search();
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(page.total, 1);
    assert_eq!(page.row.unwrap().partition_name, "Healthy");
    assert_eq!(page.unavailable.len(), 1);
    assert!(page.unavailable[0].contains("Damaged"));
}
