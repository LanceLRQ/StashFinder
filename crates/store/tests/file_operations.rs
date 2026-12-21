use stashfinder_core::file_operations::*;
use stashfinder_store::{file_operations, volume::*};

fn fixture(path: &std::path::Path) -> (Volume, EntryRef) {
    let mut db = Volume::create(path, r#"{"partition_id":"p","filesystem_id":"fs"}"#).unwrap();
    let g = db.begin_generation().unwrap();
    let objects = [(5, true), (7, true), (8, false)].map(|(id, folder)| Object {
        identity: None,
        id: (id as u64).to_le_bytes().to_vec(),
        source: "ntfs64".into(),
        kind: if folder { "folder" } else { "file" }.into(),
        size: None,
        created: None,
        modified: None,
        attributes: if folder { 16 } else { 0 },
    });
    let entries = [
        Entry {
            id: vec![1],
            object: 5u64.to_le_bytes().to_vec(),
            parent: None,
            name: vec![92],
        },
        Entry {
            id: vec![2],
            object: 7u64.to_le_bytes().to_vec(),
            parent: Some(vec![1]),
            name: "资料".encode_utf16().collect(),
        },
        Entry {
            id: vec![3],
            object: 8u64.to_le_bytes().to_vec(),
            parent: Some(vec![2]),
            name: vec![0xd800, 46, 116, 120, 116],
        },
        Entry {
            id: vec![4],
            object: 8u64.to_le_bytes().to_vec(),
            parent: Some(vec![1]),
            name: "link.txt".encode_utf16().collect(),
        },
    ];
    db.write_batch(g, &objects, &entries, &[], None).unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    let sql = rusqlite::Connection::open(path).unwrap();
    let revision: i64 = sql
        .query_row("SELECT revision FROM generations WHERE id=?1", [g], |r| {
            r.get(0)
        })
        .unwrap();
    (
        db,
        EntryRef {
            partition_id: "p".into(),
            filesystem_id: "fs".into(),
            generation: g.to_string(),
            revision: revision.to_string(),
            entry: vec![3],
        },
    )
}

#[test]
#[ignore = "requires a copyable local volume index in STASHFINDER_TEST_VOLUME"]
fn verify_thumbnail_identities_on_legacy_catalog_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    std::fs::copy(std::env::var_os("STASHFINDER_TEST_VOLUME").unwrap(), &path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let manifest: String = db
        .query_row("SELECT value FROM manifest WHERE id=1", [], |r| r.get(0))
        .unwrap();
    let ids: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let scope = ThumbnailScope {
        partition_id: ids["partition_id"].as_str().unwrap().into(),
        filesystem_id: ids["filesystem_id"].as_str().unwrap().into(),
        generation: None,
        folder: None,
        analyse: false,
        types: ThumbnailTypes::default(),
    };
    let plan = file_operations::ThumbnailPlan::build(
        &path,
        &scope,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    let mut objects = std::collections::HashSet::new();
    let mut offset = 0;
    let mut checked = 0;
    let mut unknown = 0;
    while offset < plan.total() {
        let page = plan.page(offset).unwrap();
        offset += page.files.len() + page.unavailable;
        let proofs = page
            .files
            .iter()
            .filter_map(|file| file.thumbnail_proof())
            .collect::<Vec<_>>();
        for proof in &proofs {
            objects.insert(proof.frn);
        }
        let outcomes = file_operations::thumbnail_review(&path, &proofs).unwrap();
        assert!(!outcomes.contains(&Some(true)));
        checked += outcomes.iter().filter(|s| s.is_some()).count();
        unknown += outcomes.iter().filter(|s| s.is_none()).count();
    }
    eprintln!(
        "paths={}, distinct={}, confirmed={}, preserved={}",
        offset,
        objects.len(),
        checked,
        unknown
    );
    assert!(checked + unknown > 0);
}

#[test]
fn preview_survives_unrelated_sync_but_rejects_changed_files_and_paths() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (_volume, reference) = fixture(&path);
    let expected = stashfinder_core::index::SearchRow {
        entry: vec![3],
        object: 8u64.to_le_bytes().to_vec(),
        parent: vec![2],
        name: r"\u{d800}.txt".into(),
        path: r"资料\\u{d800}.txt".into(),
        kind: "file".into(),
        attributes: 0,
        size: None,
        created: None,
        modified: None,
        content_version: None,
    };
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch(
        "UPDATE generations SET revision=revision+1,phase='syncing',journal=zeroblob(8),next_usn=9;
         UPDATE objects SET size=12 WHERE id=x'0500000000000000'",
    )
    .unwrap();
    let preview = |row| file_operations::preview_record(&path, &reference, row);
    let file = preview(&expected).expect("an unrelated write must not invalidate the visible file");
    assert_eq!(
        file.reference.revision,
        (reference.revision.parse::<i64>().unwrap() + 1).to_string()
    );
    assert_eq!(file.thumbnail_proof().unwrap().frn, 8);
    assert!(file_operations::record(&path, &reference).is_err());
    assert!(file_operations::resolve(&path, &reference, false).is_err());
    let mut other = expected.clone();
    other.object = 7u64.to_le_bytes().to_vec();
    assert!(preview(&other).is_err());
    let mut resized = expected.clone();
    resized.size = Some("1".into());
    assert!(preview(&resized).is_err());
    let mut modified = expected.clone();
    modified.modified = Some("0".into());
    assert!(preview(&modified).is_err());
    sql.execute_batch("UPDATE paths SET name=x'4100' WHERE id=x'02'")
        .unwrap();
    assert!(preview(&expected).is_err());
    sql.execute_batch("DELETE FROM paths WHERE id=x'03'")
        .unwrap();
    assert!(preview(&expected).is_err());
}

#[test]
fn thumbnail_review_requires_a_continuous_published_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let path = &temp.path().join("index.db");
    let (_volume, reference) = fixture(path);
    let sql = rusqlite::Connection::open(path).unwrap();
    assert!(
        file_operations::record(path, &reference)
            .unwrap()
            .thumbnail_base
            .is_none()
    );
    sql.execute_batch("UPDATE generations SET journal=zeroblob(8),next_usn=5")
        .unwrap();
    let row = file_operations::record(path, &reference).unwrap();
    let mut proof = row.thumbnail_proof().unwrap();
    let check = |p: &ThumbnailProof| {
        file_operations::thumbnail_review(path, std::slice::from_ref(p)).unwrap()[0]
    };
    assert_eq!(check(&proof), Some(false));
    sql.execute_batch("DELETE FROM paths WHERE id=x'03'")
        .unwrap();
    assert_eq!(check(&proof), Some(false));
    sql.execute_batch("UPDATE objects SET content_version=42")
        .unwrap();
    assert_eq!(check(&proof), Some(true));
    sql.execute_batch("INSERT INTO pending_metadata SELECT generation,id FROM objects")
        .unwrap();
    assert_eq!(check(&proof), None);
    sql.execute_batch(
        "DELETE FROM pending_metadata;UPDATE generations SET phase='needs_validation'",
    )
    .unwrap();
    assert_eq!(check(&proof), None);
    sql.execute_batch("UPDATE generations SET phase='ready',thumbnail_base=33")
        .unwrap();
    assert_eq!(check(&proof), None);
    proof.base = 33;
    proof.frn = 999;
    assert_eq!(check(&proof), Some(true));
}

