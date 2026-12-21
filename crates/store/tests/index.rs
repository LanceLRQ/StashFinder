use stashfinder_core::search::Query;
use stashfinder_store::{search::SearchIndex, volume::*};
use std::sync::atomic::AtomicBool;

fn object(id: u8, folder: bool, size: Option<i64>) -> Object {
    Object {
        identity: None,
        id: vec![id],
        source: "ntfs".into(),
        kind: if folder { "folder" } else { "file" }.into(),
        size,
        created: None,
        modified: None,
        attributes: if folder { 16 } else { 0 },
    }
}
fn entry(id: u8, object: u8, parent: Option<u8>, name: &str) -> Entry {
    Entry {
        id: vec![id],
        object: vec![object],
        parent: parent.map(|v| vec![v]),
        name: name.encode_utf16().collect(),
    }
}

#[test]
fn file_updates_match_a_full_reload_and_preserve_old_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("volume.sqlite");
    let mut db = Volume::create(&file, "{}").unwrap();
    let g = db.begin_generation().unwrap();
    let cursor = |next| Cursor {
        journal: vec![1],
        next,
    };
    db.write_batch(
        g,
        &[
            object(1, true, None),
            object(2, true, None),
            object(3, false, Some(1)),
            object(4, false, Some(2)),
        ],
        &[
            entry(1, 1, None, "\\"),
            entry(2, 2, Some(1), "dir"),
            entry(3, 3, Some(1), "old.txt"),
            entry(4, 4, Some(1), "gone.txt"),
        ],
        &[],
        Some(&cursor(1)),
    )
    .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    let old = SearchIndex::load(&db).unwrap().unwrap();
    db.track_file_changes();
    db.apply_incremental(
        g,
        Changes {
            objects: &[object(3, false, Some(23)), object(5, false, Some(5))],
            entries: &[
                entry(6, 3, Some(2), "renamed.txt"),
                entry(7, 3, Some(1), "link.txt"),
                entry(5, 5, Some(2), "new.txt"),
            ],
            removed: &[vec![4]],
            pending: &[],
            cursor: Some(&cursor(2)),
            replace_links: true,
        },
    )
    .unwrap();
    db.apply_incremental(
        g,
        Changes {
            objects: &[object(3, false, Some(99))],
            entries: &[],
            removed: &[],
            pending: &[],
            cursor: Some(&cursor(3)),
            replace_links: false,
        },
    )
    .unwrap();
    db.finish_incremental(g).unwrap();
    let updated = old.refresh_files(&db).unwrap().unwrap();
    let records = db.index_status().unwrap().records;
    assert_eq!(
        db.index_status_with_index(Some(&updated)).unwrap().records,
        records
    );
    assert_eq!(
        db.index_status_with_index(Some(&old)).unwrap().records,
        records
    );
    let full = SearchIndex::load(&db).unwrap().unwrap();
    let results = |idx: &SearchIndex| {
        let matches = idx
            .search(
                &Query::parse(".txt", false).unwrap(),
                &[],
                200,
                &AtomicBool::new(false),
            )
            .unwrap();
        serde_json::to_value(matches.rows).unwrap()
    };
    assert_eq!(updated.revision, full.revision);
    assert_eq!(results(&updated), results(&full));
    assert_eq!(results(&old)[0]["name"], "old.txt");
    assert_eq!(results(&updated)[1]["size"], "99");
    db.track_file_changes();
    db.apply_incremental(
        g,
        Changes {
            objects: &[],
            entries: &[],
            removed: &[vec![2]],
            pending: &[],
            cursor: Some(&cursor(4)),
            replace_links: true,
        },
    )
    .unwrap();
    db.finish_incremental(g).unwrap();
    assert!(updated.refresh_files(&db).unwrap().is_none());
    assert!(old.refresh_files(&db).unwrap().is_none());
}

