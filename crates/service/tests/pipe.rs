use stashfinder_windows::ipc::status;
use std::process::{Child, Command, Stdio};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn developer_backend_exits_when_its_launcher_closes_stdin() {
    use std::io::Write;
    let name = format!(r"\\.\pipe\StashFinder.dev-lifetime-{}", std::process::id());
    let data = tempfile::tempdir().unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_stashfinder-service"))
            .args(["--foreground", &name, "--watch-stdin", "--data-dir"])
            .arg(data.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert_eq!(status(&name).await.unwrap().process_id, server.0.id());
    // Windows PowerShell writes an encoding preamble when it opens the pipe.
    server
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"\xEF\xBB\xBF")
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    assert!(
        server.0.try_wait().unwrap().is_none(),
        "backend exited while the launcher was still connected"
    );
    drop(server.0.stdin.take());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Some(exit) = server.0.try_wait().unwrap() {
            assert!(exit.success());
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "backend outlived its launcher"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn foreground_backends_cannot_share_a_catalog_even_on_different_pipes() {
    let first = format!(r"\\.\pipe\StashFinder.lock-first-{}", std::process::id());
    let second = format!(r"\\.\pipe\StashFinder.lock-second-{}", std::process::id());
    let data = tempfile::tempdir().unwrap();
    let start = |pipe: &str| {
        Server(
            Command::new(env!("CARGO_BIN_EXE_stashfinder-service"))
                .args(["--foreground", pipe, "--watch-stdin", "--data-dir"])
                .arg(data.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    };
    let mut original = start(&first);
    assert_eq!(status(&first).await.unwrap().process_id, original.0.id());
    let mut duplicate = start(&second);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if let Some(exit) = duplicate.0.try_wait().unwrap() {
            assert!(!exit.success());
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "second backend kept running"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(status(&first).await.unwrap().process_id, original.0.id());
    drop(original.0.stdin.take());
    assert!(original.0.wait().unwrap().success());
    let replacement = start(&second);
    assert_eq!(
        status(&second).await.unwrap().process_id,
        replacement.0.id()
    );
}

#[tokio::test]
async fn connects_to_real_process_rejects_bad_request_and_reconnects() {
    use stashfinder_core::{read_frame, write_frame};
    use tokio::net::windows::named_pipe::ClientOptions;
    let name = format!(r"\\.\pipe\StashFinder.integration-{}", std::process::id());
    let data = tempfile::tempdir().unwrap();
    let server = Server(
        Command::new(env!("CARGO_BIN_EXE_stashfinder-service"))
            .args(["--foreground", &name])
            .arg("--data-dir")
            .arg(data.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let response = status(&name).await.unwrap();
    assert_eq!(response.process_id, server.0.id());
    assert_eq!(response.mode, "foreground");
    assert_eq!(response.registered_partitions, 0);
    for _ in 0..100 {
        let mut client = ClientOptions::new().open(&name).unwrap();
        write_frame(&mut client, br#"{"version":99,"id":2,"action":"status"}"#)
            .await
            .unwrap();
        let reply: stashfinder_core::Reply =
            serde_json::from_slice(&read_frame(&mut client).await.unwrap()).unwrap();
        assert!(matches!(reply.body, stashfinder_core::Response::Error(_)));
        drop(client);
        assert_eq!(status(&name).await.unwrap().process_id, server.0.id());
    }
}

#[tokio::test]
async fn exited_search_client_releases_capacity_without_closing_live_tabs() -> anyhow::Result<()> {
    use stashfinder_core::{Action, Response, index::SearchRequest};
    use stashfinder_windows::ipc::request;
    async fn search(name: &str) -> anyhow::Result<u64> {
        let action = Action::SearchStart(SearchRequest {
            text: "file".into(),
            names_only: false,
            partitions: vec![],
            filesystem_id: None,
            replaces: None,
            options: Default::default(),
        });
        let Response::SearchStarted(id) = request(name, action).await? else {
            anyhow::bail!("unexpected response")
        };
        Ok(id)
    }
    const CLIENT: &str = "STASHFINDER_TEST_EXITING_SEARCH_CLIENT";
    if let Ok(name) = std::env::var(CLIENT) {
        for _ in 0..63 {
            search(&name).await?;
        }
        assert!(
            search(&name)
                .await
                .unwrap_err()
                .to_string()
                .contains("快照过多")
        );
        return Ok(());
    }
    let name = format!(r"\\.\pipe\StashFinder.snapshots-{}", std::process::id());
    let data = tempfile::tempdir()?;
    let server = Server(
        Command::new(env!("CARGO_BIN_EXE_stashfinder-service"))
            .args(["--foreground", &name, "--data-dir"])
            .arg(data.path())
            .stdout(Stdio::null())
            .spawn()?,
    );
    assert_eq!(status(&name).await?.process_id, server.0.id());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while stashfinder_windows::ipc::snapshot(&name).await?.busy {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let live = search(&name).await?;
    let child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "exited_search_client_releases_capacity_without_closing_live_tabs",
        ])
        .env(CLIENT, &name)
        .output()?;
    assert!(child.status.success(), "{child:?}");
    let new = search(&name).await?;
    for id in [live, new] {
        assert!(matches!(
            request(&name, Action::SearchPage { id, offset: 0 }).await?,
            Response::SearchPage(_)
        ));
    }
    Ok(())
}

#[tokio::test]
async fn unavailable_service_has_a_bounded_wait() {
    let start = std::time::Instant::now();
    assert!(
        status(&format!(
            r"\\.\pipe\StashFinder.absent-{}",
            std::process::id()
        ))
        .await
        .is_err()
    );
    assert!(start.elapsed().as_secs() < 5);
}

fn offline_volume() -> stashfinder_core::assets::Observation {
    use stashfinder_core::assets::*;
    Observation {
        candidate_id: "synthetic-restart-fixture".into(),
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
                disk: "fixture-disk".into(),
                partition: "fixture-partition".into(),
            },
            filesystem: Some("NTFS".into()),
            serial: Some(Serial {
                source: "ntfs64".into(),
                value: "1".into(),
            }),
        },
    }
}

#[tokio::test]
async fn restarted_backend_reads_the_migrated_catalog_instead_of_the_anchor() -> anyhow::Result<()>
{
    use stashfinder_service::library::{self, Change};
    use stashfinder_store::{catalog::Catalog, tasks::Tasks};
    use stashfinder_windows::ipc::snapshot;
    let dir = tempfile::tempdir()?;
    let base = dir.path().join("base");
    let mut original = Catalog::open(&base)?;
    Tasks::open(&base)?.set_enabled(false)?;
    let row = original.prepare(&offline_volume(), "原库")?;
    original.finish(&row.partition_id)?;
    let selected = library::switch(
        &base,
        Change::Migrate {
            parent: dir.path(),
            preferences: br#"{"version":1}"#,
        },
        false,
    )?;
    Catalog::open(&selected)?.rename(&row.partition_id, "迁移后")?;
    let name = format!(r"\\.\pipe\StashFinder.migration-{}", std::process::id());
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_stashfinder-service"))
            .args(["--foreground", &name, "--data-dir"])
            .arg(&base)
            .stdout(Stdio::null())
            .spawn()?,
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let data = snapshot(&name).await?;
        if !data.busy {
            assert_eq!(data.assets[0].registration.name, "迁移后");
            assert!(data.assets[0].mounts.is_empty());
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(original.get(&row.partition_id)?.name, "原库");
    let stashfinder_core::Response::LibraryInfo { path, preferences } =
        stashfinder_windows::ipc::request(&name, stashfinder_core::Action::LibraryInfo).await?
    else {
        panic!("missing library information")
    };
    assert_eq!(path, selected);
    assert_eq!(preferences.as_deref(), Some(r#"{"version":1}"#));
    Ok(())
}

#[tokio::test]
async fn long_scan_paths_round_trip_through_search_directory_and_records() -> anyhow::Result<()> {
    use stashfinder_core::{
        Action, Response, browse::DirectoryRequest, file_operations::*, index::SearchRequest,
    };
    use stashfinder_service::scan::{Source, build};
    use stashfinder_store::{catalog::Catalog, volume::Volume};
    use stashfinder_windows::{
        ipc::{request, snapshot},
        scan::ScanEntry,
    };
    use std::sync::atomic::AtomicBool;

    struct Tree;
    impl Source for Tree {
        fn verify(&self) -> anyhow::Result<()> {
            Ok(())
        }
        fn changed(&mut self) -> anyhow::Result<bool> {
            Ok(false)
        }
        fn enumerate(
            &self,
            relative: &[u16],
            _: &AtomicBool,
            consume: &mut dyn FnMut(&[ScanEntry]) -> anyhow::Result<()>,
        ) -> anyhow::Result<()> {
            let entry = |name: &str, attributes| ScanEntry {
                identity: None,
                name: name.encode_utf16().collect(),
                size: None,
                created: None,
                modified: None,
                attributes,
            };
            if relative.is_empty() {
                consume(&[entry("needle-a", 0), entry("needle-d", 0)])?;
            }
            if relative.len() < 10_000 {
                consume(&[entry(&"测".repeat(100), 16)])
            } else {
                consume(&[entry("needle-b", 0), entry("needle-c", 0)])
            }
        }
    }
    let data = tempfile::tempdir()?;
    let mut catalog = Catalog::open(data.path())?;
    stashfinder_store::tasks::Tasks::open(data.path())?;
    let mut device = offline_volume();
    device.identity.filesystem = Some("exFAT".into());
    let row = catalog.prepare(&device, "Archive")?;
    catalog.finish(&row.partition_id)?;
    let mut db = Volume::open(&catalog.volume_path(&row.filesystem_id)?)?;
    build(&mut Tree, &mut db, &AtomicBool::new(false))?;
    drop(db);
    drop(catalog);
    let name = format!(r"\\.\pipe\StashFinder.long-path-{}", std::process::id());
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_stashfinder-service"))
            .args(["--foreground", &name, "--data-dir"])
            .arg(data.path())
            .stdout(Stdio::null())
            .spawn()?,
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while snapshot(&name).await?.busy {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let call = |action| request(&name, action);
    let Response::SearchStarted(id) = call(Action::SearchStart(SearchRequest {
        text: "needle".into(),
        names_only: true,
        partitions: vec![],
        filesystem_id: None,
        replaces: None,
        options: Default::default(),
    }))
    .await?
    else {
        panic!("missing search")
    };
    let prefix = format!("{}\\", "测".repeat(100)).repeat(100);
    for (offset, expected) in [
        "needle-a".into(),
        format!("{prefix}needle-b"),
        format!("{prefix}needle-c"),
        "needle-d".into(),
    ]
    .iter()
    .enumerate()
    {
        let Response::SearchPage(page) = call(Action::SearchBatch {
            id,
            offset,
            limit: 100,
            wait_ms: Some(1000),
        })
        .await?
        else {
            panic!("missing batch")
        };
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.next, (offset < 3).then_some(offset + 1));
        assert_eq!(&page.rows[0].file.path, expected);
    }
    let Response::SearchPage(page) = call(Action::SearchPage { id, offset: 1 }).await? else {
        panic!("missing hit")
    };
    let hit = page.row.unwrap();
    let directory = DirectoryRequest {
        partition_id: row.partition_id.clone(),
        filesystem_id: row.filesystem_id.clone(),
        generation: Some(hit.generation.to_string()),
        revision: Some(hit.revision.to_string()),
        parent: Some(hit.file.parent.clone()),
        offset: 0,
        folders_only: false,
        sort: Default::default(),
        filter: None,
    };
    for offset in 0..2 {
        let Response::Directory(page) = call(Action::Directory(DirectoryRequest {
            offset,
            ..directory.clone()
        }))
        .await?
        else {
            panic!("missing directory")
        };
        assert_eq!(page.ancestors.len(), 101);
        assert_eq!(page.ancestors.last().unwrap().entry, hit.file.parent);
        assert_eq!(
            page.ancestors[12].entry,
            hit.file.parent[..(12 * 101 - 1) * 2]
        );
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.next, (offset == 0).then_some(1));
        assert_eq!(
            page.entries[0].path,
            format!("{prefix}needle-{}", if offset == 0 { 'b' } else { 'c' })
        );
    }
    let Response::SelectionStarted(id) =
        call(Action::FileRecordsBegin(SelectionOrigin::Directory {
            context: EntryRef {
                partition_id: row.partition_id,
                filesystem_id: row.filesystem_id,
                generation: hit.generation.to_string(),
                revision: hit.revision.to_string(),
                entry: hit.file.parent,
            },
            all: false,
            filter: None,
        }))
        .await?
    else {
        panic!("missing selection")
    };
    call(Action::FileSelectionAdd {
        id,
        chunk: SelectionChunk::Entries(vec![hit.file.entry]),
    })
    .await?;
    call(Action::FileSelectionSeal { id }).await?;
    let Response::SelectionPage(page) = call(Action::FileSelectionPage { id, offset: 0 }).await?
    else {
        panic!("missing records")
    };
    assert_eq!(
        String::from_utf16(&record_text(&page.rows, false))?,
        format!("Archive / {prefix}needle-b")
    );
    Ok(())
}

#[tokio::test]
async fn rename_over_real_pipe_survives_process_termination_and_restart() {
    use stashfinder_core::{Action, SEARCH_SNAPSHOT_EXPIRED, file_operations::SelectionOrigin};
    use stashfinder_store::catalog::Catalog;
    use stashfinder_windows::ipc::{request, snapshot};
    let data = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::open(data.path()).unwrap();
    stashfinder_store::tasks::Tasks::open(data.path()).unwrap();
    let row = catalog.prepare(&offline_volume(), "Before").unwrap();
    catalog.finish(&row.partition_id).unwrap();
    {
        use stashfinder_store::volume::*;
        let mut db = Volume::open(&catalog.volume_path(&row.filesystem_id).unwrap()).unwrap();
        let generation = db.begin_generation().unwrap();
        let objects = [
            Object {
                identity: None,
                id: vec![1],
                source: "ntfs64".into(),
                kind: "folder".into(),
                size: None,
                created: None,
                modified: None,
                attributes: 16,
            },
            Object {
                identity: None,
                id: vec![2],
                source: "ntfs64".into(),
                kind: "file".into(),
                size: Some(0),
                created: None,
                modified: None,
                attributes: 0,
            },
        ];
        let entries = [
            Entry {
                id: vec![1],
                object: vec![1],
                parent: None,
                name: vec![92],
            },
            Entry {
                id: vec![2],
                object: vec![2],
                parent: Some(vec![1]),
                name: "offline-result.txt".encode_utf16().collect(),
            },
        ];
        db.write_batch(generation, &objects, &entries, &[], None)
            .unwrap();
        db.complete(generation).unwrap();
        db.publish(generation).unwrap();
    }
    drop(catalog);
    let name = format!(r"\\.\pipe\StashFinder.restart-{}", std::process::id());
    let mut previous_search = None;
    for attempt in 0..2 {
        let server = Server(
            Command::new(env!("CARGO_BIN_EXE_stashfinder-service"))
                .args(["--foreground", &name, "--data-dir"])
                .arg(data.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut connected = false;
        loop {
            let s = match snapshot(&name).await {
                Ok(snapshot) => snapshot,
                Err(error)
                    if !connected
                        && error.is::<tokio::time::error::Elapsed>()
                        && std::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    continue;
                }
                Err(error) => panic!("{error:#}"),
            };
            connected = true;
            if !s.busy {
                assert!(s.error.is_none(), "{:?}", s.error);
                assert_eq!(s.assets[0].registration.filesystem_id, row.filesystem_id);
                if attempt == 1 {
                    assert_eq!(s.assets[0].registration.name, "After");
                    break;
                }
                if s.assets[0].registration.name == "After" {
                    break;
                }
                request(
                    &name,
                    Action::Rename {
                        partition_id: row.partition_id.clone(),
                        name: "After".into(),
                    },
                )
                .await
                .unwrap();
            }
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        let response = request(
            &name,
            Action::SearchStart(stashfinder_core::index::SearchRequest {
                replaces: None,
                filesystem_id: None,
                text: "offline-result".into(),
                names_only: false,
                partitions: vec![],
                options: Default::default(),
            }),
        )
        .await
        .unwrap();
        let stashfinder_core::Response::SearchStarted(id) = response else {
            panic!("search did not start")
        };
        loop {
            let response = request(&name, Action::SearchPage { id, offset: 0 })
                .await
                .unwrap();
            let stashfinder_core::Response::SearchPage(page) = response else {
                panic!("search page missing")
            };
            if page.done {
                assert!(page.error.is_none());
                assert_eq!(page.row.unwrap().file.path, "offline-result.txt");
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        if let Some(stale) = previous_search.replace(id) {
            let error = request(
                &name,
                Action::FileSelectionBegin(SelectionOrigin::Search {
                    id: stale,
                    range: None,
                }),
            )
            .await
            .unwrap_err();
            assert_eq!(error.to_string(), SEARCH_SNAPSHOT_EXPIRED);
        }
        let stashfinder_core::Response::SearchPosition(position) = request(
            &name,
            Action::SearchReselect {
                id,
                previous: id,
                offset: 0,
            },
        )
        .await
        .unwrap() else {
            panic!("search position missing")
        };
        assert_eq!(position, Some(0));
        drop(server);
    }
}