#[test]
fn thumbnail_pages_cover_the_selected_scope_and_keep_the_generation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (_db, reference) = fixture(&path);
    let sql = rusqlite::Connection::open(&path).unwrap();
    let generation = reference.generation.parse::<i64>().unwrap();
    for (id, parent, name) in [(3, 2, "inner.JPG"), (4, 1, "outer.png")] {
        sql.execute(
            "UPDATE paths SET name=?1 WHERE parent=?2 AND id=?3",
            rusqlite::params![
                name.encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>(),
                [parent as u8],
                [id as u8]
            ],
        )
        .unwrap();
    }
    for id in 10..90 {
        let name = format!("photo-{id}.png")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        sql.execute(
            "INSERT INTO paths(generation,id,object,parent,name) VALUES(?1,?2,?3,?4,?5)",
            rusqlite::params![generation, [id as u8], 8u64.to_le_bytes(), [2u8], name],
        )
        .unwrap();
    }
    let mut request = ThumbnailScope {
        analyse: false,
        partition_id: "p".into(),
        filesystem_id: "fs".into(),
        generation: None,
        folder: Some(vec![2]),
        types: ThumbnailTypes::default(),
    };
    for (folder, expected) in [(Some(vec![2]), 81), (Some(vec![1]), 82), (None, 82)] {
        request.folder = folder;
        let plan = file_operations::ThumbnailPlan::build(&path, &request, &false.into()).unwrap();
        assert_eq!(plan.total(), expected);
        let mut entries = std::collections::HashSet::new();
        let mut pages = 0;
        while entries.len() < plan.total() {
            let page = plan.page(entries.len()).unwrap();
            assert_eq!(page.unavailable, 0);
            pages += 1;
            for f in page.files {
                assert!(entries.insert(f.reference.entry));
            }
        }
        assert!(pages > 1);
        assert_eq!(entries.len(), expected);
    }
    request.generation = Some("999".into());
    assert!(file_operations::ThumbnailPlan::build(&path, &request, &false.into()).is_err());

    sql.execute(
        "UPDATE paths SET name=?1 WHERE id=?2",
        rusqlite::params![
            "outer.JXL"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
            [4u8]
        ],
    )
    .unwrap();
    request.generation = Some(reference.generation.clone());
    request.types = ThumbnailTypes {
        images: false,
        videos: false,
        documents: false,
        extensions: vec![".JXL".into()],
    };
    let plan = file_operations::ThumbnailPlan::build(&path, &request, &false.into()).unwrap();
    assert_eq!(plan.total(), 1);
    assert_eq!(plan.page(0).unwrap().files[0].reference.entry, vec![4]);
    // Reusing the same path entry for another file cannot redirect the frozen task.
    sql.execute(
        "UPDATE paths SET object=?1 WHERE id=?2",
        rusqlite::params![7u64.to_le_bytes(), [4u8]],
    )
    .unwrap();
    assert_eq!(plan.page(0).unwrap().unavailable, 1);
}