#[test]
fn published_paths_and_hard_links_survive_restart_without_a_source_disk() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("volume.sqlite");
    let mut db = Volume::create(&file, "{}").unwrap();
    let g = db.begin_generation().unwrap();
    db.write_batch(
        g,
        &[
            object(1, true, None),
            object(2, true, None),
            object(3, false, Some(0)),
        ],
        &[
            entry(1, 1, None, "\\"),
            entry(2, 2, Some(1), "aaa"),
            entry(3, 3, Some(2), "bbb.txt"),
            entry(4, 3, Some(1), "second.txt"),
        ],
        &[],
        None,
    )
    .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    drop(db);
    let db = Volume::open(&file).unwrap();
    let index = SearchIndex::load(&db).unwrap().unwrap();
    let results = index
        .search(
            &Query::parse("aaa bbb", false).unwrap(),
            &[],
            200,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(results.rows.len(), 1);
    assert_eq!(results.rows[0].path, r"aaa\bbb.txt");
    assert_eq!(results.rows[0].size.as_deref(), Some("0"));
    let all = index
        .search(
            &Query::parse(".txt", false).unwrap(),
            &[],
            200,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(all.rows.len(), 2);
    assert_eq!(all.rows[0].object, all.rows[1].object);
    assert_eq!(db.index_status().unwrap().phase, "ready");
}

#[test]
fn startup_cache_round_trips_and_rejects_corruption_and_old_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("volume.sqlite");
    let mut db = Volume::create(&path, "{}").unwrap();
    let g = db.begin_generation().unwrap();
    let cursor = Cursor {
        journal: vec![1],
        next: 1,
    };
    db.write_batch(
        g,
        &[object(1, true, None), object(2, false, Some(8))],
        &[
            entry(1, 1, None, "\\"),
            entry(2, 2, Some(1), "示例.JS"),
            entry(3, 2, Some(1), "link.js"),
        ],
        &[],
        Some(&cursor),
    )
    .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    let cancelled = AtomicBool::new(false);
    let original = SearchIndex::load(&db).unwrap().unwrap();
    original
        .save_startup_cache(
            &db,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
    let query = Query::parse(".js", false).unwrap();
    let compare = |index: SearchIndex| {
        serde_json::to_value(index.search(&query, &[], 100, &cancelled).unwrap()).unwrap()
    };
    let cached = SearchIndex::load_startup(&db, &cancelled).unwrap().unwrap();
    assert_eq!(cached.revision, original.revision);
    let expected = compare(original);
    assert_eq!(compare(cached), expected);

    let cache = path.with_extension("search-cache");
    let data = std::fs::read(&cache).unwrap();
    std::fs::write(&cache, &data[..data.len() / 2]).unwrap();
    assert_eq!(
        compare(SearchIndex::load_startup(&db, &cancelled).unwrap().unwrap()),
        expected
    );
    std::fs::write(cache, data).unwrap();

    db.apply_incremental(
        g,
        Changes {
            objects: &[],
            entries: &[
                entry(2, 2, Some(1), "new.js"),
                entry(3, 2, Some(1), "link.js"),
            ],
            removed: &[],
            pending: &[],
            cursor: Some(&cursor),
            replace_links: true,
        },
    )
    .unwrap();
    db.finish_incremental(g).unwrap();
    let updated = SearchIndex::load_startup(&db, &cancelled).unwrap().unwrap();
    let matches = updated.search(&query, &[], 100, &cancelled).unwrap();
    assert_eq!(matches.rows[0].name, "new.js");
    assert_eq!(matches.rows[1].name, "link.js");
}

#[test]
fn startup_cache_cannot_be_used_for_a_different_filesystem() {
    let dir = tempfile::tempdir().unwrap();
    let create = |path: &std::path::Path, manifest, name| {
        let mut db = Volume::create(path, manifest).unwrap();
        let g = db.begin_generation().unwrap();
        db.write_batch(
            g,
            &[object(1, true, None), object(2, false, None)],
            &[entry(1, 1, None, "\\"), entry(2, 2, Some(1), name)],
            &[],
            None,
        )
        .unwrap();
        db.complete(g).unwrap();
        db.publish(g).unwrap();
        rusqlite::Connection::open(path)
            .unwrap()
            .execute("UPDATE generations SET completed=1", [])
            .unwrap();
        db
    };
    let first = dir.path().join("one.sqlite");
    let second = dir.path().join("two.sqlite");
    let db = create(&first, "one", "one.js");
    SearchIndex::load(&db)
        .unwrap()
        .unwrap()
        .save_startup_cache(
            &db,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
    let db = create(&second, "two", "two.js");
    std::fs::copy(
        first.with_extension("search-cache"),
        second.with_extension("search-cache"),
    )
    .unwrap();
    let cancelled = AtomicBool::new(false);
    let index = SearchIndex::load_startup(&db, &cancelled).unwrap().unwrap();
    let found = index
        .search(&Query::parse(".js", false).unwrap(), &[], 1, &cancelled)
        .unwrap();
    assert_eq!(found.rows[0].name, "two.js");
}

#[test]
fn search_cache_rejects_a_path_without_its_file_object() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("volume.sqlite");
    let mut db = Volume::create(&path, "{}").unwrap();
    let g = db.begin_generation().unwrap();
    db.write_batch(
        g,
        &[object(1, true, None), object(2, false, None)],
        &[entry(1, 1, None, "\\"), entry(2, 2, Some(1), "file.txt")],
        &[],
        None,
    )
    .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();

    let corrupt = rusqlite::Connection::open(&path).unwrap();
    corrupt.pragma_update(None, "foreign_keys", false).unwrap();
    corrupt
        .execute("DELETE FROM objects WHERE generation=?1 AND id=x'02'", [g])
        .unwrap();

    let error = SearchIndex::load(&db).err().unwrap();
    assert_eq!(error.to_string(), "路径缺少文件对象");
}

#[test]
fn interrupted_successor_keeps_old_searchable_generation_and_reports_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Volume::create(&dir.path().join("v.sqlite"), "{}").unwrap();
    let old = db.begin_generation().unwrap();
    db.write_batch(
        old,
        &[object(1, true, None), object(2, false, None)],
        &[entry(1, 1, None, "\\"), entry(2, 2, Some(1), "old.txt")],
        &[],
        None,
    )
    .unwrap();
    db.complete(old).unwrap();
    db.publish(old).unwrap();
    let next = db.begin_generation().unwrap();
    db.fail_generation(next, "设备已断开").unwrap();
    assert_eq!(db.index_status().unwrap().phase, "failed");
    assert_eq!(db.active_generation().unwrap(), Some(old));
    let index = SearchIndex::load(&db).unwrap().unwrap();
    let found = index
        .search(
            &Query::parse("old", false).unwrap(),
            &[],
            200,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(found.rows[0].size, None);
    assert!(db.publish(next).is_err());
    assert!(
        index
            .search(
                &Query::parse("", false).unwrap(),
                &[],
                200,
                &AtomicBool::new(true)
            )
            .is_err()
    );
}

#[test]
fn directory_rename_and_result_limit_have_explicit_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Volume::create(&dir.path().join("v.sqlite"), "{}").unwrap();
    let g = db.begin_generation().unwrap();
    db.write_batch(
        g,
        &[
            object(1, true, None),
            object(2, true, None),
            object(3, false, Some(7)),
        ],
        &[
            entry(1, 1, None, "\\"),
            entry(2, 2, Some(1), "old"),
            entry(3, 3, Some(2), "child.txt"),
        ],
        &[],
        None,
    )
    .unwrap();
    db.write_batch(g, &[], &[entry(2, 2, Some(1), "renamed")], &[], None)
        .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    let index = SearchIndex::load(&db).unwrap().unwrap();
    let found = index
        .search(
            &Query::parse("renamed child", false).unwrap(),
            &[],
            1,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(found.rows[0].path, r"renamed\child.txt");
    assert!(!found.more);
    let limited = index
        .search(
            &Query::parse("", false).unwrap(),
            &[],
            1,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(limited.rows.len(), 1);
    assert!(limited.more);
}

#[test]
fn m1_database_migrates_without_losing_manifest_capacity_or_active_records() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("old.sqlite");
    let sql = rusqlite::Connection::open(&file).unwrap();
    sql.execute_batch("CREATE TABLE manifest(id INTEGER PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO manifest VALUES(1,'original');
        CREATE TABLE generations(id INTEGER PRIMARY KEY,complete INTEGER NOT NULL DEFAULT 0,journal BLOB,next_usn INTEGER);
        INSERT INTO generations VALUES(1,1,NULL,NULL);
        CREATE TABLE index_state(id INTEGER PRIMARY KEY,active_generation INTEGER);
        INSERT INTO index_state VALUES(1,1);
        CREATE TABLE capacity_snapshot(id INTEGER PRIMARY KEY,total INTEGER,free INTEGER,sampled_at INTEGER);
        INSERT INTO capacity_snapshot VALUES(1,1000,300,123);
        CREATE TABLE objects(generation INTEGER,id BLOB,source TEXT,kind TEXT,size INTEGER,created BLOB,modified BLOB,PRIMARY KEY(generation,id));
        CREATE TABLE paths(generation INTEGER,id BLOB,object BLOB,parent BLOB,name BLOB,PRIMARY KEY(generation,id));
        CREATE TABLE pending_metadata(generation INTEGER,object BLOB,PRIMARY KEY(generation,object));
        INSERT INTO objects VALUES(1,X'01','ntfs','folder',NULL,NULL,NULL);
        INSERT INTO objects VALUES(1,X'02','ntfs','file',7,NULL,NULL);
        INSERT INTO paths VALUES(1,X'01',X'01',NULL,X'5C00');
        INSERT INTO paths VALUES(1,X'02',X'02',X'01',X'61002E00740078007400');
        PRAGMA user_version=1;").unwrap();
    drop(sql);
    let db = Volume::open(&file).unwrap();
    assert_eq!(db.manifest().unwrap(), "original");
    assert_eq!(db.capacity().unwrap().unwrap().free, 300);
    assert_eq!(db.index_status().unwrap().phase, "ready");
    let index = SearchIndex::load(&db).unwrap().unwrap();
    let found = index
        .search(
            &Query::parse("a.txt", false).unwrap(),
            &[],
            200,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(found.rows[0].path, "a.txt");
    assert_eq!(found.rows[0].size.as_deref(), Some("7"));
    drop(db);
    let sql = rusqlite::Connection::open(file).unwrap();
    assert_eq!(
        sql.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
    assert_eq!(
        sql.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

#[test]
fn invalid_utf16_is_preserved_and_displayed_as_an_escape() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Volume::create(&dir.path().join("v.sqlite"), "{}").unwrap();
    let g = db.begin_generation().unwrap();
    let mut bad = entry(2, 2, Some(1), "x");
    bad.name = vec![0xd800];
    db.write_batch(
        g,
        &[object(1, true, None), object(2, false, None)],
        &[entry(1, 1, None, "\\"), bad],
        &[],
        None,
    )
    .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    let index = SearchIndex::load(&db).unwrap().unwrap();
    let found = index
        .search(
            &Query::parse("", false).unwrap(),
            &[],
            200,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(found.rows[0].name, r"\u{d800}");
}

#[test]
fn failed_incremental_transaction_preserves_paths_pending_and_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Volume::create(&dir.path().join("v.sqlite"), "{}").unwrap();
    let g = db.begin_generation().unwrap();
    db.write_batch(
        g,
        &[object(1, true, None), object(2, false, Some(7))],
        &[entry(1, 1, None, "\\"), entry(2, 2, Some(1), "old.txt")],
        &[],
        Some(&Cursor {
            journal: vec![1],
            next: 100,
        }),
    )
    .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    assert!(
        db.apply_incremental(
            g,
            Changes {
                objects: &[object(2, false, Some(99))],
                entries: &[entry(2, 2, Some(99), "bad.txt")],
                removed: &[],
                pending: &[vec![2]],
                cursor: Some(&Cursor {
                    journal: vec![1],
                    next: 200
                }),
                replace_links: true
            }
        )
        .is_err()
    );
    assert_eq!(db.cursor(g).unwrap().unwrap().next, 100);
    let hits = SearchIndex::load(&db)
        .unwrap()
        .unwrap()
        .search(
            &Query::parse("old", false).unwrap(),
            &[],
            200,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(hits.rows[0].size.as_deref(), Some("7"));
    db.publish(g).unwrap();
}

#[test]
fn excluding_subtree_keeps_outside_hard_links_and_is_a_noop_on_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("v.sqlite");
    let mut db = Volume::create(&file, "{}").unwrap();
    let g = db.begin_generation().unwrap();
    db.write_batch(
        g,
        &[
            object(1, true, None),
            object(2, true, None),
            object(3, false, Some(7)),
        ],
        &[
            entry(1, 1, None, "\\"),
            entry(2, 2, Some(1), "data"),
            entry(3, 3, Some(2), "catalog.sqlite"),
            entry(4, 3, Some(1), "user.sqlite"),
        ],
        &[],
        None,
    )
    .unwrap();
    db.complete(g).unwrap();
    db.publish(g).unwrap();
    assert!(db.exclude_subtrees(g, &[vec![2]]).unwrap());
    assert!(!db.has_path(g, &[2]).unwrap());
    assert!(!db.has_path(g, &[3]).unwrap());
    assert!(db.has_path(g, &[4]).unwrap());
    assert!(db.has_object(g, &[3]).unwrap());
    let sql = rusqlite::Connection::open(&file).unwrap();
    let before: i64 = sql
        .query_row("SELECT revision FROM generations WHERE id=?1", [g], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!db.exclude_subtrees(g, &[vec![2]]).unwrap());
    let after: i64 = sql
        .query_row("SELECT revision FROM generations WHERE id=?1", [g], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(db.active_generation().unwrap(), Some(g));
}