#[test]
fn previous_schema_text_records_remain_readable_without_migrating_offline_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (volume, reference) = fixture(&path);
    drop(volume);
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch(
        "UPDATE objects SET source='path'; DROP TABLE native_identity; PRAGMA user_version=3;",
    )
    .unwrap();
    let record = file_operations::record(&path, &reference).unwrap();
    assert!(record.identity.is_none());
    assert!(!record.relative.is_empty());
    let root = EntryRef {
        entry: vec![1],
        ..reference.clone()
    };
    assert!(file_operations::record(&path, &root).unwrap().folder);
    assert_eq!(
        file_operations::directory_refs(&path, &root, true, None)
            .unwrap()
            .len(),
        2
    );
    assert!(file_operations::resolve(&path, &reference, false).is_err());
    assert_eq!(
        sql.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn a_deep_ntfs_path_over_the_page_budget_preserves_every_component() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (mut volume, mut reference) = fixture(&path);
    let generation = volume.begin_generation().unwrap();
    let mut objects = (100u8..=120)
        .map(|id| Object {
            identity: None,
            id: (id as u64).to_le_bytes().to_vec(),
            source: "ntfs64".into(),
            kind: if id == 120 { "file" } else { "folder" }.into(),
            size: None,
            created: None,
            modified: None,
            attributes: if id == 120 { 0 } else { 16 },
        })
        .collect::<Vec<_>>();
    objects.extend([5u64, 7].map(|id| Object {
        identity: None,
        id: id.to_le_bytes().to_vec(),
        source: "ntfs64".into(),
        kind: "folder".into(),
        size: None,
        created: None,
        modified: None,
        attributes: 16,
    }));
    let mut entries = (100u8..=120)
        .map(|id| Entry {
            id: vec![id],
            object: (id as u64).to_le_bytes().to_vec(),
            parent: Some(vec![if id == 100 { 2 } else { id - 1 }]),
            name: vec![0x6d4b; 220],
        })
        .collect::<Vec<_>>();
    entries.extend([
        Entry {
            id: vec![1],
            object: 5u64.to_le_bytes().to_vec(),
            parent: None,
            name: vec![92],
        },
        Entry {
            id: vec![2],
            object: 7u64.to_le_bytes().to_vec(),
            parent: Some(vec![1]),
            name: vec![65],
        },
    ]);
    volume
        .write_batch(generation, &objects, &entries, &[], None)
        .unwrap();
    volume.complete(generation).unwrap();
    volume.publish(generation).unwrap();
    let sql = rusqlite::Connection::open(&path).unwrap();
    let revision = sql
        .query_row(
            "SELECT revision FROM generations WHERE id=?1",
            [generation],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    reference.revision = revision.to_string();
    reference.generation = generation.to_string();
    reference.entry = vec![120];
    let file = file_operations::resolve(&path, &reference, false).unwrap();
    let bytes = serde_json::to_vec(&file).unwrap();
    assert!(bytes.len() > stashfinder_core::PAGE_BUDGET);
    assert!(bytes.len() < stashfinder_core::MAX_FRAME);
    let expected = format!("A{}", format!("\\{}", "测".repeat(220)).repeat(21));
    assert_eq!(String::from_utf16(&file.relative).unwrap(), expected);
    assert!(matches!(
        file.identity,
        Some(ExpectedIdentity::Ntfs { frn: 120 })
    ));
}
#[test]
fn resolves_raw_utf16_and_preserves_hard_link_paths() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (_db, mut reference) = fixture(&path);
    let file = file_operations::resolve(&path, &reference, false).unwrap();
    let mut expected: Vec<u16> = "资料\\".encode_utf16().collect();
    expected.extend([0xd800, 46, 116, 120, 116]);
    assert_eq!(file.relative, expected);
    assert!(matches!(
        file.identity,
        Some(ExpectedIdentity::Ntfs { frn: 8 })
    ));
    reference.entry = vec![4];
    let link = file_operations::resolve(&path, &reference, false).unwrap();
    assert_eq!(file.object, link.object);
    assert_ne!(file.relative, link.relative);
    reference.entry = vec![2];
    let parent = file_operations::resolve(&path, &reference, false).unwrap();
    assert_eq!(
        file_operations::top_level(vec![file, parent, link]).len(),
        2
    );
}
#[test]
fn rejects_wrong_manifest_stale_revision_root_and_reparse_ancestors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (_db, reference) = fixture(&path);
    let mut bad = reference.clone();
    bad.filesystem_id = "other".into();
    assert!(file_operations::resolve(&path, &bad, false).is_err());
    bad = reference.clone();
    bad.revision = "999".into();
    assert!(file_operations::resolve(&path, &bad, false).is_err());
    bad = reference.clone();
    bad.entry = vec![1];
    assert!(file_operations::resolve(&path, &bad, false).is_err());
    assert!(
        file_operations::resolve(&path, &bad, true)
            .unwrap()
            .relative
            .is_empty()
    );
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute(
        "UPDATE objects SET attributes=1040 WHERE id=?1",
        [7u64.to_le_bytes().to_vec()],
    )
    .unwrap();
    assert!(
        file_operations::resolve(&path, &reference, false)
            .unwrap_err()
            .to_string()
            .contains("重解析")
    );
}
#[test]
fn missing_scan_identity_stays_explicit_and_malformed_names_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (_db, reference) = fixture(&path);
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute("UPDATE objects SET source='path'", []).unwrap();
    assert!(
        file_operations::resolve(&path, &reference, false)
            .unwrap()
            .identity
            .is_none()
    );
    sql.execute(
        "UPDATE paths SET name=?1 WHERE id=?2",
        rusqlite::params![vec![46u8, 0, 46, 0], vec![3u8]],
    )
    .unwrap();
    assert!(file_operations::resolve(&path, &reference, false).is_err());
}

#[test]
fn content_only_updates_reach_both_live_search_and_directory_thumbnails() {
    use stashfinder_core::search::Query;
    use stashfinder_store::search::SearchIndex;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (mut db, reference) = fixture(&path);
    let generation = reference.generation.parse().unwrap();
    let cursor = Cursor {
        journal: 1u64.to_le_bytes().to_vec(),
        next: 1,
    };
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE generations SET journal=?1,next_usn=0",
            [&cursor.journal],
        )
        .unwrap();
    let row = |index: &SearchIndex| {
        let query = Query::compile("link.txt", false, &Default::default()).unwrap();
        index
            .search(&query, &[], 1, &false.into())
            .unwrap()
            .rows
            .remove(0)
    };
    let before = SearchIndex::load(&db).unwrap().unwrap();
    db.track_file_changes();
    db.apply_incremental_with_content_changes(
        generation,
        Changes {
            objects: &[],
            entries: &[],
            removed: &[],
            pending: &[],
            cursor: Some(&cursor),
            replace_links: false,
        },
        &[8],
    )
    .unwrap();
    db.finish_incremental(generation).unwrap();
    let after = row(&before.refresh_files(&db).unwrap().unwrap());
    assert_ne!(
        row(&before),
        after,
        "same size and timestamps must not hide a content write"
    );
    assert_eq!(row(&SearchIndex::load(&db).unwrap().unwrap()), after);
    let page = stashfinder_store::browse::read(
        &path,
        &stashfinder_core::browse::DirectoryRequest {
            partition_id: "p".into(),
            filesystem_id: "fs".into(),
            generation: None,
            revision: None,
            parent: None,
            offset: 0,
            folders_only: false,
            sort: Default::default(),
            filter: None,
        },
    )
    .unwrap();
    assert!(page.entries.contains(&after));
}

#[test]
fn video_analysis_survives_reopen_but_content_changes_invalidate_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let (mut db, reference) = fixture(&path);
    let g = reference.generation.parse().unwrap();
    let id = 8u64.to_le_bytes().to_vec();
    let cursor = Cursor {
        journal: 1u64.to_le_bytes().to_vec(),
        next: 1,
    };
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE generations SET journal=?1,next_usn=0 WHERE id=?2",
            rusqlite::params![cursor.journal, g],
        )
        .unwrap();
    let video_matches = |db: &Volume| {
        use stashfinder_core::search::{Query, QueryOptions};
        use stashfinder_store::search::{
            SearchIndex,
            query::{ResultSet, Source},
        };
        let options = QueryOptions {
            video_extensions: vec!["mp4".into()],
            ..Default::default()
        };
        let source = Source {
            video_results: file_operations::video_results(&path, g).unwrap(),
            id: "p".into(),
            name: "disk".into(),
            filesystem: "fs".into(),
            connection: "offline".into(),
            mounts: vec![],
            index: std::sync::Arc::new(SearchIndex::load(db).unwrap().unwrap()),
            needs_validation: false,
        };
        let query = Query::compile("", false, &options).unwrap();
        ResultSet::run(vec![source], &query, &options, &false.into())
            .unwrap()
            .len()
    };
    assert_eq!(video_matches(&db), 0);
    file_operations::save_video(&path, &reference, Some(true)).unwrap();
    assert_eq!(video_matches(&db), 2);
    let rename = Entry {
        id: vec![2],
        object: 7u64.to_le_bytes().to_vec(),
        parent: Some(vec![1]),
        name: "renamed".encode_utf16().collect(),
    };
    db.apply_incremental_with_content_changes(
        g,
        Changes {
            objects: &[],
            entries: &[rename],
            removed: &[],
            pending: &[],
            cursor: Some(&cursor),
            replace_links: false,
        },
        &[],
    )
    .unwrap();
    db.finish_incremental(g).unwrap();
    let (renamed, cached) = file_operations::current_video(&path, &reference).unwrap();
    assert_eq!(cached, Some(true));
    assert!(renamed.content_version.is_none());
    assert!(String::from_utf16_lossy(&renamed.relative).starts_with("renamed"));
    let manual = ThumbnailScope {
        analyse: true,
        partition_id: "p".into(),
        filesystem_id: "fs".into(),
        generation: None,
        folder: None,
        types: ThumbnailTypes {
            images: false,
            videos: false,
            documents: false,
            extensions: vec![],
        },
    };
    let plan = file_operations::ThumbnailPlan::build(&path, &manual, &false.into()).unwrap();
    let page = plan.page(0).unwrap();
    assert_eq!(page.analyse_indices, [0, 1]);
    let request = stashfinder_core::browse::DirectoryRequest {
        partition_id: "p".into(),
        filesystem_id: "fs".into(),
        generation: None,
        revision: None,
        parent: Some(vec![2]),
        offset: 0,
        folders_only: false,
        sort: Default::default(),
        filter: Some(Box::new(stashfinder_core::search::FileFilter {
            video_extensions: vec!["mp4".into()],
            ..Default::default()
        })),
    };
    assert_eq!(
        stashfinder_store::browse::read(&path, &request)
            .unwrap()
            .total,
        1
    );
    assert_eq!(
        file_operations::video_results(&path, g).unwrap().get(&id),
        Some(&Some(true))
    );
    db.apply_incremental_with_content_changes(
        g,
        Changes {
            objects: &[Object {
                id: id.clone(),
                kind: "file".into(),
                source: "ntfs64".into(),
                identity: None,
                size: None,
                created: None,
                modified: None,
                attributes: 0,
            }],
            entries: &[],
            removed: &[],
            pending: &[],
            cursor: Some(&cursor),
            replace_links: false,
        },
        &[8],
    )
    .unwrap();
    assert_eq!(
        file_operations::video_results(&path, g).unwrap().get(&id),
        Some(&None)
    );
    assert!(file_operations::save_video(&path, &reference, Some(false)).is_err());
    db.finish_incremental(g).unwrap();
    assert_eq!(video_matches(&db), 0);
    assert_eq!(
        stashfinder_store::browse::read(&path, &request)
            .unwrap()
            .total,
        0
    );
    let (current, previous) = file_operations::current_video(&path, &reference).unwrap();
    assert!(previous.is_none());
    assert!(current.content_version.is_some());
    assert_eq!(
        file_operations::record(&path, &current.reference)
            .unwrap()
            .content_version,
        current.content_version
    );
    file_operations::save_video(&path, &current.reference, Some(false)).unwrap();
    let sql = rusqlite::Connection::open(&path).unwrap();
    assert!(
        sql.query_row("SELECT video FROM video_analysis_history", [], |r| r
            .get::<_, bool>(0))
            .unwrap()
    );
    db.mark_stale(g, "USN gap", true).unwrap();
    assert!(file_operations::current_video(&path, &current.reference).is_err());
    assert_eq!(
        file_operations::video_results(&path, g).unwrap().get(&id),
        Some(&None)
    );
}

#[test]
fn legacy_thumbnail_keys_survive_migration_until_a_journal_index_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("volume.sqlite");
    let (db, reference) = fixture(&path);
    drop(db);
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch(
        "ALTER TABLE objects DROP COLUMN content_version;
        ALTER TABLE generations DROP COLUMN thumbnail_base; PRAGMA user_version=6;",
    )
    .unwrap();
    let before = file_operations::record(&path, &reference).unwrap();
    assert_eq!(before.content_version, None);
    let mut db = Volume::open(&path).unwrap();
    assert_eq!(
        file_operations::record(&path, &reference)
            .unwrap()
            .content_version,
        None
    );
    let next = db.begin_generation().unwrap();
    sql.execute("INSERT INTO objects(generation,id,source,kind,size,created,modified,attributes) SELECT ?1,id,source,kind,size,created,modified,attributes FROM objects WHERE generation=?2",rusqlite::params![next,reference.generation]).unwrap();
    sql.execute(
        "INSERT INTO paths SELECT ?1,id,object,parent,name FROM paths WHERE generation=?2",
        rusqlite::params![next, reference.generation],
    )
    .unwrap();
    sql.execute(
        "UPDATE generations SET journal=zeroblob(8) WHERE id=?1",
        [next],
    )
    .unwrap();
    db.complete(next).unwrap();
    db.publish(next).unwrap();
    let revision: i64 = sql
        .query_row(
            "SELECT revision FROM generations WHERE id=?1",
            [next],
            |r| r.get(0),
        )
        .unwrap();
    let refreshed = file_operations::record(
        &path,
        &EntryRef {
            generation: next.to_string(),
            revision: revision.to_string(),
            ..reference
        },
    )
    .unwrap();
    assert_eq!(before.size, refreshed.size);
    assert_eq!(before.modified, refreshed.modified);
    assert!(refreshed.content_version.is_some());
}
